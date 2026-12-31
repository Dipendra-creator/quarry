//! Small shared elements: title-bar capsules, segmented controls, footer
//! buttons, pill tabs and driver badges.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::DriverKind;

use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};

/// Double click, judged by the press: Windows reports 1 on the release.
pub fn is_double(ev: &ClickEvent) -> bool {
    match ev {
        ClickEvent::Mouse(m) => m.down.click_count >= 2 || m.up.click_count >= 2,
        other => other.click_count() >= 2,
    }
}

pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

/// Rounded group of title-bar buttons.
pub fn capsule(cx: &App) -> Div {
    let p = cx.palette();
    h_flex()
        // Keep presses from reaching the title bar, which turns them into window drags.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .h(px(38.))
        .p(px(4.))
        .gap(px(4.))
        .ml(px(8.))
        .rounded(px(19.))
        .border_1()
        .border_color(p.button_border)
        .bg(p.title_bar)
        .framed(p, false)
        .flex_shrink_0()
}

pub fn capsule_separator(cx: &App) -> Div {
    div().w(px(1.)).h(px(16.)).mx(px(2.)).bg(cx.palette().button_border)
}

/// 28px round icon button inside a capsule.
pub fn capsule_button(
    id: impl Into<ElementId>,
    icon_name: IconName,
    tooltip: impl Into<SharedString>,
    enabled: bool,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let p = cx.palette();
    let tooltip: SharedString = tooltip.into();
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(14.))
        .child(icon(icon_name, 15., p.icon))
        .when(!enabled, |d| d.opacity(0.35))
        .when(enabled, |d| d.hover(|s| s.bg(p.capsule_hover)).on_click(on_click))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx))
}

/// Same as [`capsule_button`] with text instead of an icon ("SQL").
pub fn capsule_text_button(
    id: impl Into<ElementId>,
    label: &'static str,
    tooltip: impl Into<SharedString>,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let p = cx.palette();
    let tooltip: SharedString = tooltip.into();
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(14.))
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.icon)
        .child(label)
        .hover(|s| s.bg(p.capsule_hover))
        .on_click(on_click)
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx))
}

/// Bordered 24px button used in footers and forms.
pub fn footer_button(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let p = cx.palette();
    h_flex()
        .id(id)
        .h(px(24.))
        .px(px(8.))
        .gap(px(5.))
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(p.button_border)
        .bg(p.button)
        .framed(p, true)
        .text_size(UI_TEXT)
        .text_color(p.text)
        .flex_shrink_0()
        .hover(|s| s.bg(p.button_hover))
        .active(|s| s.opacity(0.85))
}

/// Segmented control: Data | Structure | Index, Data | Message, ….
pub fn segmented(
    id: &'static str,
    labels: &[&str],
    selected: usize,
    width: f32,
    cx: &App,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let p = cx.palette();
    let on_select = std::rc::Rc::new(on_select);
    let n = labels.len();
    let mut row = h_flex()
        .h(px(24.))
        .rounded(px(4.))
        .border_1()
        .border_color(p.button_border)
        .bg(p.button)
        .segment_group(p)
        .flex_shrink_0();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            row = row.child(div().w(px(1.)).h_full().bg(p.button_border));
        }
        let cb = on_select.clone();
        row = row.child(
            div()
                .id((id, i))
                .w(px(width))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(UI_TEXT)
                .text_color(p.text)
                .when(i == selected, |d| d.bg(p.segment_selected).active_tab(p))
                .when(i != selected, |d| d.hover(|s| s.bg(p.button_hover)))
                .when(i == 0, |d| d.rounded_l(px(3.)))
                .when(i + 1 == n, |d| d.rounded_r(px(3.)))
                .child(label.to_string())
                .on_click(move |_, window, cx| cb(i, window, cx)),
        );
    }
    row.framed(p, false)
}

