//! Tabs and groups belong to one connection. Commands target stable tab IDs
//! because a menu or a confirmation dialog can outlive a change of order.
use super::*;
use gpui_kit::component::menu::PopupMenu;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

impl Tab {
    pub(super) fn new(content: TabContent, preview: bool) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), content, preview, group: None }
    }

    pub(super) fn restore(saved: SavedTab) -> Self {
        Self { group: saved.group, ..Self::new(TabContent::Later(saved.content), false) }
    }

    pub(super) fn snapshot(&self, cx: &App) -> SavedTab {
        SavedTab { content: self.content.snapshot(cx), group: self.group.clone() }
    }

    fn unsaved_file(&self, cx: &App) -> bool {
        match &self.content {
            TabContent::Query(q) => q.read(cx).file_differs(cx),
            TabContent::Later(OpenTab::Sql { edited, .. }) => *edited,
            _ => false,
        }
    }
}

pub(super) struct ClosedTab {
    index: usize,
    active: bool,
    pub(super) saved: SavedTab,
}

#[derive(Clone, Copy)]
pub(super) enum Close {
    This,
    Others,
    Left,
    Right,
    Group,
    OutsideGroup,
    All,
}

impl ConnWorkspace {
    fn tab_index(&self, id: usize) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_id(&self) -> Option<usize> {
        self.active_tab.map(|i| self.tabs[i].id)
    }

    /// Stay next to the rest of the group. Never split another group when
    /// putting a previously closed tab back at its original position.
    fn insert_tab(&mut self, tab: Tab, preferred: usize) -> usize {
        let mut at = preferred.min(self.tabs.len());
        if let Some(name) = &tab.group
            && let Some(first) = self.tabs.iter().position(|t| t.group.as_ref() == Some(name))
        {
            let end = first + self.tabs[first..].iter().take_while(|t| t.group == tab.group).count();
            at = at.clamp(first, end);
        } else if at > 0 && self.tabs[at - 1].group.is_some() {
            while at < self.tabs.len() && self.tabs[at - 1].group == self.tabs[at].group {
                at += 1;
            }
        }
        self.tabs.insert(at, tab);
        at
    }

    fn set_group(&mut self, i: usize, group: Option<String>, cx: &mut Context<Self>) {
        if self.tabs[i].group == group {
            return;
        }
        let active = self.active_id();
        let mut tab = self.tabs.remove(i);
        tab.preview = false;
        tab.group = group;
        self.insert_tab(tab, i);
        self.active_tab = active.and_then(|id| self.tab_index(id));
        if let Some(a) = self.active_tab {
            self.tab_scroll.scroll_to_item(a);
        }
        cx.notify();
    }

    fn rename_group(&mut self, from: &str, to: Option<String>, cx: &mut Context<Self>) {
        for t in &mut self.tabs {
            if t.group.as_deref() == Some(from) {
                t.group = to.clone();
            }
        }
        for t in self.closed.iter_mut().flatten() {
            if t.saved.group.as_deref() == Some(from) {
                t.saved.group = to.clone();
            }
        }
        cx.notify();
    }

    fn ask_group(&self, i: usize, rename: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.tabs[i].id;
        let workspace = cx.entity().downgrade();
        let default = if rename { self.tabs[i].group.as_deref().unwrap_or_default() } else { "" };
        let title = if rename { "Rename tab group" } else { "New tab group" };
        prompt::ask(title, "Group name", default, false, window, cx, move |name, window, cx| {
            let name = name.trim().to_string();
            let _ = workspace.update(cx, |w, cx| {
                let Some(i) = w.tab_index(id) else { return };
                if name.is_empty() {
                    return;
                }
                let current = w.tabs[i].group.clone();
                if rename && current.as_ref() == Some(&name) {
                    return;
                }
                if w.tabs.iter().any(|t| t.group.as_ref() == Some(&name)) {
                    window.defer(cx, |window, cx| {
                        prompt::error("Group already exists", "Choose another name or move the tab to the existing group.", window, cx)
                    });
                } else if rename {
                    if let Some(from) = current {
                        w.rename_group(&from, Some(name), cx);
                    }
                } else {
                    w.set_group(i, Some(name), cx);
                }
            });
        });
    }

