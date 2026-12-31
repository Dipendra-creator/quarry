//! Workspace window: capsule title bar, one workspace per open connection
//! (left vertical strip), and per workspace the sidebar, tabs, row detail
//! pane and console.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, TitleBar, h_flex, h_resizable, resizable_panel, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::sqlfiles::SqlFile;
use quarry_core::tabs::{OpenTab, OpenTabs};
use quarry_core::{Filter, Item, ItemKind, SafeMode, Session, TableRef};

use crate::actions::*;
use crate::assistant::{AssistantEvent, AssistantPanel};
use crate::data_view::{DataView, DataViewEvent, Mode, RowSnapshot};
use crate::document_view::{DocumentView, DocumentViewEvent};
use crate::picker::{self, PickerItem};
use crate::query_editor::{QueryEditor, QueryEvent};
use crate::row_detail::RowDetail;
use crate::sidebar::{Sidebar, SidebarEvent, item_icon};
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::widgets::{capsule, capsule_button, capsule_separator, capsule_text_button, icon, placeholder};
use crate::{prompt, welcome};

/// The open workspace window and the view in it.
#[derive(Clone, Default)]
struct WorkspaceHandle(Option<(AnyWindowHandle, WeakEntity<WorkspaceWindow>)>);
impl Global for WorkspaceHandle {}

/// Runs `f` on the open workspace window. False when there is none.
fn with_window(cx: &mut App, f: impl FnOnce(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>)) -> bool {
    let Some((window, view)) = cx.try_global::<WorkspaceHandle>().cloned().unwrap_or_default().0 else { return false };
    window.update(cx, |_, window, cx| view.update(cx, |w, cx| f(w, window, cx)).is_ok()).unwrap_or(false)
}

/// Shows a connected session: adds it to the open workspace window, or opens one.
pub fn open_session(session: Arc<Session>, cx: &mut App) {
    // Later, because the caller may be in the middle of updating that window.
    cx.defer(move |cx| show_session(session, cx));
}

/// Whether `window` can close now; a connection window asks first when
/// something in it would be lost.
pub fn may_close(window: &mut Window, cx: &mut App) -> bool {
    match cx.try_global::<WorkspaceHandle>().cloned().unwrap_or_default().0 {
        Some((handle, view)) if handle == window.window_handle() => view.update(cx, |w, cx| w.may_close(window, cx)).unwrap_or(true),
        _ => true,
    }
}

fn show_session(session: Arc<Session>, cx: &mut App) {
    let s = session.clone();
    let added = with_window(cx, move |w, window, cx| {
        w.add(s, window, cx);
        window.activate_window();
    });
    if added {
        return;
    }
    let size = size(px(1280.), px(800.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(gpui_kit::size(px(900.), px(600.))),
        // macOS window buttons centered in the 54px title bar, left of the capsules.
        titlebar: Some(TitlebarOptions { title: Some("Quarry".into()), traffic_light_position: Some(point(px(14.), px(20.))), ..TitleBar::title_bar_options() }),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let subs = vec![
                window.observe_window_appearance(|window, cx| crate::theme::apply(Some(window), cx)),
                // What had the focus is gone, such as the last tab: the shortcuts go on working.
                cx.on_focus_lost(window, |w: &mut WorkspaceWindow, window, cx| {
                    if let Some(ws) = w.current().cloned() {
                        ws.read(cx).focus_handle.clone().focus(window, cx);
                    }
                }),
            ];
            let mut w = WorkspaceWindow { workspaces: vec![], active: 0, title: String::new(), closing: false, _subs: subs };
            w.add(session, window, cx);
            let this = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| this.update(cx, |w, cx| w.may_close(window, cx)).unwrap_or(true));
            w
        })
    });
    if let Ok((any, view)) = opened {
        cx.set_global(WorkspaceHandle(Some((any, view.downgrade()))));
    }
}

/// Opens `sql` in an editor tab of the session's workspace, without running it.
pub fn open_script(session: Arc<Session>, title: String, sql: String, cx: &mut App) {
    let id = session.config.id.clone();
    open_session(session, cx);
    cx.defer(move |cx| {
        with_window(cx, |w, window, cx| {
            if let Some(ws) = w.workspaces.iter().find(|w| w.read(cx).session.config.id == id).cloned() {
                ws.update(cx, |ws, cx| ws.open_sql(title, sql, None, window, cx));
            }
        });
    });
}

/// Reads the tables of an open connection again, after something added one.
pub fn reload_items(id: &'static str, cx: &mut App) {
    cx.defer(move |cx| {
        with_window(cx, |w, window, cx| {
            if let Some(ws) = w.workspaces.iter().find(|w| w.read(cx).session.config.id == id).cloned() {
                ws.update(cx, |ws, cx| ws.sidebar.update(cx, |s, cx| s.reload(window, cx)));
            }
        });
    });
}

/// Closes a connection whose database is going away, if it is open.
pub fn close_connection(id: String, cx: &mut App) {
    cx.defer(move |cx| {
        with_window(cx, |w, window, cx| {
            if let Some(ws) = w.workspaces.iter().find(|w| w.read(cx).session.config.id == id).cloned() {
                w.close(ws, window, cx);
            }
        });
    });
}

/// Shows what a new testing database can be asked: the queries in a tab, and
/// the same questions in the AI assistant.
pub fn show_examples(id: String, kind: quarry_core::DriverKind, cx: &mut App) {
    // After the connection has opened, which is later as well.
    cx.defer(move |cx| {
        with_window(cx, |w, window, cx| {
            if let Some(ws) = w.workspaces.iter().find(|w| w.read(cx).session.config.id == id).cloned() {
                ws.update(cx, |ws, cx| {
                    if ws.tabs.is_empty() {
                        ws.open_sql("Examples".into(), quarry_core::testing::script(kind), None, window, cx);
                    }
                    ws.set_assistant(true, window, cx);
                });
            }
        });
    });
}

/// The width of everything in the title bar but the title, the window's own buttons included.
const TITLE_BAR_BUTTONS: f32 = 890.;

pub struct WorkspaceWindow {
    workspaces: Vec<Entity<ConnWorkspace>>,
    active: usize,
    /// What the window's title was last set to.
    title: String,
    /// The user agreed to lose what is unfinished.
    closing: bool,
    _subs: Vec<Subscription>,
}

impl WorkspaceWindow {
    fn add(&mut self, session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.workspaces.iter().position(|w| w.read(cx).session.config.id == session.config.id) {
            self.active = i;
            cx.notify();
            return;
        }
        let ws = cx.new(|cx| {
            let mut w = ConnWorkspace::new(session, window, cx);
            w.restore_tabs(window, cx);
            w
        });
        self._subs.push(cx.observe(&ws, |_, _, cx| cx.notify()));
        self._subs.push(cx.subscribe_in(&ws, window, |this, ws, ev: &WorkspaceEvent, window, cx| match ev {
            WorkspaceEvent::Close => this.close(ws.clone(), window, cx),
        }));
        self.workspaces.push(ws.clone());
        self.active = self.workspaces.len() - 1;
        ws.read(cx).focus_handle.clone().focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, ws: Entity<ConnWorkspace>, window: &mut Window, cx: &mut Context<Self>) {
        let id = ws.read(cx).session.config.id.clone();
        ws.update(cx, |w, cx| w.keep_tabs(cx));
        AppState::get(cx).sessions.disconnect(&id);
        self.workspaces.retain(|w| *w != ws);
        self.active = self.active.min(self.workspaces.len().saturating_sub(1));
        if self.workspaces.is_empty() {
            cx.set_global(WorkspaceHandle::default());
            welcome::open(cx);
            window.remove_window();
        }
        cx.notify();
    }

