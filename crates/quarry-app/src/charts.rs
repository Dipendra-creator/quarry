//! Draws a query result as a chart, and the row of menus that sets one up.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::chart::PieChart;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::{self, ChartData, ChartKind, ChartSpec, Combine, compact, full};
use quarry_core::query::QueryResult;

use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::widgets::placeholder;

const SMALL: Pixels = px(11.);
/// Rough width of a character at `SMALL`, for how many labels fit.
const CHAR: f32 = 6.6;

pub struct ChartView {
    spec: ChartSpec,
    data: Result<Rc<ChartData>, String>,
    /// The label under the pointer.
    hover: Option<usize>,
    /// The plot's place on screen, known once it was drawn.
    plot: Rc<Cell<Bounds<Pixels>>>,
}

impl ChartView {
    /// `limit`: the most rows the query could return. A chart of a cut result
    /// says so, because its sums are of a part.
    pub fn new(result: &QueryResult, spec: &ChartSpec, limit: Option<u32>) -> Self {
        let data = chart::build(result, spec).map(|mut d| {
            if let Some(n) = limit.filter(|n| result.rows.len() >= *n as usize) {
                d.notes.insert(0, format!("Only the first {n} rows were read, so this may be a part."));
            }
            Rc::new(d)
        });
        Self { spec: spec.clone(), data: data.map_err(|e| format!("{e:#}")), hover: None, plot: Rc::default() }
    }

    pub fn failed(message: String) -> Self {
        Self { spec: ChartSpec::default(), data: Err(message), hover: None, plot: Rc::default() }
    }

