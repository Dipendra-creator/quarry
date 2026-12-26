//! Shows how the server runs a query: a line for each step, with its part of
//! the work, and what stands out.

use std::collections::HashSet;

use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use quarry_core::plan::{Plan, number};

use crate::theme::{PaletteExt as _, MONO, UI_TEXT};

const SMALL: Pixels = px(11.);

/// `open`: the steps that show their details, by their place in the list.
pub fn view(plan: &Plan, open: &HashSet<usize>, cx: &App, toggle: impl Fn(usize, &mut Window, &mut App) + 'static) -> AnyElement {
    let p = cx.palette().clone();
    let toggle = std::rc::Rc::new(toggle);
    let has_ms = plan.list().iter().any(|(_, s)| s.ms.is_some());
    let has_rows = plan.list().iter().any(|(_, s)| s.rows.or(s.rows_expected).is_some());
    let has_share = plan.list().iter().any(|(_, s)| s.share.is_some());
    let cell = |w: f32| div().w(px(w)).flex_shrink_0().text_right().text_size(UI_TEXT);
    let head = h_flex()
        .h(px(26.))
        .px(px(10.))
        .gap(px(10.))
        .flex_shrink_0()
        .border_b_1()
        .border_color(p.separator)
        .text_color(p.secondary_text)
        .child(div().flex_1().text_size(UI_TEXT).child("Step, from the last to the first"))
        .when(has_share, |d| d.child(div().w(px(130.)).flex_shrink_0().text_size(UI_TEXT).child(if has_ms { "Part of the time" } else { "Part of the work" })))
        .when(has_rows, |d| d.child(cell(90.).child("Rows")))
        .when(has_ms, |d| d.child(cell(80.).child("Time")));
    let most = plan.list().iter().filter_map(|(_, s)| s.share).fold(0., f64::max);
    let steps = plan.list().into_iter().enumerate().map(|(i, (depth, s))| {
        let shown = open.contains(&i);
        let mut facts = s.facts.clone();
        if let (Some(expected), true) = (s.rows_expected, s.rows.is_some()) {
            facts.push(("Expected rows".into(), number(expected)));
        }
        if let Some(turns) = s.turns.filter(|t| *t != 1.) {
            facts.push(("Times run".into(), number(turns)));
        }
        let toggle = toggle.clone();
        // The step that takes the most is the one to look at.
        let heavy = s.share.is_some_and(|v| v >= 0.3 && v == most);
        let share = s.share.unwrap_or(0.).clamp(0., 1.) as f32;
        v_flex()
            .id(("step", i))
            .px(px(10.))
            .py(px(6.))
            .gap(px(4.))
            .border_b_1()
            .border_color(p.grid_header_border)
            .when(!facts.is_empty(), |d| d.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(move |_, window, cx| toggle(i, window, cx)))
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_start()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(6.))
                            .items_start()
                            .pl(px(18. * depth as f32))
                            .child(
                                div().w(px(12.)).pt(px(2.)).flex_shrink_0().when(!facts.is_empty(), |d| {
                                    d.child(Icon::new(if shown { IconName::ChevronDown } else { IconName::ChevronRight }).with_size(px(12.)).text_color(p.icon))
                                }),
                            )
                            .child(
                                v_flex()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .text_size(UI_TEXT)
                                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(s.name.clone()))
                                            .child(div().truncate().text_color(p.text).child(s.on.clone())),
                                    )
                                    .when(!s.says.is_empty(), |d| d.child(div().text_size(SMALL).text_color(p.secondary_text).child(s.says.clone()))),
                            ),
                    )
                    .when(has_share, |d| {
                        d.child(
                            h_flex()
                                .w(px(130.))
                                .h(px(18.))
                                .flex_shrink_0()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(8.))
                                        .rounded(px(4.))
                                        .bg(p.segment_selected)
                                        .child(div().h_full().rounded(px(4.)).w(relative(share)).bg(if heavy { p.warning } else { p.accent })),
                                )
                                .child(cell(34.).text_color(p.text).child(format!("{:.0}%", share * 100.))),
                        )
                    })
                    .when(has_rows, |d| {
                        d.child(cell(90.).text_color(if s.rows.is_some() { p.text } else { p.secondary_text }).child(match (s.rows, s.rows_expected) {
                            (Some(r), _) => number(r),
                            (None, Some(r)) => format!("~{}", number(r)),
                            _ => String::new(),
                        }))
                    })
                    .when(has_ms, |d| d.child(cell(80.).text_color(p.text).child(s.ms.map(time).unwrap_or_default()))),
            )
            .children(s.hint.as_ref().map(|h| {
                h_flex()
                    .ml(px(18. * depth as f32 + 18.))
                    .gap(px(6.))
                    .items_start()
                    .text_size(UI_TEXT)
                    .text_color(p.text)
                    .child(div().pt(px(2.)).flex_shrink_0().child(Icon::new(IconName::TriangleAlert).with_size(px(12.)).text_color(p.warning)))
                    .child(div().min_w(px(0.)).child(h.clone()))
            }))
            .when(shown, |d| {
                d.child(v_flex().ml(px(18. * depth as f32 + 18.)).gap(px(2.)).children(facts.into_iter().map(|(k, v)| {
                    h_flex()
                        .gap(px(8.))
                        .items_start()
                        .text_size(SMALL)
                        .child(div().w(px(110.)).flex_shrink_0().text_color(p.secondary_text).child(k))
                        .child(div().min_w(px(0.)).font_family(MONO).text_color(p.text).child(v))
                })))
            })
    });
    v_flex().size_full().child(head).child(div().id("plan-steps").flex_1().min_h(px(0.)).overflow_y_scroll().children(steps)).into_any_element()
}

/// "0.42 ms", "1.3 s".
pub fn time(ms: f64) -> String {
    if ms >= 1000. { format!("{:.1} s", ms / 1000.) } else if ms >= 100. { format!("{ms:.0} ms") } else { format!("{ms:.2} ms") }
}