    /// Whether the window can close now. Asks first when something would be lost.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let lost: Vec<String> = self.workspaces.iter().filter_map(|w| w.read(cx).unfinished(cx)).collect();
        if lost.is_empty() || self.closing {
            for w in &self.workspaces {
                w.update(cx, |w, cx| w.keep_tabs(cx));
            }
            return true;
        }
        let this = cx.entity().downgrade();
        prompt::confirm("Close this window", &format!("{} Close and lose that?", lost.join(" ")), "Close", window, cx, move |window, cx| {
            let _ = this.update(cx, |w, _| w.closing = true);
            window.remove_window();
        });
        false
    }

    fn current(&self) -> Option<&Entity<ConnWorkspace>> {
        self.workspaces.get(self.active)
    }

    fn render_title_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        // The title takes what the buttons leave. Were it wider, it would push the window's own buttons off the edge.
        let mut room = f32::from(window.viewport_size().width) - TITLE_BAR_BUTTONS;
        if crate::update::Updates::label(cx).is_some() {
            room -= 190.;
        }
        let access_labels = room >= 150.;
        if !access_labels {
            room += 125.;
        }
        let Some(ws) = self.current().cloned() else { return TitleBar::new() };
        let w = ws.read(cx);
        let has_changes = w.has_changes(cx);
        let safe = w.session.safe_mode();
        let manual = w.session.kind().is_relational().then(|| w.session.manual_commit());
        let status_ix = (w.session.config.status_color as usize).min(5);
        let title = w.session.title();
        let tag = w.session.config.tag;
        let read_only = w.session.read_only();
        let lock_icon = if safe == SafeMode::Silent { IconName::LockOpen } else { IconName::Lock };
        let on = |f: fn(&mut ConnWorkspace, &mut Window, &mut Context<ConnWorkspace>)| {
            let ws = ws.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| ws.update(cx, |w, cx| f(w, window, cx))
        };
        let safe_menu = {
            let ws = ws.clone();
            div().child(
                gpui_kit::component::button::Button::new("safe-mode")
                    .icon(lock_icon)
                    .small()
                    .rounded(gpui_kit::component::button::ButtonRounded::Large)
                    .ghost()
                    .tooltip("Safe mode level, and when changes are committed")
                    .dropdown_menu(move |menu, _, _| {
                        let menu = SafeMode::ALL.iter().fold(menu, |m, mode| {
                            let (ws, mode) = (ws.clone(), *mode);
                            m.item(PopupMenuItem::new(mode.label()).checked(mode == safe).on_click(move |_, _, cx| {
                                ws.update(cx, |w, cx| w.set_safe_mode(mode, cx));
                            }))
                        });
                        let Some(manual) = manual else { return menu };
                        [("Commit each change by itself", false), ("Commit by hand", true)].into_iter().fold(menu.separator(), |m, (label, on)| {
                            let ws = ws.clone();
                            m.item(PopupMenuItem::new(label).checked(on == manual).on_click(move |_, window, cx| {
                                ws.update(cx, |w, cx| w.set_manual_commit(on, window, cx));
                            }))
                        })
                    }),
            )
        };
        TitleBar::new()
            // The button that the library draws on Linux; elsewhere the system asks `may_close` itself.
            .on_close_window(cx.listener(|this, _, window, cx| {
                if this.may_close(window, cx) {
                    window.remove_window();
                }
            }))
            .h(px(54.))
            // On macOS the window buttons sit at the left edge; keep the capsules clear of them.
            .pl(px(if cfg!(target_os = "macos") { 70. } else { 0. }))
            .bg(p.title_bar)
            .border_color(p.separator)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .child(
                        capsule(cx)
                            .child(capsule_button("toggle-left", IconName::PanelLeft, "Toggle left sidebar", true, cx, on(|w, _, cx| w.toggle_sidebar(cx))))
                            .child(capsule_button("menu", IconName::Menu, "Menu", true, cx, on(|w, window, cx| w.show_menu(window, cx))))
                            .child(capsule_button("connections", IconName::Plug, "Show connections list", true, cx, |_, _, cx| welcome::open(cx))),
                    )
                    .child(
                        capsule(cx)
                            .child(capsule_button("discard", IconName::Undo2, "Discard changes", has_changes, cx, on(|w, window, cx| w.discard(window, cx))))
                            .child(capsule_separator(cx))
                            .child(capsule_button("preview", IconName::Eye, "Preview changes", has_changes, cx, on(|w, window, cx| w.preview(window, cx))))
                            .child(capsule_separator(cx))
                            .child(capsule_button("commit", IconName::Check, with_key("Commit changes", "commit", cx), has_changes, cx, on(|w, window, cx| w.commit(window, cx)))),
                    )
                    .child(
                        capsule(cx)
                            .child(safe_menu)
                            .child(capsule_button("databases", IconName::Database, with_key("Show databases list", "database_list", cx), true, cx, on(|w, window, cx| w.database_list(window, cx))))
                            .child(capsule_text_button("sql", "SQL", with_key("Open SQL editor", "new_query", cx), cx, on(|w, window, cx| w.new_query(window, cx)))),
                    ),
            )
            .child(
                div().flex_1().min_w(px(0.)).px(px(12.)).flex().justify_center().child(
                    h_flex().min_w(px(0.)).gap(px(10.)).child(
                    h_flex()
                        .h(px(30.))
                        .min_w(px(0.))
                        .max_w(px(room.clamp(60., 560.)))
                        .px(px(14.))
                        .gap(px(6.))
                        .rounded(px(6.))
                        .bg(p.status[status_ix])
                        .tinted(&p)
                        .border_1()
                        .border_color(p.button_border)
                        .framed(&p, false)
                        .font_family(p.mono)
                        .text_size(UI_TEXT)
                        .text_color(p.status_text[status_ix])
                        .child(div().truncate().child(title))
                        .when(tag != quarry_core::ConnTag::None, |d| d.child(div().flex_shrink_0().text_color(p.tag(tag)).child(format!("({})", tag.label())))),
                    )
                    .child({
                        let ws = ws.clone();
                        crate::widgets::access_toggle(read_only, access_labels, cx, move |read_only, window, cx| {
                            ws.update(cx, |w, cx| w.set_access(read_only, window, cx));
                        })
                    }),
                ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .mr(px(8.))
                    .children(crate::update::pill(cx))
                    .child(
                        capsule(cx)
                            .child(capsule_button("refresh", IconName::RefreshCw, "Refresh workspace", true, cx, on(|w, window, cx| w.refresh(window, cx))))
                            .child(capsule_button("anything", IconName::Command, with_key("Open anything", "open_anything", cx), true, cx, on(|w, window, cx| w.open_anything(window, cx))))
                            .child(capsule_button("assistant", IconName::Sparkles, with_key("AI assistant", "toggle_assistant", cx), true, cx, on(|w, window, cx| w.toggle_assistant(window, cx)))),
                    )
                    .child(
                        capsule(cx)
                            .child(capsule_button("console", IconName::PanelBottom, with_key("Toggle console log", "toggle_console", cx), true, cx, on(|w, _, cx| w.toggle_console(cx))))
                            .child(capsule_separator(cx))
                            .child(capsule_button("detail", IconName::PanelRight, with_key("Toggle row detail", "toggle_detail", cx), true, cx, on(|w, _, cx| w.toggle_detail(cx)))),
                    ),
            )
    }

    fn render_strip(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        v_flex()
            .w(px(80.))
            .h_full()
            .flex_shrink_0()
            .bg(p.window)
            .surface(&p)
            .border_r_1()
            .border_color(p.separator)
            .children(self.workspaces.iter().enumerate().map(|(i, ws)| {
                let w = ws.read(cx);
                let selected = i == self.active;
                v_flex()
                    .id(("ws", i))
                    .size(px(80.))
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .px(px(2.))
                    .when(selected, |d| d.bg(p.workspace_tab_selected).active_tab(&p).border_y_1().border_color(p.separator))
                    .hover(|s| s.bg(p.workspace_tab_selected))
                    .child(icon(IconName::Database, 15., p.icon))
                    .child(div().text_size(px(10.)).text_center().text_color(p.text).child(w.session.config.display_name()))
                    .tooltip({
                        let t = w.session.title();
                        move |window, cx| gpui_kit::component::tooltip::Tooltip::new(t.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active = i;
                        let h = this.workspaces[i].read(cx).focus_handle.clone();
                        h.focus(window, cx);
                        cx.notify();
                    }))
            }))
    }
}

impl Render for WorkspaceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.current().map(|w| w.read(cx).session.config.display_name()).unwrap_or_default();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let p = cx.palette().clone();
        v_flex()
            .size_full()
            .bg(p.window)
            .surface(&p)
            .text_color(p.text)
            .on_action(cx.listener(|_, _: &OpenConnections, _, cx| welcome::open(cx)))
            .on_action(cx.listener(|_, _: &Preferences, window, cx| crate::preferences::open(window, cx)))
            .child(self.render_title_bar(window, cx))
            .divider(&p, Some(px(54.)))
            .child(
                h_flex()
                    .flex_1()
                    .overflow_hidden()
                    .when(self.workspaces.len() > 1, |d| d.child(self.render_strip(cx)))
                    .when_some(self.current().cloned(), |d, ws| d.child(div().flex_1().h_full().overflow_hidden().child(ws))),
            )
    }
}