    /// Lines, areas and columns: values up, labels across.
    fn render_plot(&self, data: &Rc<ChartData>, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let n = data.labels.len().max(1);
        let all = || data.series.iter().flat_map(|s| s.values.iter().flatten().copied());
        let ticks = chart::ticks(all().fold(0., f64::min), all().fold(0., f64::max));
        let (lo, hi) = (ticks[0], *ticks.last().unwrap());
        let up = move |v: f64| ((v - lo) / (hi - lo)) as f32;
        let tick_text: Vec<String> = ticks.iter().map(|t| compact(*t)).collect();
        let gutter = tick_text.iter().map(|t| t.chars().count()).max().unwrap_or(1) as f32 * CHAR + 10.;

        let columns = self.spec.kind == ChartKind::Column;
        // Bars sit in the middle of their band; a line runs from edge to edge.
        let across = move |i: usize| if columns || n == 1 { (i as f32 + 0.5) / n as f32 } else { i as f32 / (n - 1) as f32 };
        let width = f32::from(self.plot.get().size.width).max(200.);
        let longest = data.labels.iter().map(|l| l.chars().count()).max().unwrap_or(1).min(20);
        // The first label of a line starts at its point, half a label to the right.
        let share = if columns { 1. } else { 1.5 };
        let room = ((width / (longest as f32 * CHAR + 14.) / share).floor() as usize).max(1);
        let every = n.div_ceil(room);

        let marks = {
            let (data, kind, plot, hover) = (data.clone(), self.spec.kind, self.plot.clone(), self.hover);
            let id = cx.entity_id();
            canvas(
                move |bounds, window, _| {
                    if (plot.get().size.width - bounds.size.width).abs() > px(1.) {
                        window.on_next_frame(move |_, cx| cx.notify(id));
                    }
                    plot.set(bounds);
                },
                move |bounds, _, window, cx| paint(&data, kind, bounds, up, across, hover, window, cx),
            )
            .absolute()
            .size_full()
        };
        let tip = self.hover.filter(|i| *i < data.labels.len()).map(|i| {
            let x = across(i);
            let left = x < 0.55;
            v_flex()
                .absolute()
                .top(px(4.))
                .when(left, |d| d.left(relative(x)).ml(px(12.)))
                .when(!left, |d| d.right(relative(1. - x)).mr(px(12.)))
                .p(px(8.))
                .gap(px(3.))
                .max_w(px(260.))
                .rounded(px(6.))
                .border_1()
                .border_color(p.border)
                .bg(p.window)
                .surface(&p)
                .text_size(SMALL)
                .child(div().font_weight(FontWeight::MEDIUM).child(data.labels[i].clone()))
                .children(data.series.iter().enumerate().map(|(s, series)| {
                    h_flex()
                        .gap(px(6.))
                        .child(swatch(p.chart[s % 8]))
                        .child(div().flex_1().min_w(px(0.)).truncate().text_color(p.secondary_text).child(series.name.clone()))
                        .child(series.values[i].map(full).unwrap_or_else(|| "no value".into()))
                }))
        });
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .pt(px(8.))
                    .child(div().relative().h_full().w(px(gutter)).flex_shrink_0().children(ticks.iter().zip(tick_text).map(|(t, text)| {
                        div().absolute().right(px(6.)).bottom(relative(up(*t))).mb(px(-8.)).text_size(SMALL).text_color(p.secondary_text).child(text)
                    })))
                    .child(
                        div()
                            .id("plot")
                            .relative()
                            .h_full()
                            .flex_1()
                            .min_w(px(0.))
                            .children(ticks.iter().map(|t| {
                                let zero = *t == 0.;
                                div().absolute().left_0().right_0().h(px(1.)).bottom(relative(up(*t))).bg(if zero { p.separator } else { p.border })
                            }))
                            .child(marks)
                            .children(tip)
                            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                                let b = v.plot.get();
                                let at = f32::from(e.position.x - b.left()) / f32::from(b.size.width).max(1.);
                                let i = if columns { (at * n as f32).floor() } else { (at * (n - 1) as f32).round() };
                                let hover = Some((i.max(0.) as usize).min(n - 1));
                                if v.hover != hover {
                                    v.hover = hover;
                                    cx.notify();
                                }
                            }))
                            .on_hover(cx.listener(|v, on: &bool, _, cx| {
                                if !*on {
                                    v.hover = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(div().relative().h(px(22.)).ml(px(gutter)).flex_shrink_0().children(data.labels.iter().enumerate().step_by(every).map(|(i, l)| {
                let label = if l.chars().count() > 20 { l.chars().take(19).chain(['…']).collect() } else { l.clone() };
                let w = label.chars().count() as f32 * CHAR + 10.;
                let x = across(i);
                // The outer labels of a line stay inside the plot.
                let shift = if x == 0. && n > 1 { 0. } else if x == 1. { -w } else { -w / 2. };
                div()
                    .absolute()
                    .top(px(5.))
                    .left(relative(x))
                    .ml(px(shift))
                    .w(px(w))
                    .whitespace_nowrap()
                    .when(x > 0. && x < 1. || n == 1, |d| d.text_center())
                    .when(x == 1. && n > 1, |d| d.text_right())
                    .text_size(SMALL)
                    .text_color(p.secondary_text)
                    .child(label)
            })))
            .into_any_element()
    }

    /// Lying bars, one row per label.
    fn render_bars(&self, data: &Rc<ChartData>, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let all = || data.series.iter().flat_map(|s| s.values.iter().flatten().copied());
        let (lo, hi) = (all().fold(0., f64::min), all().fold(0., f64::max));
        let span = if hi > lo { hi - lo } else { 1. };
        let at = move |v: f64| ((v - lo) / span) as f32;
        let longest = data.labels.iter().map(|l| l.chars().count()).max().unwrap_or(1);
        let gutter = (longest as f32 * CHAR + 12.).clamp(40., 200.);
        let thick = if data.series.len() == 1 { 16. } else { 10. };
        v_flex()
            .id("bars")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(if data.series.len() == 1 { 6. } else { 10. }))
            .py(px(8.))
            .children(data.labels.iter().enumerate().map(|(i, label)| {
                h_flex()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(div().w(px(gutter)).flex_shrink_0().text_right().truncate().text_size(SMALL).child(label.clone()))
                    // Room on the right for the number of the longest bar.
                    .child(v_flex().flex_1().min_w(px(0.)).pr(px(64.)).gap(px(2.)).children(data.series.iter().enumerate().map(|(s, series)| {
                        let row = div().relative().w_full().h(px(thick));
                        let Some(v) = series.values[i] else { return row };
                        let (a, b) = (at(v.min(0.)), at(v.max(0.)));
                        row.child(
                            div()
                                .absolute()
                                .top_0()
                                .h_full()
                                .left(relative(a))
                                .w(relative(b - a))
                                .min_w(px(1.))
                                .when(v >= 0., |d| d.rounded_r(px(3.)))
                                .when(v < 0., |d| d.rounded_l(px(3.)))
                                .bg(p.chart[s % 8])
                                .highlighted(&p),
                        )
                        .child(div().absolute().top(px((thick - 16.) / 2.)).left(relative(b)).ml(px(6.)).whitespace_nowrap().text_size(SMALL).child(compact(v)))
                    })))
            }))
            .into_any_element()
    }

    fn render_pie(&self, data: &Rc<ChartData>, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let values = &data.series[0].values;
        let sum: f64 = values.iter().flatten().sum();
        let slices: Vec<(usize, String, f64)> = data.labels.iter().zip(values).enumerate().map(|(i, (l, v))| (i, l.clone(), v.unwrap_or(0.))).collect();
        let colors = p.chart;
        h_flex()
            .flex_1()
            .min_h(px(0.))
            .gap(px(16.))
            .child(
                div().h_full().flex_1().min_w(px(120.)).child(
                    PieChart::new(slices.clone())
                        .id(("pie", cx.entity_id()))
                        .inner_radius(0.)
                        .pad_angle(0.01)
                        .value(|s| s.2 as f32)
                        .color(move |s| colors[s.0 % 8])
                        .tooltip_name(|s| s.1.clone().into())
                        .tooltip_value(|s, _, share| format!("{} ({share:.1}%)", full(s.2)).into())
                        .appear(false),
                ),
            )
            .child(v_flex().id("slices").flex_1().max_h_full().overflow_y_scroll().gap(px(5.)).text_size(UI_TEXT).children(slices.into_iter().map(|(i, name, v)| {
                h_flex()
                    .gap(px(8.))
                    .child(swatch(p.chart[i % 8]))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(name))
                    .child(div().child(compact(v)))
                    .child(div().w(px(48.)).text_right().text_color(p.secondary_text).child(format!("{:.1}%", v / sum * 100.)))
            })))
            .into_any_element()
    }

    fn render_number(&self, data: &Rc<ChartData>, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        h_flex()
            .flex_1()
            .min_h(px(0.))
            .flex_wrap()
            .justify_center()
            .gap(px(36.))
            .children(data.series.iter().map(|s| {
                v_flex()
                    .items_center()
                    .child(div().text_size(px(if data.series.len() == 1 { 44. } else { 32. })).font_weight(FontWeight::SEMIBOLD).child(s.values[0].map(|v| if v.abs() < 1e7 { full(v) } else { compact(v) }).unwrap_or_else(|| "none".into())))
                    .child(div().text_size(UI_TEXT).text_color(p.secondary_text).child(s.name.clone()))
            }))
            .into_any_element()
    }
}