    fn duplicate_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut saved = self.tabs[i].snapshot(cx);
        if let OpenTab::Sql { title, sql, .. } = saved.content {
            // The copy must not overwrite the original file or saved query.
            saved.content = OpenTab::Sql { title: format!("{title} copy"), sql, saved_id: None, file: None, edited: false };
        }
        let at = self.insert_tab(Tab::restore(saved), i + 1);
        self.activate(at, window, cx);
    }

    pub(super) fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tabs(i, Close::This, window, cx);
    }

    fn close_tabs(&mut self, i: usize, which: Close, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.tabs.get(i) else { return };
        let mut ids = HashSet::new();
        let mut files = false;
        let mut rows = false;
        let mut running = false;
        for (j, tab) in self.tabs.iter().enumerate() {
            let close = match which {
                Close::This => j == i,
                Close::Others => j != i,
                Close::Left => j < i,
                Close::Right => j > i,
                Close::Group => target.group.is_some() && target.group == tab.group,
                Close::OutsideGroup => target.group.is_some() && target.group != tab.group,
                Close::All => true,
            };
            if close {
                ids.insert(tab.id);
                files |= tab.unsaved_file(cx);
                rows |= tab.content.has_changes(cx);
                running |= matches!(&tab.content, TabContent::Query(q) if q.read(cx).running());
            }
        }
        if ids.is_empty() {
            return;
        }
        if !files && !rows && !running {
            return self.remove_tabs(&ids, window, cx);
        }
        // Confirm once before changing anything. Cancelling leaves even the clean tabs open.
        let count = quarry_core::chart::count(ids.len() as u64, "tab");
        let mut message = format!("Close {count}?");
        if files {
            message.push_str(" SQL file edits will remain unsaved.");
        }
        if rows {
            message.push_str(" Uncommitted row changes will be lost, even if you reopen the tabs.");
        }
        if running {
            message.push_str(" A running query may continue on the server.");
        }
        let (title, ok) = if rows {
            ("Unsaved changes", "Discard and close")
        } else if files {
            ("File not saved", "Close without saving")
        } else {
            ("Query running", "Close anyway")
        };
        let this = cx.entity().downgrade();
        prompt::confirm(title, &message, ok, window, cx, move |window, cx| {
            let _ = this.update(cx, |w, cx| w.remove_tabs(&ids, window, cx));
        });
    }

    fn remove_tabs(&mut self, ids: &HashSet<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_id();
        let mut batch = Vec::new();
        let mut next = 0;
        for (index, t) in self.tabs.iter().enumerate() {
            if ids.contains(&t.id) {
                batch.push(ClosedTab { index, active: Some(t.id) == active, saved: t.snapshot(cx) });
            } else if Some(index) < self.active_tab {
                next += 1;
            }
        }
        if batch.is_empty() {
            return;
        }
        self.tabs.retain(|t| !ids.contains(&t.id));
        self.closed.push(batch);
        if self.closed.len() > 30 {
            self.closed.remove(0);
        }
        if let Some(i) = active.and_then(|id| self.tab_index(id)) {
            // Keep the focused editor, row selection and detail pane intact.
            self.active_tab = Some(i);
            self.tab_scroll.scroll_to_item(i);
        } else if self.tabs.is_empty() {
            self.active_tab = None;
            self.row_detail.update(cx, |r, cx| r.set_row(None, None, window, cx));
            self.focus_handle.focus(window, cx);
        } else {
            self.activate(next.min(self.tabs.len() - 1), window, cx);
        }
        cx.notify();
    }

    pub(super) fn reopen_label(&self) -> &'static str {
        if self.closed.last().is_some_and(|batch| batch.len() > 1) { "Reopen closed tabs" } else { "Reopen closed tab" }
    }

    pub(super) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.closed.pop() else { return };
        let mut focus = None;
        for closed in batch {
            let tab = Tab::restore(closed.saved);
            if closed.active || focus.is_none() {
                focus = Some(tab.id);
            }
            self.insert_tab(tab, closed.index);
        }
        if let Some(i) = focus.and_then(|id| self.tab_index(id)) {
            self.activate(i, window, cx);
        }
    }
}

enum MenuTarget {
    Tab,
    Group,
}

pub(super) struct TabMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    _dismiss: Subscription,
}

impl TabMenu {
    pub(super) fn render(&self) -> impl IntoElement + use<> {
        deferred(anchored().position(self.position).snap_to_window_with_margin(px(8.)).child(div().occlude().child(self.menu.clone()))).with_priority(1)
    }
}

#[derive(Clone)]
pub(super) enum Command {
    Duplicate,
    Keep,
    NewGroup,
    NewInGroup,
    Move(Option<String>),
    Rename,
    Ungroup,
    Close(Close),
    Reopen,
}