// ---------------------------------------------------------------------------

pub enum WorkspaceEvent {
    Close,
}

enum TabContent {
    Data(Entity<DataView>),
    Query(Entity<QueryEditor>),
    /// MongoDB documents or a Redis key's value, as JSON.
    Documents(Entity<DocumentView>),
    /// From last time, not looked at yet: nothing is read for it until then.
    Later(OpenTab),
}

impl TabContent {
    fn has_changes(&self, cx: &App) -> bool {
        match self {
            TabContent::Data(d) => d.read(cx).has_changes(cx),
            TabContent::Query(q) => q.read(cx).has_changes(cx),
            TabContent::Documents(_) | TabContent::Later(_) => false,
        }
    }

    /// The table, collection or key a tab shows.
    fn item(&self, cx: &App) -> Option<Item> {
        match self {
            TabContent::Data(d) => Some(d.read(cx).item.clone()),
            TabContent::Documents(v) => Some(v.read(cx).item.clone()),
            TabContent::Later(OpenTab::Rows { item, .. }) => Some(item.clone()),
            TabContent::Query(_) | TabContent::Later(_) => None,
        }
    }
}

impl TabContent {
    /// What it takes to open this tab again. An empty editor is not worth it.
    fn saved(&self, cx: &App) -> Option<OpenTab> {
        match self {
            TabContent::Data(d) => {
                let d = d.read(cx);
                Some(OpenTab::Rows { item: d.item.clone(), filters: d.filters(cx), documents: false })
            }
            TabContent::Documents(v) => Some(OpenTab::Rows { item: v.read(cx).item.clone(), filters: vec![], documents: true }),
            TabContent::Query(q) => {
                let q = q.read(cx);
                let sql = q.sql(cx);
                (!sql.trim().is_empty()).then(|| OpenTab::Sql { title: q.title.clone(), sql, saved_id: q.saved_id.clone(), file: q.file.as_ref().map(|f| f.path.clone()), edited: q.file_differs(cx) })
            }
            TabContent::Later(t) => Some(t.clone()),
        }
    }
}

struct Tab {
    content: TabContent,
    /// A preview tab is replaced by the next single-clicked item.
    preview: bool,
}