fn swatch(color: Hsla) -> Div {
    div().size(px(9.)).flex_shrink_0().rounded(px(2.)).bg(color)
}

#[allow(clippy::too_many_arguments)]
fn paint(data: &ChartData, kind: ChartKind, b: Bounds<Pixels>, up: impl Fn(f64) -> f32, across: impl Fn(usize) -> f32, hover: Option<usize>, window: &mut Window, cx: &App) {
    let p = cx.palette();
    let y = |v: f64| b.bottom() - b.size.height * up(v);
    let x = |i: usize| b.left() + b.size.width * across(i);
    let base = y(0.);
    let n = data.labels.len().max(1);
    if kind == ChartKind::Column {
        let band = b.size.width / n as f32;
        if let Some(i) = hover {
            window.paint_quad(fill(Bounds::new(point(b.left() + band * i as f32, b.top()), size(band, b.size.height)), p.border.opacity(0.5)));
        }
        let count = data.series.len() as f32;
        let gap = if band * 0.7 / count > px(4.) { px(2.) } else { px(0.) };
        let wide = ((band * 0.7 - gap * (count - 1.)) / count).min(px(if count == 1. { 40. } else { 24. })).max(px(1.));
        for (s, series) in data.series.iter().enumerate() {
            for (i, v) in series.values.iter().enumerate() {
                let Some(v) = *v else { continue };
                let left = x(i) - (wide * count + gap * (count - 1.)) / 2. + (wide + gap) * s as f32;
                let (top, bottom) = (y(v.max(0.)), y(v.min(0.)));
                // A small number is still seen.
                let tall = if v == 0. { px(0.) } else { (bottom - top).max(px(1.)) };
                let top = if v < 0. { base } else { base - tall };
                let r = px(3.).min(wide / 2.).min(tall);
                let corners = if v < 0. { Corners { bottom_left: r, bottom_right: r, ..Default::default() } } else { Corners { top_left: r, top_right: r, ..Default::default() } };
                let bounds = Bounds::new(point(left, top), size(wide, tall));
                window.paint_quad(fill(bounds, p.chart[s % 8]).corner_radii(corners));
                p.paint_bar(bounds, window, cx);
            }
        }
        return;
    }
    if let Some(i) = hover {
        window.paint_quad(fill(Bounds::new(point(x(i), b.top()), size(px(1.), b.size.height)), p.secondary_text.opacity(0.5)));
    }
    for (s, series) in data.series.iter().enumerate() {
        let color = p.chart[s % 8];
        // A missing value breaks the line instead of dropping it to zero.
        let points: Vec<Option<Point<Pixels>>> = series.values.iter().enumerate().map(|(i, v)| v.map(|v| point(x(i), y(v)))).collect();
        for run in points.split(|q| q.is_none()) {
            let run: Vec<Point<Pixels>> = run.iter().flatten().copied().collect();
            match run.as_slice() {
                [] => {}
                [one] => dot(*one, px(3.), color, window),
                [first, .., last] => {
                    if kind == ChartKind::Area {
                        let mut path = PathBuilder::fill();
                        path.move_to(point(first.x, base));
                        run.iter().for_each(|q| path.line_to(*q));
                        path.line_to(point(last.x, base));
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color.opacity(if data.series.len() == 1 { 0.18 } else { 0.1 }));
                        }
                    }
                    let mut path = PathBuilder::stroke(px(2.));
                    path.move_to(*first);
                    run[1..].iter().for_each(|q| path.line_to(*q));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        }
        if let Some(q) = hover.and_then(|i| points.get(i).copied().flatten()) {
            dot(q, px(6.), p.window, window);
            dot(q, px(4.), color, window);
        }
    }
}

