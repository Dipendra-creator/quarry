//! What the values of a column are, in a dialog: how many, how many different
//! ones, and the ones that come up most.

use std::future::Future;

use anyhow::Result;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::Value;
use quarry_core::chart::{count, full};
use quarry_core::profile::Summary;

use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};

struct View {
    about: &'static str,
    summary: Option<Result<Summary, String>>,
}

pub fn open(name: &str, about: &'static str, summary: Summary, window: &mut Window, cx: &mut App) {
    show(name, View { about, summary: Some(Ok(summary)) }, window, cx);
}

/// Opens the dialog at once and fills it when the server has answered.
pub fn load(name: &str, about: &'static str, ask: impl Future<Output = Result<Summary>> + Send + 'static, window: &mut Window, cx: &mut App) {
    let view = show(name, View { about, summary: None }, window, cx).downgrade();
    cx.spawn(async move |cx| {
        let r = db(ask).await.map_err(|e| format!("{e:#}"));
        let _ = view.update(cx, |v, cx| {
            v.summary = Some(r);
            cx.notify();
        });
    })
    .detach();
}

fn show(name: &str, view: View, window: &mut Window, cx: &mut App) -> Entity<View> {
    let view = cx.new(|_| view);
    let (title, inside) = (SharedString::from(name.to_string()), view.clone());
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(520.)).child(inside.clone()));
    view
}

fn share(part: u64, of: u64) -> String {
    match part as f64 / of.max(1) as f64 * 100. {
        p if part > 0 && p < 1. => "under 1%".into(),
        p if part < of && p > 99. => "over 99%".into(),
        p => format!("{p:.0}%"),
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let s = match &self.summary {
            None => return h_flex().h(px(80.)).gap(px(8.)).justify_center().text_size(UI_TEXT).text_color(p.secondary_text).child(Spinner::new().small()).child("Reading the column..."),
            Some(Err(e)) => return div().text_size(UI_TEXT).text_color(p.danger).child(e.clone()),
            Some(Ok(s)) => s,
        };
        let line = |label: &'static str, value: String| {
            h_flex()
                .items_start()
                .gap(px(10.))
                .child(div().w(px(110.)).flex_shrink_0().text_color(p.secondary_text).child(label))
                .child(div().flex_1().min_w(px(0.)).truncate().child(value))
        };
        let text = |v: &Value| crate::grid::cell_text(v).to_string();
        let distinct = if s.unique() { format!("{}, each one once", full(s.distinct as f64)) } else { full(s.distinct as f64) };
        let most = s.top.iter().map(|t| t.1).max().unwrap_or(1);
        let listed: u64 = s.top.iter().map(|t| t.1).sum();
        let others = (s.rows - s.nulls).saturating_sub(listed);
        v_flex()
            .gap(px(12.))
            .text_size(UI_TEXT)
            .text_color(p.text)
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(line("Rows", format!("{} {}", full(s.rows as f64), self.about)))
                    .child(line("NULL", if s.nulls == 0 { "none".into() } else { format!("{} ({})", full(s.nulls as f64), share(s.nulls, s.rows)) }))
                    .when(s.empty > 0, |d| d.child(line("Empty text", format!("{} ({})", full(s.empty as f64), share(s.empty, s.rows)))))
                    .child(line("Different values", distinct))
                    .when_some(s.least.as_ref(), |d, v| d.child(line("Least", text(v))))
                    .when_some(s.greatest.as_ref(), |d, v| d.child(line("Greatest", text(v))))
                    .when_some(s.average, |d, a| d.child(line("Average", quarry_core::chart::full(a)))),
            )
            .when(!s.top.is_empty() && !s.unique(), |d| {
                d.child(crate::widgets::hline(cx)).child(
                    v_flex().gap(px(4.)).child(div().text_color(p.secondary_text).child("Most common")).children(s.top.iter().map(|(v, n)| {
                        h_flex()
                            .gap(px(10.))
                            .child(
                                div()
                                    .w(px(190.))
                                    .flex_shrink_0()
                                    .truncate()
                                    .when(matches!(v, Value::Text(t) if t.is_empty()), |d| d.italic().text_color(p.null_value).child("empty"))
                                    .child(text(v)),
                            )
                            .child(div().flex_1().h(px(10.)).child(div().h_full().rounded(px(2.)).bg(p.chart[0]).w(relative((*n as f32 / most as f32).max(0.004)))))
                            .child(div().w(px(120.)).flex_shrink_0().text_right().child(format!("{}  {}", full(*n as f64), share(*n, s.rows))))
                    })),
                )
                .when(others > 0, |d| {
                    let different = s.distinct.saturating_sub(s.top.len() as u64);
                    d.child(div().text_color(p.secondary_text).child(format!("and {} with {}", count(others, "row"), count(different, "other value"))))
                })
            })
    }
}