pub struct ConnWorkspace {
    pub session: Arc<Session>,
    sidebar: Entity<Sidebar>,
    row_detail: Entity<RowDetail>,
    /// Created the first time the pane opens; keeps its chat while hidden.
    assistant: Option<Entity<AssistantPanel>>,
    show_assistant: bool,
    tabs: Vec<Tab>,
    tab_scroll: ScrollHandle,
    /// Files that are being dragged over the window.
    dragged: Option<Vec<std::path::PathBuf>>,
    active_tab: Option<usize>,
    /// Tabs that were closed, the newest last.
    closed: Vec<OpenTab>,
    /// The open tabs as they were last written to disk.
    kept: OpenTabs,
    show_sidebar: bool,
    show_detail: bool,
    show_console: bool,
    console: Vec<(String, String)>,
    query_counter: usize,
    pub focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<WorkspaceEvent> for ConnWorkspace {}

impl ConnWorkspace {
    fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|cx| Sidebar::new(session.clone(), window, cx));
        let row_detail = cx.new(|cx| RowDetail::new(window, cx));
        let subs = vec![
            cx.subscribe_in(&sidebar, window, Self::on_sidebar_event),
            cx.subscribe_in(&row_detail, window, |w, _, crate::row_detail::OpenLinked(table, filters), window, cx| {
                let item = Item { table: table.clone(), kind: quarry_core::ItemKind::Table, comment: None };
                w.open_item(item, filters.clone(), true, window, cx);
            }),
            cx.subscribe_in(&row_detail, window, |w, _, _: &crate::row_detail::Done, window, cx| match w.active_tab.and_then(|i| w.tabs.get(i)).map(|t| &t.content) {
                Some(TabContent::Data(d)) => d.clone().update(cx, |d, cx| d.focus_rows(window, cx)),
                Some(TabContent::Query(q)) => q.clone().update(cx, |q, cx| q.focus_rows(window, cx)),
                _ => {}
            }),
        ];
        Self {
            session,
            sidebar,
            row_detail,
            assistant: None,
            show_assistant: false,
            tabs: vec![],
            tab_scroll: ScrollHandle::new(),
            active_tab: None,
            closed: vec![],
            kept: OpenTabs::default(),
            show_sidebar: true,
            show_detail: AppState::get(cx).settings.show_row_detail,
            show_console: false,
            console: vec![],
            query_counter: 0,
            focus_handle: cx.focus_handle(),
            dragged: None,
            _subs: subs,
        }
    }

    /// Brings back the tabs of last time, and keeps those of this time.
    fn restore_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if AppState::get(cx).settings.restore_tabs {
            let open = OpenTabs::load(&self.session.config.id).on(&self.session.database());
            self.query_counter = open.tabs.iter().filter(|t| matches!(t, OpenTab::Sql { saved_id: None, .. })).count();
            self.tabs = open.tabs.iter().map(|t| Tab { content: TabContent::Later(t.clone()), preview: false }).collect();
            if !self.tabs.is_empty() {
                self.activate(open.active.min(self.tabs.len() - 1), window, cx);
            }
            self.kept = open;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                if this.update(cx, |w, cx| w.keep_tabs(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Writes the open tabs down if they changed.
    fn keep_tabs(&mut self, cx: &App) {
        if !AppState::get(cx).settings.restore_tabs {
            return;
        }
        let mut open = OpenTabs { database: self.session.database(), ..OpenTabs::default() };
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(t) = t.content.saved(cx) {
                if Some(i) == self.active_tab {
                    open.active = open.tabs.len();
                }
                open.tabs.push(t);
            }
        }
        if open != self.kept && open.save(&self.session.config.id).is_ok() {
            self.kept = open;
        }
    }

    fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.closed.pop() else { return };
        self.tabs.push(Tab { content: TabContent::Later(t), preview: false });
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn log(&mut self, sql: String, cx: &mut Context<Self>) {
        let now = time_of_day();
        self.console.push((now, sql));
        if self.console.len() > 1000 {
            self.console.remove(0);
        }
        cx.notify();
    }

    fn has_changes(&self, cx: &App) -> bool {
        self.tabs.iter().any(|t| t.content.has_changes(cx))
    }

    fn active_data(&self) -> Option<Entity<DataView>> {
        match self.active_tab.and_then(|i| self.tabs.get(i)).map(|t| &t.content) {
            Some(TabContent::Data(d)) => Some(d.clone()),
            _ => None,
        }
    }

    fn active_query(&self) -> Option<Entity<QueryEditor>> {
        match self.active_tab.and_then(|i| self.tabs.get(i)).map(|t| &t.content) {
            Some(TabContent::Query(q)) => Some(q.clone()),
            _ => None,
        }
    }

    fn on_sidebar_event(&mut self, _: &Entity<Sidebar>, ev: &SidebarEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            SidebarEvent::Open(item) => self.open_item(item.clone(), vec![], false, window, cx),
            SidebarEvent::OpenPath(path) => self.open_path(path.clone(), window, cx),
            SidebarEvent::Filled(item) => {
                self.open_item(item.clone(), vec![], false, window, cx);
                self.reload(window, cx);
            }
            SidebarEvent::OpenNewTab(item) => self.open_item(item.clone(), vec![], true, window, cx),
            SidebarEvent::OpenStructure(item) => {
                self.open_item(item.clone(), vec![], true, window, cx);
                if let Some(d) = self.active_data() {
                    d.update(cx, |d, cx| d.set_mode(Mode::Structure, cx));
                }
            }
            SidebarEvent::OpenSql { title, sql, saved_id } => {
                self.open_sql(title.clone(), sql.clone(), saved_id.clone(), window, cx)
            }
            SidebarEvent::History(item) => crate::change_history::open(self.session.clone(), cx.entity().downgrade(), item.table.clone(), None, window, cx),
            SidebarEvent::ShowDdl(item) => self.show_ddl(item.clone(), window, cx),
            SidebarEvent::Log(sql) => self.log(sql.clone(), cx),
            SidebarEvent::SchemaChanged => {
                let schema = self.session.schema().unwrap_or_default();
                self.log(format!("-- switched to schema {schema}"), cx);
                self.refresh_editors(cx);
            }
            SidebarEvent::PickDatabase => self.database_list(window, cx),
        }
    }

    /// Autocomplete of open SQL editors follows the current schema and database.
    fn refresh_editors(&mut self, cx: &mut Context<Self>) {
        for t in &self.tabs {
            if let TabContent::Query(q) = &t.content {
                q.update(cx, |q, cx| q.reload_catalog(cx));
            }
        }
        cx.notify();
    }

    pub fn open_item(&mut self, item: Item, filters: Vec<Filter>, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !item.kind.has_rows() {
            self.show_ddl(item, window, cx);
            return;
        }
        if filters.is_empty() {
            if let Some(i) = self.tabs.iter().position(|t| t.content.item(cx).as_ref() == Some(&item)) {
                if new_tab {
                    self.tabs[i].preview = false;
                }
                self.activate(i, window, cx);
                return;
            }
        }
        // MongoDB and Redis open as documents; the grid is a click away.
        let content = if !self.session.kind().is_sql() && filters.is_empty() {
            TabContent::Documents(self.make_documents(item, window, cx))
        } else {
            TabContent::Data(self.make_data(item, filters, window, cx))
        };
        let tab = Tab { content, preview: !new_tab };
        let reuse = self.active_tab.filter(|i| {
            self.tabs.get(*i).is_some_and(|t| {
                t.preview
                    && match &t.content {
                        TabContent::Data(d) => !d.read(cx).has_changes(cx),
                        TabContent::Documents(_) => true,
                        TabContent::Query(_) | TabContent::Later(_) => false,
                    }
            })
        });
        match reuse {
            Some(i) if !new_tab => {
                self.tabs[i] = tab;
                self.activate(i, window, cx);
            }
            _ => {
                self.tabs.push(tab);
                self.activate(self.tabs.len() - 1, window, cx);
            }
        }
    }

    fn make_data(&mut self, item: Item, filters: Vec<Filter>, window: &mut Window, cx: &mut Context<Self>) -> Entity<DataView> {
        let view = cx.new(|cx| DataView::new(self.session.clone(), item, filters, window, cx));
        self._subs.push(cx.subscribe_in(&view, window, |this, view, ev: &DataViewEvent, window, cx| match ev {
            DataViewEvent::Changed => cx.notify(),
            DataViewEvent::Stop => this.stop(window, cx),
            DataViewEvent::Log(sql) => this.log(sql.clone(), cx),
            DataViewEvent::RowSelected(snap) => {
                let view = view.downgrade();
                let sink: crate::data_view::CellSink = std::rc::Rc::new(move |r, c, v, cx| _ = view.update(cx, |d, cx| d.type_in(r, c, v, cx)));
                this.show_row(snap.clone(), Some(sink), window, cx)
            }
            DataViewEvent::OpenTable(item, filters) => this.open_item(item.clone(), filters.clone(), true, window, cx),
            DataViewEvent::OpenHistory(key) => {
                let table = view.read(cx).item.table.clone();
                crate::change_history::open(this.session.clone(), cx.entity().downgrade(), table, key.clone(), window, cx);
            }
            DataViewEvent::OpenSql(sql) => this.open_sql("Query".into(), sql.clone(), None, window, cx),
            DataViewEvent::ShowDocuments => {
                if view.read(cx).has_changes(cx) {
                    return prompt::error("Uncommitted changes", "Commit or discard the staged changes before switching to JSON.", window, cx);
                }
                let item = view.read(cx).item.clone();
                this.switch_view(&item, true, window, cx);
            }
        }));
        view
    }

    fn make_documents(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) -> Entity<DocumentView> {
        let view = cx.new(|cx| DocumentView::new(self.session.clone(), item, window, cx));
        self._subs.push(cx.subscribe_in(&view, window, |this, view, ev: &DocumentViewEvent, window, cx| match ev {
            DocumentViewEvent::Log(s) => this.log(s.clone(), cx),
            DocumentViewEvent::OpenSql(s) => this.open_sql("Query".into(), s.clone(), None, window, cx),
            DocumentViewEvent::ShowTable => {
                let item = view.read(cx).item.clone();
                this.switch_view(&item, false, window, cx);
            }
        }));
        view
    }

    /// Shows an open item as documents or as the table grid, in its tab.
    fn switch_view(&mut self, item: &Item, documents: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.content.item(cx).as_ref() == Some(item)) else { return };
        self.tabs[i].content = if documents {
            TabContent::Documents(self.make_documents(item.clone(), window, cx))
        } else {
            TabContent::Data(self.make_data(item.clone(), vec![], window, cx))
        };
        self.tabs[i].preview = false;
        self.activate(i, window, cx);
    }

    fn active_documents(&self) -> Option<Entity<DocumentView>> {
        match self.active_tab.and_then(|i| self.tabs.get(i)).map(|t| &t.content) {
            Some(TabContent::Documents(v)) => Some(v.clone()),
            _ => None,
        }
    }

    pub fn open_sql(&mut self, title: String, sql: String, saved_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = &saved_id {
            let is_it = |t: &Tab| match &t.content {
                TabContent::Query(q) => q.read(cx).saved_id.as_ref() == Some(id),
                TabContent::Later(OpenTab::Sql { saved_id, .. }) => saved_id.as_ref() == Some(id),
                _ => false,
            };
            if let Some(i) = self.tabs.iter().position(is_it) {
                self.activate(i, window, cx);
                return;
            }
        }
        let editor = self.make_query(title, sql, saved_id, window, cx);
        self.tabs.push(Tab { content: TabContent::Query(editor.clone()), preview: false });
        self.activate(self.tabs.len() - 1, window, cx);
        let h = editor.read(cx).editor_focus(cx);
        window.focus(&h, cx);
    }

    fn make_query(&mut self, title: String, sql: String, saved_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Entity<QueryEditor> {
        let editor = cx.new(|cx| {
            let mut e = QueryEditor::new(self.session.clone(), title, sql, window, cx);
            e.saved_id = saved_id;
            e
        });
        self._subs.push(cx.subscribe_in(&editor, window, |this, editor, ev: &QueryEvent, window, cx| match ev {
            QueryEvent::Log(sql) => {
                this.log(sql.clone(), cx);
                this.sidebar.update(cx, |s, cx| s.refresh_history(cx));
            }
            QueryEvent::RowSelected(snap) => {
                let editor = editor.downgrade();
                let sink: crate::data_view::CellSink = std::rc::Rc::new(move |r, c, v, cx| _ = editor.update(cx, |e, cx| e.type_in(r, c, v, cx)));
                this.show_row(snap.clone(), Some(sink), window, cx)
            }
            QueryEvent::Changed => cx.notify(),
            QueryEvent::Stop => this.stop(window, cx),
            QueryEvent::AskAi(prompt) => this.ask_ai(prompt.clone(), window, cx),
        }));
        editor
    }

    fn show_ddl(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let it = item.clone();
            let r = db(async move { session.ddl(&it).await }).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(ddl) => {
                    // The second click of a double click finds it open.
                    let open = this.tabs.iter().position(|t| matches!(&t.content, TabContent::Query(q) if q.read(cx).title == item.name() && q.read(cx).sql(cx) == ddl));
                    match open {
                        Some(i) => this.activate(i, window, cx),
                        None => this.open_sql(item.name().to_string(), ddl, None, window, cx),
                    }
                }
                Err(e) => prompt::error("Could not load definition", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    fn show_row(&mut self, snap: Option<RowSnapshot>, source: Option<crate::data_view::CellSink>, window: &mut Window, cx: &mut Context<Self>) {
        self.row_detail.update(cx, |r, cx| r.set_row(snap, source, window, cx));
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(TabContent::Later(t)) = self.tabs.get(i).map(|t| &t.content) {
            let content = match t.clone() {
                OpenTab::Sql { title, sql, saved_id, file, edited } => {
                    let file = file.and_then(|f| SqlFile::open(&f).ok()).map(|f| if edited { f.unsure() } else { f });
                    let sql = file.as_ref().filter(|_| !edited).map_or(sql, |f| f.text.clone());
                    let editor = self.make_query(title, sql, saved_id, window, cx);
                    editor.update(cx, |e, _| e.file = file);
                    TabContent::Query(editor)
                }
                OpenTab::Rows { item, documents: true, .. } => TabContent::Documents(self.make_documents(item, window, cx)),
                OpenTab::Rows { item, filters, .. } => TabContent::Data(self.make_data(item, filters, window, cx)),
            };
            self.tabs[i].content = content;
        }
        self.active_tab = Some(i);
        self.tab_scroll.scroll_to_item(i);
        // Tabs that come back have no place before they are drawn once.
        let scroll = self.tab_scroll.clone();
        cx.on_next_frame(window, move |_, _, cx| {
            scroll.scroll_to_item(i);
            cx.notify();
        });
        self.row_detail.update(cx, |r, cx| r.set_row(None, None, window, cx));
        match self.tabs.get(i).map(|t| &t.content) {
            Some(TabContent::Data(d)) => d.read(cx).focus_handle(cx).focus(window, cx),
            Some(TabContent::Documents(v)) => v.read(cx).focus_handle(cx).focus(window, cx),
            Some(TabContent::Query(q)) => {
                let q = q.clone();
                q.update(cx, |q, cx| q.follow_file(window, cx));
                let h = q.read(cx).editor_focus(cx);
                window.focus(&h, cx);
            }
            Some(TabContent::Later(_)) | None => {}
        }
        cx.notify();
    }

    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self.tabs.get(i).is_some_and(|t| t.content.has_changes(cx));
        if let Some(TabContent::Query(q)) = self.tabs.get(i).map(|t| &t.content)
            && q.read(cx).file_differs(cx)
        {
            let this = cx.entity().downgrade();
            let says = format!("What you changed in {} is not in the file yet.", q.read(cx).title);
            return prompt::confirm("File not saved", &says, "Close without saving", window, cx, move |window, cx| {
                let _ = this.update(cx, |w, cx| w.remove_tab(i, window, cx));
            });
        }
        if dirty {
            let this = cx.entity().downgrade();
            prompt::confirm("Unsaved changes", "This tab has uncommitted changes. Close it and discard them?", "Discard", window, cx, move |window, cx| {
                let _ = this.update(cx, |w, cx| w.remove_tab(i, window, cx));
            });
        } else {
            self.remove_tab(i, window, cx);
        }
    }

    fn remove_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        if let Some(t) = self.tabs.remove(i).content.saved(cx) {
            self.closed.push(t);
            if self.closed.len() > 30 {
                self.closed.remove(0);
            }
        }
        self.active_tab = if self.tabs.is_empty() { None } else { Some(i.min(self.tabs.len() - 1)) };
        if let Some(a) = self.active_tab {
            self.activate(a, window, cx);
        }
        cx.notify();
    }

    fn new_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_counter += 1;
        let base = match self.session.kind() {
            quarry_core::DriverKind::Redis => "Commands",
            quarry_core::DriverKind::MongoDb => "Query",
            _ => "SQL Query",
        };
        let title = if self.query_counter == 1 { base.to_string() } else { format!("{base} {}", self.query_counter) };
        self.open_sql(title, String::new(), None, window, cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.show_sidebar = !self.show_sidebar;
        cx.notify();
    }

    fn toggle_detail(&mut self, cx: &mut Context<Self>) {
        self.show_detail = !self.show_detail;
        let show = self.show_detail;
        cx.update_global::<AppState, _>(|s, _| {
            s.settings.show_row_detail = show;
            s.settings.save();
        });
        cx.notify();
    }

    fn toggle_console(&mut self, cx: &mut Context<Self>) {
        self.show_console = !self.show_console;
        cx.notify();
    }

    fn assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<AssistantPanel> {
        if let Some(a) = &self.assistant {
            return a.clone();
        }
        let panel = cx.new(|cx| AssistantPanel::new(self.session.clone(), window, cx));
        self._subs.push(cx.subscribe_in(&panel, window, |this, _, ev: &AssistantEvent, window, cx| match ev {
            AssistantEvent::OpenSql { sql, run } => {
                this.open_sql("AI Query".into(), sql.clone(), None, window, cx);
                if let Some(q) = this.active_query().filter(|_| *run) {
                    q.update(cx, |q, cx| q.run_all(window, cx));
                }
            }
            AssistantEvent::Close => this.toggle_assistant(window, cx),
        }));
        self.assistant = Some(panel.clone());
        panel
    }

    fn set_assistant(&mut self, show: bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<AssistantPanel> {
        self.show_assistant = show;
        // The row detail pane makes room for the chat and comes back after it.
        self.show_detail = !show && AppState::get(cx).settings.show_row_detail;
        cx.notify();
        self.assistant(window, cx)
    }

    fn toggle_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.set_assistant(!self.show_assistant, window, cx);
        if self.show_assistant {
            let h = panel.read(cx).focus_handle(cx);
            window.focus(&h, cx);
        }
    }

    /// Opens the assistant and sends `prompt`.
    pub fn ask_ai(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.set_assistant(true, window, cx);
        panel.update(cx, |p, cx| p.send(prompt, window, cx));
    }

    /// The title bar's toggle: read-only mode, or full access to change data.
    fn set_access(&mut self, read_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        if read_only == self.session.read_only() {
            return;
        }
        if read_only && self.has_changes(cx) {
            return prompt::error("Uncommitted changes", "Commit or discard your changes before switching to read-only mode.", window, cx);
        }
        if !read_only && self.session.config.tag == quarry_core::ConnTag::Production {
            let name = self.session.config.display_name();
            let this = cx.entity().downgrade();
            // The dialog answers later, outside this update, so updating the workspace there is fine.
            prompt::confirm(
                "Full access",
                &format!("{name} is tagged production. Allow changes to its data and structure?"),
                "Allow changes",
                window,
                cx,
                move |window, cx| {
                    let _ = this.update(cx, |w, cx| w.apply_access(read_only, window, cx));
                },
            );
        } else {
            // Already inside this workspace's update (the toggle's click): continue here,
            // since updating the workspace again from within its own update panics.
            self.apply_access(read_only, window, cx);
        }
    }

    fn apply_access(&mut self, read_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.set_read_only(read_only).await }).await;
            let _ = this.update_in(cx, |w, window, cx| match r {
                Ok(()) => w.access_changed(window, cx),
                Err(e) => prompt::error("Could not switch mode", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    /// Open tabs, the sidebar and the row detail follow the new mode.
    fn access_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read_only = self.session.read_only();
        for t in &self.tabs {
            match &t.content {
                TabContent::Data(d) => d.update(cx, |d, cx| d.refresh_access(window, cx)),
                TabContent::Documents(v) => v.update(cx, |_, cx| cx.notify()),
                TabContent::Query(q) => q.update(cx, |q, cx| q.refresh_access(cx)),
                TabContent::Later(_) => {}
            }
        }
        self.row_detail.update(cx, |r, cx| r.set_row(None, None, window, cx));
        self.sidebar.update(cx, |_, cx| cx.notify());
        self.log(if read_only { "-- read-only mode: changes are refused".into() } else { "-- full access: changes allowed".into() }, cx);
        cx.notify();
    }

    fn set_safe_mode(&mut self, mode: SafeMode, cx: &mut Context<Self>) {
        self.session.set_safe_mode(mode);
        let id = self.session.config.id.clone();
        cx.update_global::<AppState, _>(|s, _| {
            if let Some(mut c) = s.store.find(&id).cloned() {
                c.safe_mode = mode;
                let _ = s.store.upsert(c);
            }
        });
        cx.notify();
    }

    fn set_manual_commit(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.session.set_manual_commit(on) {
            return prompt::error("Could not switch", &format!("{e:#}"), window, cx);
        }
        let id = self.session.config.id.clone();
        cx.update_global::<AppState, _>(|s, _| {
            if let Some(mut c) = s.store.find(&id).cloned() {
                c.manual_commit = on;
                let _ = s.store.upsert(c);
            }
        });
        for t in &self.tabs {
            if let TabContent::Query(q) = &t.content {
                q.update(cx, |_, cx| cx.notify());
            }
        }
        cx.notify();
    }

    /// Commits the open transaction, or takes everything in it back.
    fn end_transaction(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { if commit { session.commit().await } else { session.rollback().await } }).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(()) => {
                    this.log(if commit { "COMMIT".into() } else { "ROLLBACK".into() }, cx);
                    if !commit {
                        // Tables and rows from before it are back.
                        this.sidebar.update(cx, |s, cx| s.reload(window, cx));
                        this.rows_changed(None, window, cx);
                    }
                }
                Err(e) => prompt::error(if commit { "Could not commit" } else { "Could not roll back" }, &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    /// Stops the running query, or the table that is being read.
    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let busy = self.tabs.iter().any(|t| match &t.content {
            TabContent::Data(d) => d.read(cx).busy(),
            TabContent::Query(q) => q.read(cx).running(),
            TabContent::Documents(d) => d.read(cx).busy(),
            TabContent::Later(_) => false,
        });
        if !busy {
            return;
        }
        if self.active_query().is_some_and(|q| q.update(cx, |q, cx| q.stop_everywhere(cx))) {
            return;
        }
        let session = self.session.clone();
        let open = session.transaction().is_some();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.stop().await }).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(false) => this.log("-- stopped".into(), cx),
                Ok(true) => {
                    this.log("-- stopped by opening a new connection".into(), cx);
                    if open {
                        prompt::info("Stopped", "This server can only be stopped by closing the connection, so the open transaction was rolled back.", window, cx);
                    }
                }
                Err(e) => prompt::error("Could not stop", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    /// What would be lost if the connection closed now.
    fn unfinished(&self, cx: &App) -> Option<String> {
        let name = self.session.config.display_name();
        match (self.session.transaction(), self.has_changes(cx)) {
            (Some(t), _) => Some(format!("{name} has an open transaction with {}, not committed yet.", quarry_core::chart::count(t.changes as u64, "change"))),
            (None, true) => Some(format!("{name} has edited rows that are not saved yet.")),
            _ => None,
        }
    }

    fn render_transaction(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = self.session.transaction()?;
        let p = cx.palette().clone();
        Some(
            h_flex()
                .h(px(34.))
                .px(px(10.))
                .gap(px(8.))
                .flex_shrink_0()
                .bg(p.warning.opacity(0.12))
                .border_b_1()
                .border_color(p.separator)
                .text_size(UI_TEXT)
                .text_color(p.text)
                .child(icon(IconName::CircleDot, 13., p.warning))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .child(format!("Transaction open since {}: {}, not committed yet", t.since.format("%H:%M"), quarry_core::chart::count(t.changes as u64, "change"))),
                )
                .child(Button::new("tx-rollback").label("Roll back").xsmall().outline().on_click(cx.listener(|w, _, window, cx| w.end_transaction(false, window, cx))))
                .child(Button::new("tx-commit").label("Commit").xsmall().primary().on_click(cx.listener(|w, _, window, cx| w.end_transaction(true, window, cx)))),
        )
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.active_data() {
            d.update(cx, |d, cx| d.commit(window, cx));
        } else if let Some(q) = self.active_query() {
            q.update(cx, |q, cx| q.commit(window, cx));
        }
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.active_data() {
            d.update(cx, |d, cx| d.discard(window, cx));
        } else if let Some(q) = self.active_query() {
            q.update(cx, |q, cx| q.discard(cx));
        }
    }

    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.active_data() {
            d.update(cx, |d, cx| d.preview(window, cx));
        } else if let Some(q) = self.active_query().filter(|q| q.read(cx).has_changes(cx)) {
            q.update(cx, |q, cx| q.preview(window, cx));
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.active_data() {
            d.update(cx, |d, cx| d.reload(window, cx));
        }
        if let Some(v) = self.active_documents() {
            v.update(cx, |v, cx| v.reload(window, cx));
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.update(cx, |s, cx| s.reload(window, cx));
        self.reload(window, cx);
    }

    fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.reconnect().await }).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(()) => this.refresh(window, cx),
                Err(e) => prompt::error("Reconnect failed", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(lost) = self.unfinished(cx) {
            let this = cx.entity().downgrade();
            prompt::confirm("Disconnect", &format!("{lost} Disconnect and lose that?"), "Disconnect", window, cx, move |_, cx| {
                let _ = this.update(cx, |_, cx| cx.emit(WorkspaceEvent::Close));
            });
        } else {
            cx.emit(WorkspaceEvent::Close);
        }
    }

    fn database_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let s = session.clone();
            let dbs = db(async move { s.list_databases().await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let dbs = match dbs {
                    Ok(d) => d,
                    Err(e) => return prompt::error("Could not list databases", &format!("{e:#}"), window, cx),
                };
                let current = this.session.database();
                let items = dbs
                    .iter()
                    .map(|d| PickerItem { label: d.clone(), detail: if *d == current { "current".into() } else { String::new() }, icon: IconName::Database })
                    .collect();
                let this = cx.entity().downgrade();
                picker::open("Open database", "Search for database...", items, window, cx, move |ix, window, cx| {
                    let name = dbs[ix].clone();
                    let _ = this.update(cx, |w, cx| w.switch_database(name, window, cx));
                });
            });
        })
        .detach();
    }

    fn switch_database(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_changes(cx) {
            prompt::error("Uncommitted changes", "Commit or discard your changes before switching database.", window, cx);
            return;
        }
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.switch_database(&name).await }).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(()) => {
                    this.tabs.retain(|t| matches!(t.content, TabContent::Query(_) | TabContent::Later(OpenTab::Sql { .. })));
                    this.closed.retain(|t| matches!(t, OpenTab::Sql { .. }));
                    this.active_tab = None;
                    if let Some(last) = this.tabs.len().checked_sub(1) {
                        this.activate(last, window, cx);
                    }
                    this.sidebar.update(cx, |s, cx| s.reload(window, cx));
                    this.refresh_editors(cx);
                }
                Err(e) => prompt::error("Could not open database", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    fn find_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.kind() == quarry_core::DriverKind::Redis {
            return prompt::error("Not on Redis", "Redis keys are found by name: use the search field above the list.", window, cx);
        }
        let this = cx.entity().downgrade();
        crate::find_value::open(self.session.clone(), window, cx, move |item, filters, window, cx| {
            let _ = this.update(cx, |w, cx| w.open_item(item, filters, true, window, cx));
        });
    }

    fn open_anything(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<Item> = self.sidebar.read(cx).items().to_vec();
        let saved: Vec<quarry_core::store::SavedQuery> = AppState::get(cx).saved.for_connection(&self.session.config.id).into_iter().cloned().collect();
        let mut entries: Vec<PickerItem> = items
            .iter()
            .map(|i| PickerItem { label: i.name().to_string(), detail: i.kind.section().trim_end_matches('s').to_lowercase(), icon: item_icon(i.kind) })
            .collect();
        entries.extend(saved.iter().map(|q| PickerItem { label: q.name.clone(), detail: "saved query".into(), icon: IconName::FileCode }));
        let this = cx.entity().downgrade();
        picker::open("Open anything", "Search for table, view, function, query...", entries, window, cx, move |ix, window, cx| {
            let _ = this.update(cx, |w, cx| {
                if let Some(item) = items.get(ix) {
                    w.open_item(item.clone(), vec![], true, window, cx);
                } else if let Some(q) = saved.get(ix - items.len()) {
                    w.open_sql(q.name.clone(), q.sql.clone(), Some(q.id.clone()), window, cx);
                }
            });
        });
    }

    /// Files let go over the window: SQL opens, a table of data becomes one.
    /// On X11 the position of a dragged file comes unscaled, so on a screen
    /// with 2x scaling a drop past the first quarter of the window counts as
    /// one outside of it. The window only hears of drops on itself.
    fn dropped_outside(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.dragged.take();
        if let Some(paths) = paths.filter(|_| cx.has_active_drag() && outside(ev.position, window.viewport_size())) {
            self.dropped(paths, window, cx);
        }
    }

    fn dropped(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            let kind = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            match kind.as_str() {
                "sql" | "txt" => self.open_path(path, window, cx),
                "csv" | "tsv" | "json" | "jsonl" | "ndjson" | "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => {
                    return self.sidebar.update(cx, |s, cx| s.new_table_from(path, window, cx));
                }
                _ => return prompt::error("Not a file for here", "Drop a .sql file to open it, or a CSV, Excel or JSON file to make a table of it.", window, cx),
            }
        }
    }

    fn open_path(&mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // A file is open once.
        let is_it = |t: &Tab| match &t.content {
            TabContent::Query(q) => q.read(cx).file.as_ref().is_some_and(|f| f.path == path),
            TabContent::Later(OpenTab::Sql { file, .. }) => file.as_ref() == Some(&path),
            _ => false,
        };
        if let Some(i) = self.tabs.iter().position(is_it) {
            return self.activate(i, window, cx);
        }
        match SqlFile::open(&path) {
            Ok(f) => {
                self.open_sql(f.name(), f.text.clone(), None, window, cx);
                if let Some(q) = self.active_query() {
                    q.update(cx, |q, cx| {
                        q.file = Some(f);
                        cx.notify();
                    });
                }
            }
            Err(e) => prompt::error("Could not open file", &format!("{e:#}"), window, cx),
        }
    }

    fn open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            for path in paths {
                let _ = this.update_in(cx, |w, window, cx| w.open_path(path, window, cx));
            }
        })
        .detach();
    }

    fn show_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        type Run = fn(&mut ConnWorkspace, &mut Window, &mut Context<ConnWorkspace>);
        let entry = |text: &str, key: &str, icon: IconName, run: Run, cx: &App| {
            (PickerItem { label: text.into(), detail: if key.is_empty() { String::new() } else { label(key, cx) }, icon }, run)
        };
        let entries: Vec<(PickerItem, Run)> = vec![
            entry("New SQL query", "new_query", IconName::FileCode, |w, window, cx| w.new_query(window, cx), cx),
            entry("Open anything", "open_anything", IconName::Search, |w, window, cx| w.open_anything(window, cx), cx),
            entry("Find a value in all tables", "find_value", IconName::Search, |w, window, cx| w.find_value(window, cx), cx),
            entry("Open database", "database_list", IconName::Database, |w, window, cx| w.database_list(window, cx), cx),
            entry("Open SQL file...", "open_file", IconName::FolderOpen, |w, window, cx| w.open_file(window, cx), cx),
            entry("Saved changes and undo", "saved_changes", IconName::RotateCcwClock, |w, window, cx| w.saved_changes(window, cx), cx),
            entry("Reopen closed tab", "reopen_tab", IconName::Undo2, |w, window, cx| w.reopen_tab(window, cx), cx),
            entry("Stop what is running", "stop", IconName::Square, |w, window, cx| w.stop(window, cx), cx),
            entry("Dashboards", "", IconName::LayoutDashboard, |_, _, cx| crate::dashboards::open(cx), cx),
            entry("Tools...", "", IconName::Wrench, |_, _, cx| crate::tools::open_last(cx), cx),
            entry("Processes", "process_list", IconName::Cpu, |w, window, cx| crate::processes::open(w.session.clone(), window, cx), cx),
            entry("AI assistant", "toggle_assistant", IconName::Sparkles, |w, window, cx| w.toggle_assistant(window, cx), cx),
            entry("Reconnect", "reconnect", IconName::RefreshCw, |w, window, cx| w.reconnect(window, cx), cx),
            entry("Disconnect", "disconnect", IconName::Unplug, |w, window, cx| w.disconnect(window, cx), cx),
            entry("Preferences", "preferences", IconName::Settings, |_, window, cx| crate::preferences::open(window, cx), cx),
            entry("Keyboard shortcuts", "show_shortcuts", IconName::Keyboard, |_, window, cx| crate::shortcuts::open(window, cx), cx),
            entry("Check for updates...", "check_for_updates", IconName::CircleArrowUp, |_, window, cx| crate::update::check_now(window, cx), cx),
        ];
        let (items, runs): (Vec<PickerItem>, Vec<Run>) = entries.into_iter().unzip();
        let this = cx.entity().downgrade();
        picker::open("Menu", "Search for command...", items, window, cx, move |ix, window, cx| {
            let _ = this.update(cx, |w, cx| runs[ix](w, window, cx));
        });
    }

    fn saved_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::saved_changes::open(self.session.clone(), cx.entity().downgrade(), window, cx);
    }

    /// Rows changed behind the open tabs, those of `table` or of any: show
    /// them, unless edits are staged.
    pub fn rows_changed(&mut self, table: Option<&TableRef>, window: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            match &t.content {
                TabContent::Data(d) if !d.read(cx).has_changes(cx) => d.update(cx, |d, cx| d.reload(window, cx)),
                TabContent::Query(q) => q.update(cx, |q, cx| q.rows_changed(table, window, cx)),
                _ => {}
            }
        }
        self.sidebar.update(cx, |s, cx| s.refresh_history(cx));
    }

    fn render_tab_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        h_flex()
            .id("tab-bar")
            .h(px(30.))
            .px(px(2.))
            .gap(px(2.))
            .flex_shrink_0()
            .bg(p.tab)
            .surface(&p)
            .border_b_1()
            .border_color(p.separator)
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .children(self.tabs.iter().enumerate().map(|(i, t)| {
                let (title, dirty, tab_icon) = match &t.content {
                    TabContent::Data(d) => {
                        let d = d.read(cx);
                        (d.title(), d.has_changes(cx), IconName::Table)
                    }
                    TabContent::Query(q) => (q.read(cx).title.clone(), q.read(cx).has_changes(cx) || q.read(cx).file_differs(cx), IconName::FileCode),
                    TabContent::Documents(v) => (v.read(cx).title(), false, IconName::Braces),
                    TabContent::Later(OpenTab::Sql { title, .. }) => (title.clone(), false, IconName::FileCode),
                    TabContent::Later(OpenTab::Rows { item, documents, .. }) => (item.name().to_string(), false, if *documents { IconName::Braces } else { IconName::Table }),
                };
                let active = Some(i) == self.active_tab;
                h_flex()
                    .id(("tab", i))
                    .group("tab")
                    .h(px(26.))
                    .min_w(px(110.))
                    .max_w(px(220.))
                    .flex_shrink_0()
                    .pl(px(24.))
                    .pr(px(4.))
                    .gap(px(4.))
                    .rounded(px(14.))
                    .text_size(UI_TEXT)
                    .text_color(p.text)
                    .when(active, |d| d.bg(p.tab_selected).active_tab(&p))
                    .hover(|s| s.bg(p.tab_selected))
                    .child(icon(tab_icon, 11., p.secondary_text))
                    .child(div().flex_1().truncate().when(t.preview, |d| d.italic()).child(if dirty { format!("{title} *") } else { title }))
                    .child(
                        div()
                            .id(("close", i))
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
                                w.close_tab(i, window, cx)
                            })),
                    )
                    .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                        if crate::widgets::is_double(ev) {
                            w.tabs[i].preview = false;
                        }
                        w.activate(i, window, cx)
                    }))
            }))
    }

    fn render_console(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        v_flex()
            .h(px(180.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.separator)
            .child(
                div()
                    .id("console")
                    .flex_1()
                    .p(px(6.))
                    .overflow_y_scroll()
                    .font_family(p.mono)
                    .text_size(UI_TEXT)
                    .when(self.console.is_empty(), |d| d.child(placeholder("Queries sent to the server are logged here.", cx)))
                    .children(self.console.iter().map(|(at, sql)| {
                        h_flex().gap(px(8.)).items_start().child(div().text_color(p.secondary_text).child(at.clone())).child(div().flex_1().child(sql.clone()))
                    })),
            )
            .child(
                h_flex().h(px(32.)).px(px(8.)).border_t_1().border_color(p.border).child(
                    div()
                        .id("clear-console")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .hover(|s| s.bg(p.hover))
                        .child(icon(IconName::Trash, 14., p.icon))
                        .on_click(cx.listener(|w, _, _, cx| {
                            w.console.clear();
                            cx.notify();
                        })),
                ),
            )
    }
}