fn dot(at: Point<Pixels>, r: Pixels, color: Hsla, window: &mut Window) {
    window.paint_quad(fill(Bounds::new(point(at.x - r, at.y - r), size(r * 2., r * 2.)), color).corner_radii(r));
}

impl Render for ChartView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let data = match &self.data {
            Ok(d) if d.labels.is_empty() => return placeholder("The query returned no rows.", cx).into_any_element(),
            Ok(d) => d.clone(),
            Err(e) => return v_flex().size_full().items_center().justify_center().p(px(12.)).text_size(UI_TEXT).text_color(p.secondary_text).child(e.clone()).into_any_element(),
        };
        let body = match self.spec.kind {
            ChartKind::Column | ChartKind::Line | ChartKind::Area => self.render_plot(&data, cx),
            ChartKind::Bar => self.render_bars(&data, cx),
            ChartKind::Pie => self.render_pie(&data, cx),
            ChartKind::Number => self.render_number(&data, cx),
        };
        let legend = data.series.len() > 1 && !matches!(self.spec.kind, ChartKind::Pie | ChartKind::Number);
        v_flex()
            .size_full()
            .when(legend, |d| {
                d.child(h_flex().flex_wrap().flex_shrink_0().gap(px(12.)).text_size(SMALL).children(
                    data.series.iter().enumerate().map(|(s, series)| h_flex().gap(px(5.)).child(swatch(p.chart[s % 8])).child(series.name.clone())),
                ))
            })
            .child(body)
            .when(!data.notes.is_empty(), |d| d.child(div().flex_shrink_0().pt(px(4.)).text_size(SMALL).text_color(p.secondary_text).child(data.notes.join(" "))))
            .into_any_element()
    }
}