impl ConnWorkspace {
    pub(super) fn tab_command(&mut self, id: usize, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tab_index(id) else { return };
        match command {
            Command::Duplicate => self.duplicate_tab(i, window, cx),
            Command::Keep => {
                self.tabs[i].preview = false;
                cx.notify();
            }
            Command::NewGroup => self.ask_group(i, false, window, cx),
            Command::NewInGroup => {
                if let Some(group) = self.tabs[i].group.clone() {
                    self.new_query(window, cx);
                    self.set_group(self.tabs.len() - 1, Some(group), cx);
                }
            }
            Command::Move(group) => self.set_group(i, group, cx),
            Command::Rename => self.ask_group(i, true, window, cx),
            Command::Ungroup => {
                if let Some(name) = self.tabs[i].group.clone() {
                    self.rename_group(&name, None, cx);
                }
            }
            Command::Close(which) => self.close_tabs(i, which, window, cx),
            Command::Reopen => self.reopen_tab(window, cx),
        }
    }

    fn show_tab_menu(&mut self, id: usize, scope: MenuTarget, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tab_index(id) else { return };
        let target = &self.tabs[i];
        let workspace = cx.entity().downgrade();
        let item = move |label: &str, command: Command| {
            let workspace = workspace.clone();
            PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
                let (workspace, command) = (workspace.clone(), command.clone());
                // Dismiss the menu before focusing an editor or opening a dialog.
                window.defer(cx, move |window, cx| {
                    let _ = workspace.update(cx, |w, cx| w.tab_command(id, command, window, cx));
                });
            })
        };
        let mut groups: Vec<_> = self.tabs.iter().filter_map(|t| t.group.clone()).collect();
        groups.dedup();
        groups.retain(|g| Some(g) != target.group.as_ref());
        let previous = window.focused(cx);
        let menu = PopupMenu::build(window, cx, |menu, window, cx| {
            let mut menu = menu.min_w(px(204.)).max_h(window.viewport_size().height - px(32.)).scrollable(true);
            let group_size = target.group.as_ref().map(|g| self.tabs.iter().filter(|t| t.group.as_ref() == Some(g)).count());
            let group_actions = |menu: PopupMenu| {
                let Some(n) = group_size else { return menu };
                menu.item(item("Rename group...", Command::Rename))
                    .item(item("Ungroup tabs", Command::Ungroup))
                    .item(item(&format!("Close group ({n})"), Command::Close(Close::Group)))
            };
            if matches!(scope, MenuTarget::Group) {
                return group_actions(menu.item(item("New tab in group", Command::NewInGroup)).separator())
                    .item(item("Close tabs outside group", Command::Close(Close::OutsideGroup)).disabled(group_size == Some(self.tabs.len())));
            }
            menu = menu.item(item("Duplicate tab", Command::Duplicate));
            if target.preview {
                menu = menu.item(item("Keep tab open", Command::Keep));
            }
            menu = menu.separator().item(item("New group...", Command::NewGroup));
            if !groups.is_empty() {
                let add = item.clone();
                menu = menu.submenu("Move to group", window, cx, move |menu, _, _| {
                    groups.iter().fold(menu.scrollable(true), |m, g| m.item(add(g, Command::Move(Some(g.clone())))))
                });
            }
            if target.group.is_some() {
                menu = group_actions(menu.item(item("Remove from group", Command::Move(None))));
            }
            menu.separator()
                .item(item("Close tab", Command::Close(Close::This)))
                .item(item("Close other tabs", Command::Close(Close::Others)).disabled(self.tabs.len() == 1))
                .item(item("Close tabs to the left", Command::Close(Close::Left)).disabled(i == 0))
                .item(item("Close tabs to the right", Command::Close(Close::Right)).disabled(i + 1 == self.tabs.len()))
                .item(item("Close all tabs", Command::Close(Close::All)))
                .separator()
                .item(item(self.reopen_label(), Command::Reopen).disabled(self.closed.is_empty()))
        });
        let dismiss = cx.subscribe_in(&menu, window, move |w, menu, _: &DismissEvent, window, cx| {
            if w.tab_menu.as_ref().is_some_and(|open| open.menu == *menu) {
                w.tab_menu = None;
                if menu.focus_handle(cx).contains_focused(window, cx)
                    && let Some(focus) = &previous
                {
                    focus.focus(window, cx);
                }
                cx.notify();
            }
        });
        menu.focus_handle(cx).focus(window, cx);
        self.tab_menu = Some(TabMenu { menu, position, _dismiss: dismiss });
        cx.notify();
    }

    pub(super) fn render_tab_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let tabs = h_flex().id("tab-bar").size_full().px(px(2.)).gap(px(2.)).overflow_x_scroll().track_scroll(&self.tab_scroll).children(
            self.tabs.iter().enumerate().map(|(i, t)| {
                let (title, dirty, tab_icon) = match &t.content {
                    TabContent::Data(d) => {
                        let d = d.read(cx);
                        (d.title(), d.has_changes(cx), IconName::Table)
                    }
                    TabContent::Query(q) => (q.read(cx).title.clone(), q.read(cx).has_changes(cx) || q.read(cx).file_differs(cx), IconName::FileCode),
                    TabContent::Documents(v) => (v.read(cx).title(), false, IconName::Braces),
                    TabContent::Later(OpenTab::Sql { title, edited, .. }) => (title.clone(), *edited, IconName::FileCode),
                    TabContent::Later(OpenTab::Rows { item, documents, .. }) => {
                        (item.name().to_string(), false, if *documents { IconName::Braces } else { IconName::Table })
                    }
                };
                let active = Some(i) == self.active_tab;
                let id = t.id;
                let group_color = t.group.as_ref().map(|name| {
                    let key = name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
                    p.chart[key % p.chart.len()]
                });
                let first = i == 0 || self.tabs[i - 1].group != t.group;
                let tab = h_flex()
                    .id(("tab", id))
                    .group("tab")
                    .h(px(26.))
                    .min_w(px(110.))
                    .max_w(px(220.))
                    .flex_shrink_0()
                    .pl(px(if group_color.is_some() { 9. } else { 24. }))
                    .pr(px(4.))
                    .gap(px(4.))
                    .rounded(px(14.))
                    .text_size(UI_TEXT)
                    .text_color(p.text)
                    .when(active, |d| d.bg(p.tab_selected).active_tab(&p))
                    .hover(|s| s.bg(p.tab_selected))
                    .when_some(group_color, |d, color| d.child(div().size(px(7.)).rounded_full().bg(color)))
                    .child(icon(tab_icon, 11., p.secondary_text))
                    .child(div().flex_1().truncate().when(t.preview, |d| d.italic()).child(if dirty { format!("{title} *") } else { title }))
                    .child(
                        div()
                            .id(("close", id))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .invisible()
                            .group_hover("tab", |s| s.visible())
                            .hover(|s| s.bg(p.capsule_hover))
                            .child(icon(IconName::X, 10., p.text))
                            .on_click(cx.listener(move |w, _, window, cx| {
                                cx.stop_propagation();
                                w.tab_command(id, Command::Close(Close::This), window, cx)
                            })),
                    )
                    .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                        let Some(index) = w.tab_index(id) else { return };
                        if crate::widgets::is_double(ev) {
                            w.tabs[index].preview = false;
                            w.show_tab_menu(id, MenuTarget::Tab, ev.position(), window, cx);
                        } else {
                            w.activate(index, window, cx);
                        }
                    }));
                // One scroll item per tab, even when the first one has a group label.
                h_flex()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .when_some(group_color, |d, color| d.bg(color.opacity(0.11)).rounded(px(6.)))
                    .when_some(t.group.as_ref().zip(group_color).filter(|_| first), |d, (name, color)| {
                        d.child(
                            h_flex()
                                .id(("group", id))
                                .cursor_pointer()
                                .h(px(24.))
                                .max_w(px(150.))
                                .px(px(8.))
                                .gap(px(4.))
                                .rounded(px(6.))
                                .bg(color.opacity(0.15))
                                .text_color(p.text)
                                .text_size(UI_TEXT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(div().truncate().child(name.clone()))
                                .child(icon(IconName::ChevronDown, 10., p.icon))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |w, ev: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        w.show_tab_menu(id, MenuTarget::Group, ev.position, window, cx);
                                    }),
                                )
                                .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                                    w.show_tab_menu(id, MenuTarget::Group, ev.position(), window, cx);
                                })),
                        )
                    })
                    .child(tab)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |w, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            w.show_tab_menu(id, MenuTarget::Tab, ev.position, window, cx);
                        }),
                    )
            }),
        );
        // Artwork belongs outside the scroller so the child indices match self.tabs.
        div().h(px(30.)).flex_shrink_0().bg(p.tab).surface(&p).border_b_1().border_color(p.separator).child(tabs)
    }
}
