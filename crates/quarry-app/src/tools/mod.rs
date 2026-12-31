//! The Tools window: jobs on whole databases and on the connection list,
//! each on its own page.

use gpui_kit::assets::IconName;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::widgets::icon;

pub mod backups;
mod compare;
mod connections;
mod copy;
mod diagram;
mod doctor;
mod endpoint;
mod testcopy;
mod users;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Diagram,
    Compare,
    CopyTables,
    MoveDatabase,
    TestCopy,
    Doctor,
    Users,
    Backups,
    Connections,
}

impl Page {
    pub const ALL: [Page; 9] = [Page::Diagram, Page::Compare, Page::CopyTables, Page::MoveDatabase, Page::TestCopy, Page::Doctor, Page::Users, Page::Backups, Page::Connections];

    pub fn label(self) -> &'static str {
        match self {
            Page::Diagram => "Diagram",
            Page::Compare => "Compare databases",
            Page::CopyTables => "Copy tables",
            Page::MoveDatabase => "Move a database",
            Page::TestCopy => "Safe test copy",
            Page::Doctor => "Database doctor",
            Page::Users => "Users and permissions",
            Page::Backups => "Automatic backups",
            Page::Connections => "Move connections",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Page::Diagram => IconName::Workflow,
            Page::Compare => IconName::GitCompareArrows,
            Page::CopyTables => IconName::CopyPlus,
            Page::MoveDatabase => IconName::Truck,
            Page::TestCopy => IconName::VenetianMask,
            Page::Doctor => IconName::Stethoscope,
            Page::Users => IconName::Users,
            Page::Backups => IconName::CalendarClock,
            Page::Connections => IconName::FileLock,
        }
    }

    fn about(self) -> &'static str {
        match self {
            Page::Diagram => "See a database's tables, and which refers to which.",
            Page::Compare => "Find what differs between two databases, and get the SQL that brings the second in line.",
            Page::CopyTables => "Copy tables from one database to another, also between engines, such as MySQL to PostgreSQL.",
            Page::MoveDatabase => "Copy a whole database to another place, then compare every row with the original. The original stays as it is.",
            Page::TestCopy => "A small copy of a real database to test with, with made-up names, emails and phone numbers.",
            Page::Doctor => "Find what makes a database slow or can break it, and which queries take the most time.",
            Page::Users => "See who can sign in to a server and what they may do in a database. Add people, change it, or take it away.",
            Page::Backups => "Back up connections by themselves, every few hours, days or weeks.",
            Page::Connections => "Take your connections to another computer in one locked file.",
        }
    }

    fn build(self, window: &mut Window, cx: &mut App) -> AnyView {
        match self {
            Page::Diagram => cx.new(|cx| diagram::Diagram::new(window, cx)).into(),
            Page::Compare => cx.new(|cx| compare::Compare::new(window, cx)).into(),
            Page::CopyTables => cx.new(|cx| copy::Copy::new(copy::Mode::Tables, window, cx)).into(),
            Page::MoveDatabase => cx.new(|cx| copy::Copy::new(copy::Mode::Database, window, cx)).into(),
            Page::TestCopy => cx.new(|cx| testcopy::TestCopy::new(window, cx)).into(),
            Page::Doctor => cx.new(|cx| doctor::Doctor::new(window, cx)).into(),
            Page::Users => cx.new(|cx| users::Users::new(window, cx)).into(),
            Page::Backups => cx.new(|cx| backups::Backups::new(window, cx)).into(),
            Page::Connections => cx.new(|cx| connections::MoveConnections::new(window, cx)).into(),
        }
    }
}

#[derive(Clone, Default)]
struct ToolsHandle(Option<(AnyWindowHandle, WeakEntity<ToolsWindow>)>);
impl Global for ToolsHandle {}

