//! The Tools window: jobs on whole databases and on the connection list,
//! each on its own page.

use gpui_kit::assets::IconName;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::widgets::icon;

mod connections;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Connections,
}

impl Page {
    pub const ALL: [Page; 1] = [Page::Connections];

    pub fn label(self) -> &'static str {
        match self {
            Page::Connections => "Move connections",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Page::Connections => IconName::FileLock,
        }
    }

    fn about(self) -> &'static str {
        match self {
            Page::Connections => "Take your connections to another computer in one locked file.",
        }
    }

    fn build(self, window: &mut Window, cx: &mut App) -> AnyView {
        match self {
            Page::Connections => cx.new(|cx| connections::MoveConnections::new(window, cx)).into(),
        }
    }
}

struct ToolsHandle(Option<WindowHandle<ToolsWindow>>);
impl Global for ToolsHandle {}

struct ToolsWindow {
    page: Page,
    /// Built when first shown, and kept: a page may be in the middle of a job.
    views: Vec<(Page, AnyView)>,
}

/// Opens the Tools window where it was, or at its first page.
pub fn open_last(cx: &mut App) {
    let page = cx.try_global::<ToolsHandle>().and_then(|h| h.0).and_then(|h| h.read(cx).ok().map(|w| w.page));
    open(page.unwrap_or(Page::ALL[0]), cx);
}

/// Opens the Tools window at `page`, or brings it forward.
pub fn open(page: Page, cx: &mut App) {
    if let Some(handle) = cx.try_global::<ToolsHandle>().and_then(|h| h.0) {
        let shown = handle.update(cx, |w, window, cx| {
            w.show(page, window, cx);
            window.activate_window();
        });
        if shown.is_ok() {
            return;
        }
    }
    let size = size(px(980.), px(720.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(gpui_kit::size(px(820.), px(560.))),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let mut w = ToolsWindow { page, views: vec![] };
            w.show(page, window, cx);
            w
        })
    });
    if let Ok((any, _)) = opened {
        cx.set_global(ToolsHandle(any.downcast::<ToolsWindow>()));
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
            .size_full()
            .bg(p.window)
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
                                    .when(selected, |d| d.bg(p.selection))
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