/// "Items | Queries | History" style switch: flat buttons, selected filled.
pub fn flat_switch(
    id: &'static str,
    labels: &[&'static str],
    selected: usize,
    cx: &App,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let p = cx.palette();
    let on_select = std::rc::Rc::new(on_select);
    let selected_bg = p.switch_selected;
    let idle_fg = p.switch_idle_text();
    h_flex().gap(px(8.)).justify_center().children(labels.iter().enumerate().map(|(i, label)| {
        let cb = on_select.clone();
        div()
            .id((id, i))
            .w(px(65.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_size(UI_TEXT)
            .text_color(if i == selected { p.text } else { idle_fg })
            .when(i == selected, |d| d.bg(selected_bg).active_tab(p))
            .hover(|s| s.bg(selected_bg).text_color(p.text))
            .child(*label)
            .on_click(move |_, window, cx| cb(i, window, cx))
    }))
}

/// The title bar's Read only | Full access switch. `on_select(true)` asks
/// for read-only mode, `on_select(false)` for full access.
/// `labels` can be left out where there is no room for them.
pub fn access_toggle(read_only: bool, labels: bool, cx: &App, on_select: impl Fn(bool, &mut Window, &mut App) + 'static) -> Div {
    let p = cx.palette();
    let on_select = std::rc::Rc::new(on_select);
    // Full access is drawn in a warning color: changes reach the database.
    let full_access_bg = p.warning;
    let segment = |id: &'static str, icon_name: IconName, label: &'static str, tip: &'static str, selected: bool, bg: Hsla, value: bool| {
        let cb = on_select.clone();
        let fg = if selected { p.selection_text } else { p.secondary_text };
        h_flex()
            .id(id)
            .h(px(26.))
            .px(px(10.))
            .gap(px(5.))
            .rounded(px(13.))
            .text_size(UI_TEXT)
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .when(selected, |d| d.bg(bg).tinted(p))
            .when(!selected, |d| d.hover(|s| s.bg(p.capsule_hover)).on_click(move |_, window, cx| cb(value, window, cx)))
            .child(icon(icon_name, 13., fg))
            .when(labels, |d| d.child(label))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx))
    };
    h_flex()
        // Keep presses from reaching the title bar, which turns them into window drags.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .h(px(34.))
        .p(px(3.))
        .gap(px(2.))
        .flex_shrink_0()
        .rounded(px(17.))
        .border_1()
        .border_color(p.button_border)
        .bg(p.title_bar)
        .framed(p, false)
        .child(segment(
            "access-read-only",
            IconName::Eye,
            "Read only",
            "Read only: data and structure can be viewed but not changed",
            read_only,
            p.accent,
            true,
        ))
        .child(segment(
            "access-full",
            IconName::PencilLine,
            "Full access",
            "Full access: data and structure can be changed",
            !read_only,
            full_access_bg,
            false,
        ))
}

/// Rounded square standing in for a vendor logo.
pub fn driver_badge(driver: DriverKind, size: f32, cx: &App) -> Div {
    badge(driver.badge(), cx.palette().driver(driver), size, cx)
}

/// Rounded square with two letters, standing in for a vendor logo.
pub fn badge(text: &'static str, color: Hsla, size: f32, cx: &App) -> Div {
    div()
        .size(px(size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size * 0.22))
        .bg(color)
        .tinted(cx.palette())
        .framed(cx.palette(), false)
        .text_color(white())
        .font_weight(FontWeight::BOLD)
        .text_size(px(size * 0.38))
        .child(text)
}

/// Search box chrome around an input (magnifier on the left).
pub fn search_icon(cx: &App) -> Icon {
    icon(IconName::Search, 12., cx.palette().secondary_text)
}

/// A name for a menu, cut when it is long.
pub fn short_name(name: &str) -> String {
    if name.chars().count() > 30 { format!("{}...", name.chars().take(28).collect::<String>()) } else { name.to_string() }
}

/// Thin separator line.
pub fn hline(cx: &App) -> Div {
    cx.palette().separator_line()
}

pub fn vline(cx: &App) -> Div {
    div().w(px(1.)).h_full().bg(cx.palette().separator).flex_shrink_0()
}

/// Centered gray hint text ("No item", "No row selected").
pub fn placeholder(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.))
        .text_center()
        .text_size(UI_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.palette().secondary_text)
        // Bounded, so long hints wrap in narrow panes.
        .child(div().max_w_full().child(text.into()))
}

/// Options of a window with Quarry's own title bar. `title` is what the system shows.
pub fn window_options(title: impl Into<SharedString>, size: Size<Pixels>, min: Size<Pixels>, cx: &App) -> WindowOptions {
    use gpui_kit::component::TitleBar;
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(min),
        titlebar: Some(TitlebarOptions { title: Some(title.into()), ..TitleBar::title_bar_options() }),
        ..TitleBar::window_options()
    }
}

/// Draws the view again every tenth of a second for as long as it is `busy`.
pub fn tick<T: 'static>(cx: &mut Context<T>, busy: impl Fn(&T) -> bool + 'static) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            let more = this.update(cx, |this, cx| {
                cx.notify();
                busy(this)
            });
            if !more.unwrap_or(false) {
                return;
            }
        }
    })
    .detach();
}

/// "3.2 s", "2:05".
pub fn elapsed(since: std::time::Instant) -> String {
    match since.elapsed().as_secs_f32() {
        s if s < 60. => format!("{s:.1} s"),
        s => format!("{}:{:02}", s as u32 / 60, s as u32 % 60),
    }
}