struct ToolsWindow {
    /// So that shortcuts reach this window before anything in it is clicked.
    focus: FocusHandle,
    page: Page,
    /// Built when first shown, and kept: a page may be in the middle of a job.
    views: Vec<(Page, AnyView)>,
}

/// Opens the Tools window where it was, or at its first page.
pub fn open_last(cx: &mut App) {
    let page = cx.try_global::<ToolsHandle>().and_then(|h| h.0.as_ref()).and_then(|(_, v)| v.upgrade()).map(|v| v.read(cx).page);
    open(page.unwrap_or(Page::ALL[0]), cx);
}

/// Opens the Tools window at `page`, or brings it forward.
pub fn open(page: Page, cx: &mut App) {
    if let Some((handle, view)) = cx.try_global::<ToolsHandle>().cloned().unwrap_or_default().0 {
        let shown = handle.update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |w, cx| w.show(page, window, cx)).is_ok()
        });
        if shown.unwrap_or(false) {
            return;
        }
    }
    let size = size(px(980.), px(720.));
    let options = crate::widgets::window_options("Quarry Tools", size, gpui_kit::size(px(820.), px(560.)), cx);
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut w = ToolsWindow { focus, page, views: vec![] };
            w.show(page, window, cx);
            w
        })
    });
    if let Ok((any, view)) = opened {
        cx.set_global(ToolsHandle(Some((any, view.downgrade()))));
    }
}

impl ToolsWindow {
    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if !self.views.iter().any(|(p, _)| *p == page) {
            let view = page.build(window, cx);
            self.views.push((page, view));
        }
        cx.notify();
    }
}

impl Render for ToolsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let view = self.views.iter().find(|(p, _)| *p == self.page).map(|(_, v)| v.clone());
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .bg(p.window)
            .surface(&p)
            .text_color(p.text)
            .child(TitleBar::new().bg(p.window).border_color(p.separator).child(div().text_size(UI_TEXT).child("Tools")))
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .items_start()
                    .child(
                        v_flex()
                            .w(px(200.))
                            .h_full()
                            .flex_shrink_0()
                            .p(px(8.))
                            .gap(px(2.))
                            .bg(p.sidebar)
                            .surface(&p)
                            .border_r_1()
                            .border_color(p.separator)
                            .children(Page::ALL.into_iter().map(|page| {
                                let selected = page == self.page;
                                let fg = if selected { p.selection_text } else { p.text };
                                h_flex()
                                    .id(page.label())
                                    .h(px(30.))
                                    .px(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(5.))
                                    .text_size(UI_TEXT)
                                    .text_color(fg)
                                    .when(selected, |d| d.bg(p.selection).tinted(&p))
                                    .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                                    .child(icon(page.icon(), 14., if selected { fg } else { p.accent }))
                                    .child(page.label())
                                    .on_click(cx.listener(move |w, _, window, cx| w.show(page, window, cx)))
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .child(
                                v_flex()
                                    .flex_shrink_0()
                                    .px(px(20.))
                                    .pt(px(16.))
                                    .pb(px(10.))
                                    .gap(px(4.))
                                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(self.page.label()))
                                    .child(div().text_size(UI_TEXT).text_color(p.secondary_text).child(self.page.about())),
                            )
                            .when_some(view, |d, v| d.child(div().flex_1().min_h(px(0.)).child(v))),
                    ),
            )
    }
}

/// Gray explanatory text under a control.
pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div().w_full().min_w(px(0.)).text_size(px(11.)).text_color(cx.palette().secondary_text).child(text.into())
}

/// A page's section title.
pub fn section(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(cx.palette().secondary_text).child(text.into())
}

/// The outcome line of a job: green when it worked, red when it did not.
pub fn outcome(r: &Result<String, String>, cx: &App) -> Div {
    let p = cx.palette();
    let (text, color) = match r {
        Ok(t) => (t.clone(), p.success),
        Err(e) => (e.clone(), p.danger),
    };
    div().w_full().text_size(UI_TEXT).text_color(color).child(text)
}