fn time_of_day() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let s = secs % 86400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// What to do in a workspace with no tab open, with the current keys.
fn empty_hint(kind: quarry_core::DriverKind, cx: &App) -> String {
    let (item, editor) = match kind {
        quarry_core::DriverKind::Redis => ("key", "a command editor"),
        quarry_core::DriverKind::MongoDb => ("collection", "a query editor"),
        _ => ("table", "a SQL editor"),
    };
    let press = |id: &str, what: &str| match label(id, cx) {
        l if l.is_empty() => String::new(),
        l => format!(", press {l} {what}"),
    };
    format!(
        "No item\n\nSelect a {item} in the left sidebar{}{}. Press {} for all keyboard shortcuts.",
        press("open_anything", "to open anything"),
        press("new_query", &format!("for {editor}")),
        match label("show_shortcuts", cx) {
            l if l.is_empty() => "the menu's Keyboard shortcuts".to_string(),
            l => l,
        }
    )
}

impl Render for ConnWorkspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let content: AnyElement = match self.active_tab.and_then(|i| self.tabs.get(i)).map(|t| &t.content) {
            Some(TabContent::Data(d)) => d.clone().into_any_element(),
            Some(TabContent::Query(q)) => q.clone().into_any_element(),
            Some(TabContent::Documents(v)) => v.clone().into_any_element(),
            Some(TabContent::Later(_)) | None => placeholder(
                if self.tabs.is_empty() {
                    empty_hint(self.session.kind(), cx)
                } else {
                    "No item".to_string()
                },
                cx,
            )
            .text_size(px(16.))
            .into_any_element(),
        };
        let center = v_flex()
            .flex_1()
            .min_w(px(0.))
            .size_full()
            .bg(p.window)
            .surface(&p)
            .child(self.render_tab_bar(cx))
            .children(self.render_transaction(cx))
            .child(div().flex_1().overflow_hidden().child(content))
            .when(self.show_console, |d| d.child(self.render_console(cx)));
        // The row detail pane can be dragged wider for long values.
        // Documents carry their own fields; the row detail has nothing to show.
        let main = if self.show_detail && self.active_documents().is_none() {
            h_resizable("detail-split")
                .child(resizable_panel().child(center))
                .child(resizable_panel().size(px(300.)).size_range(px(220.)..px(720.)).child(self.row_detail.clone()))
                .into_any_element()
        } else {
            center.into_any_element()
        };
        h_flex()
            .key_context("Workspace")
            .on_drop(cx.listener(|w, paths: &ExternalPaths, window, cx| w.dropped(paths.paths().to_vec(), window, cx)))
            .on_drag_move(cx.listener(|w, ev: &DragMoveEvent<ExternalPaths>, _, cx| w.dragged = Some(ev.drag(cx).paths().to_vec())))
            .capture_any_mouse_down(cx.listener(|w, _, _, _| w.dragged = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|w, ev, window, cx| w.dropped_outside(ev, window, cx)))
            .track_focus(&self.focus_handle)
            .size_full()
            .on_action(cx.listener(|w, _: &FindValue, window, cx| w.find_value(window, cx)))
            .on_action(cx.listener(|w, _: &OpenAnything, window, cx| w.open_anything(window, cx)))
            .on_action(cx.listener(|w, _: &NewQueryTab, window, cx| w.new_query(window, cx)))
            .on_action(cx.listener(|w, _: &InsertRow, window, cx| {
                if let Some(d) = w.active_data() {
                    d.update(cx, |d, cx| d.add_row(window, cx));
                }
                if let Some(v) = w.active_documents() {
                    v.update(cx, |v, cx| v.add_document(window, cx));
                }
            }))
            .on_action(cx.listener(|w, _: &DuplicateRow, window, cx| {
                if let Some(d) = w.active_data() {
                    d.update(cx, |d, cx| d.duplicate_selected(window, cx));
                }
            }))
            .on_action(cx.listener(|w, _: &DeleteRows, window, cx| {
                if let Some(d) = w.active_data() {
                    d.update(cx, |d, cx| d.delete_selected(window, cx));
                }
            }))
            .on_action(cx.listener(|w, _: &ShowFilter, window, cx| {
                if let Some(d) = w.active_data() {
                    d.update(cx, |d, cx| d.toggle_filters(window, cx));
                } else if let Some(q) = w.active_query() {
                    q.update(cx, |q, cx| q.show_find(window, cx));
                }
            }))
            .on_action(cx.listener(|w, _: &Commit, window, cx| {
                // Changed rows of a result come before the text of the query.
                if let Some(q) = w.active_query().filter(|q| !q.read(cx).has_changes(cx)) {
                    q.update(cx, |q, cx| q.save_query(window, cx));
                } else {
                    w.commit(window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &Reload, window, cx| w.reload(window, cx)))
            .on_action(cx.listener(|w, _: &Stop, window, cx| w.stop(window, cx)))
            .on_action(cx.listener(|w, _: &OpenProcessList, window, cx| crate::processes::open(w.session.clone(), window, cx)))
            .on_action(cx.listener(|w, _: &SavedChanges, window, cx| w.saved_changes(window, cx)))
            .on_action(cx.listener(|w, _: &OpenFile, window, cx| w.open_file(window, cx)))
            .on_action(cx.listener(|w, _: &Reconnect, window, cx| w.reconnect(window, cx)))
            .on_action(cx.listener(|w, _: &DatabaseList, window, cx| w.database_list(window, cx)))
            .on_action(cx.listener(|w, _: &PreviewChanges, window, cx| w.preview(window, cx)))
            .on_action(cx.listener(|w, _: &DiscardChanges, window, cx| w.discard(window, cx)))
            .on_action(cx.listener(|w, _: &ToggleDetail, _, cx| w.toggle_detail(cx)))
            .on_action(cx.listener(|w, _: &ToggleConsole, _, cx| w.toggle_console(cx)))
            .on_action(cx.listener(|w, _: &ToggleAssistant, window, cx| w.toggle_assistant(window, cx)))
            .on_action(cx.listener(|w, _: &ToggleSidebar, _, cx| w.toggle_sidebar(cx)))
            .on_action(cx.listener(|_, _: &LargerText, _, cx| cx.defer(|cx| crate::theme::step_text(true, cx))))
            .on_action(cx.listener(|_, _: &SmallerText, _, cx| cx.defer(|cx| crate::theme::step_text(false, cx))))
            .on_action(cx.listener(|w, _: &Disconnect, window, cx| w.disconnect(window, cx)))
            .on_action(cx.listener(|w, _: &CloseTab, window, cx| {
                if let Some(i) = w.active_tab {
                    w.close_tab(i, window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &ReopenTab, window, cx| w.reopen_tab(window, cx)))
            .on_action(cx.listener(|w, _: &NextTab, window, cx| {
                if let Some(i) = w.active_tab {
                    let n = (i + 1) % w.tabs.len().max(1);
                    w.activate(n, window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &PrevTab, window, cx| {
                if let Some(i) = w.active_tab {
                    let n = (i + w.tabs.len() - 1) % w.tabs.len().max(1);
                    w.activate(n, window, cx);
                }
            }))
            .when(self.show_sidebar, |d| {
                d.child(div().w(px(230.)).h_full().flex_shrink_0().child(self.sidebar.clone())).child(crate::widgets::vline(cx))
            })
            .child(div().flex_1().min_w(px(0.)).h_full().child(match self.assistant.clone().filter(|_| self.show_assistant) {
                // Resizable: replies hold wide tables and long SQL.
                Some(panel) => h_resizable("ai-split")
                    .child(resizable_panel().child(main))
                    .child(resizable_panel().size(px(440.)).size_range(px(320.)..px(1000.)).child(panel))
                    .into_any_element(),
                None => main.into_any_element(),
            }))
    }
}

impl Focusable for ConnWorkspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Whether a place is beyond the right or bottom edge of a window of this size.
fn outside(at: Point<Pixels>, window: Size<Pixels>) -> bool {
    at.x >= window.width || at.y >= window.height
}

#[allow(dead_code)]
fn _kind(_: ItemKind) {}

#[cfg(all(test, feature = "ui-tests"))]
mod editing_tests;

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px, size};

    use super::outside;

    #[test]
    fn a_drop_past_the_edge_is_told_from_one_inside() {
        let window = size(px(1000.), px(600.));
        // As X11 gives it with 2x scaling: 700 and 400 of the window's own.
        assert!(outside(point(px(1400.), px(800.)), window));
        assert!(outside(point(px(200.), px(800.)), window) && outside(point(px(1400.), px(100.)), window));
        assert!(!outside(point(px(999.), px(599.)), window));
    }
}