/// The menus that set a chart up. `change` gets the new choice.
pub fn setup(spec: &ChartSpec, columns: &[String], numeric: &[String], cx: &App, change: impl Fn(ChartSpec, &mut Window, &mut App) + 'static) -> Div {
    let p = cx.palette().clone();
    let change = Rc::new(change);
    let menu = |id: &'static str, title: &'static str, current: String, items: Vec<(String, bool, ChartSpec)>| {
        let change = change.clone();
        h_flex().gap(px(5.)).child(div().text_size(SMALL).text_color(p.secondary_text).child(title)).child(Button::new(id).label(current).xsmall().outline().dropdown_caret(true).dropdown_menu(move |menu, _, _| {
            items.iter().fold(menu.max_h(px(320.)).scrollable(true), |menu, (text, on, spec)| {
                let (change, spec) = (change.clone(), spec.clone());
                menu.item(PopupMenuItem::new(text.clone()).checked(*on).on_click(move |_, window, cx| change(spec.clone(), window, cx)))
            })
        }))
    };
    let short = |s: String| if s.chars().count() > 24 { s.chars().take(23).chain(['…']).collect() } else { s };
    let kinds = ChartKind::ALL.iter().map(|k| (k.label().to_string(), spec.kind == *k, ChartSpec { kind: *k, ..spec.clone() })).collect();
    let labels = columns.iter().map(|c| (c.clone(), spec.label.as_ref() == Some(c), ChartSpec { label: Some(c.clone()), ..spec.clone() })).collect();
    let values = numeric
        .iter()
        .map(|c| {
            let on = spec.values.contains(c);
            let values = if on { spec.values.iter().filter(|v| *v != c).cloned().collect() } else { spec.values.iter().chain([c]).cloned().collect::<Vec<_>>() };
            let combine = match values.is_empty() {
                true => Combine::Count,
                false if spec.values.is_empty() && spec.combine == Combine::Count => Combine::Sum,
                false => spec.combine,
            };
            (c.clone(), on, ChartSpec { values, combine, ..spec.clone() })
        })
        .collect();
    let mut splits = vec![("Nothing".to_string(), spec.split.is_none(), ChartSpec { split: None, ..spec.clone() })];
    splits.extend(columns.iter().filter(|c| spec.label.as_ref() != Some(c)).map(|c| (c.clone(), spec.split.as_ref() == Some(c), ChartSpec { split: Some(c.clone()), ..spec.clone() })));
    let combines = Combine::ALL.iter().filter(|c| !spec.values.is_empty() || **c == Combine::Count).map(|c| (c.label().to_string(), spec.combine == *c, ChartSpec { combine: *c, ..spec.clone() })).collect();
    let number = spec.kind == ChartKind::Number;
    h_flex()
        .flex_wrap()
        .gap(px(12.))
        .child(menu("c-kind", "Chart", spec.kind.label().into(), kinds))
        .when(!number, |d| d.child(menu("c-label", "Label", short(spec.label.clone().unwrap_or_else(|| "Choose".into())), labels)))
        .child(menu("c-values", "Numbers", short(if spec.values.is_empty() { "Count of rows".into() } else { spec.values.join(", ") }), values))
        .when(!number && spec.kind != ChartKind::Pie, |d| d.child(menu("c-split", "Split by", short(spec.split.clone().unwrap_or_else(|| "Nothing".into())), splits)))
        .child(menu("c-combine", "Same label", spec.combine.label().into(), combines))
}
