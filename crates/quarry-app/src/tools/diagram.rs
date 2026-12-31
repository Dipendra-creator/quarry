//! The diagram page: a schema's tables and the links between them.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::count;
use quarry_core::diagram::{self, HEAD, ROW, WIDTH};

use super::endpoint::{Endpoint, EndpointEvent};
use super::{hint, outcome};
use crate::state::db;
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};

const ZOOMS: [f32; 7] = [0.35, 0.5, 0.65, 0.8, 1., 1.25, 1.5];

pub struct Diagram {
    place: Entity<Endpoint>,
    running: bool,
    drawn: Option<Rc<diagram::Diagram>>,
    zoom: usize,
    /// The table whose links stand out.
    picked: Option<usize>,
    scroll: ScrollHandle,
    note: Option<Result<String, String>>,
    _sub: Subscription,
}

impl Diagram {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let place = cx.new(|_| Endpoint::new("Database", false));
        let sub = cx.subscribe(&place, |v: &mut Self, _, _: &EndpointEvent, cx| {
            (v.drawn, v.note, v.picked) = (None, None, None);
            cx.notify();
        });
        Self { place, running: false, drawn: None, zoom: 4, picked: None, scroll: ScrollHandle::new(), note: None, _sub: sub }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, schema) = {
            let e = self.place.read(cx);
            (e.session(), e.schema())
        };
        let Some(session) = session else {
            self.note = Some(Err("Choose a database first.".into()));
            return cx.notify();
        };
        (self.running, self.note, self.picked) = (true, None, None);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { diagram::load(&session, schema.as_deref()).await }).await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.running = false;
                match r {
                    Ok(d) if d.tables.is_empty() => v.note = Some(Err("There are no tables here.".into())),
                    Ok(d) => {
                        // The largest size that shows it from left to right.
                        let room = f32::from(window.viewport_size().width) - 245.;
                        v.zoom = (2..5).rev().find(|z| d.width * ZOOMS[*z] <= room).unwrap_or(2);
                        v.scroll.set_offset(point(px(0.), px(0.)));
                        v.drawn = Some(Rc::new(d));
                    }
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Changes the size and keeps the middle of the view where it is.
    fn zoom_by(&mut self, step: isize, cx: &mut Context<Self>) {
        let to = self.zoom.saturating_add_signed(step).min(ZOOMS.len() - 1);
        let by = ZOOMS[to] / ZOOMS[self.zoom];
        let (at, half) = (self.scroll.offset(), self.scroll.bounds().size / 2.);
        let keep = |at: Pixels, half: Pixels| (at - half) * by + half;
        self.scroll.set_offset(point(keep(at.x, half.width).min(px(0.)), keep(at.y, half.height).min(px(0.))));
        self.zoom = to;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.drawn.clone() else { return };
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some("diagram.svg"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let r = std::fs::write(&path, d.svg());
            let _ = this.update(cx, |v, cx| {
                v.note = Some(r.map(|_| format!("Saved to {}.", path.display())).map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
    }

    fn render_drawing(&self, d: &Rc<diagram::Diagram>, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let z = ZOOMS[self.zoom];
        let at = |v: f32| px(v * z);
        let picked = self.picked;
        let near = |t: usize| picked.is_none_or(|p| t == p || d.links.iter().any(|l| (l.from, l.to) == (p, t) || (l.to, l.from) == (p, t)));
        let lines = {
            let (d, quiet, strong) = (d.clone(), p.secondary_text, p.accent);
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let to = |(x, y): (f32, f32)| bounds.origin + point(px(x * z), px(y * z));
                    for pass in [false, true] {
                        for l in &d.links {
                            let on = picked.is_some_and(|p| l.from == p || l.to == p);
                            if on != pass {
                                continue;
                            }
                            let color = if on { strong } else if picked.is_some() { quiet.opacity(0.25) } else { quiet.opacity(if d.links.len() > 60 { 0.4 } else { 0.8 }) };
                            let width = px(if on { 1.8 } else { 1.2 } * z.max(0.7));
                            let ([a, b, c, e], _) = d.curve(l);
                            let mut path = PathBuilder::stroke(width);
                            path.move_to(to(a));
                            path.cubic_bezier_to(to(e), to(b), to(c));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color);
                            }
                            for m in d.end_marks(l) {
                                let mut path = PathBuilder::stroke(width);
                                path.move_to(to(m[0]));
                                path.line_to(to(m[1]));
                                if let Ok(path) = path.build() {
                                    window.paint_path(path, color);
                                }
                            }
                        }
                    }
                },
            )
            .absolute()
            .size_full()
        };
        // Only the boxes in view, and some around it, are built.
        let (view, off) = (self.scroll.bounds().size, self.scroll.offset());
        let around = px(400.);
        let seen = |x: f32, y: f32, h: f32| {
            view.width <= px(0.) || (at(x) + off.x < view.width + around && at(x + WIDTH) + off.x > -around && at(y) + off.y < view.height + around && at(y + h) + off.y > -around)
        };
        let boxes = d.tables.iter().enumerate().filter(|(_, t)| seen(t.x, t.y, t.height())).map(|(i, t)| {
            let small = z < 0.6;
            v_flex()
                .id(("table", i))
                .absolute()
                .left(at(t.x))
                .top(at(t.y))
                .w(at(WIDTH))
                .h(at(t.height()))
                .overflow_hidden()
                .rounded(at(5.))
                .border_1()
                .border_color(if picked == Some(i) { p.accent } else { p.border })
                .bg(p.window)
                .surface(&p)
                .when(!near(i), |d| d.opacity(0.35))
                .cursor_pointer()
                .child(
                    div()
                        .h(at(HEAD - 1.))
                        .flex_shrink_0()
                        .px(at(8.))
                        .line_height(at(HEAD - 1.))
                        .bg(p.selection)
                        .tinted(&p)
                        .text_color(p.selection_text)
                        .text_size(at(if small { 15. } else { 12. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(t.name.clone()),
                )
                .children(t.rows.iter().map(|r| {
                    h_flex()
                        .h(at(ROW))
                        .flex_shrink_0()
                        .px(at(8.))
                        .gap(at(6.))
                        .text_size(at(11.))
                        .line_height(at(ROW))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .when(r.primary, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .when(r.linked, |d| d.text_color(p.accent))
                                .child(r.name.clone()),
                        )
                        .child(div().max_w(at(100.)).truncate().text_color(p.secondary_text).child(r.data_type.clone()))
                }))
                .when(t.more > 0, |d| d.child(div().h(at(ROW)).px(at(8.)).text_size(at(11.)).line_height(at(ROW)).text_color(p.secondary_text).child(format!("and {} more", t.more))))
                .on_click(cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.picked = (v.picked != Some(i)).then_some(i);
                    cx.notify();
                }))
        });
        let boxes: Vec<_> = boxes.collect();
        div()
            .id("drawing")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .border_1()
            .border_color(p.border)
            .rounded(px(6.))
            .bg(p.window_secondary)
            .surface(&p)
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .on_scroll_wheel(cx.listener(|v, e: &ScrollWheelEvent, _, cx| {
                if e.modifiers.secondary() {
                    let up = e.delta.pixel_delta(px(16.)).y;
                    if up != px(0.) {
                        v.zoom_by(if up > px(0.) { 1 } else { -1 }, cx);
                    }
                    cx.stop_propagation();
                }
                cx.notify();
            }))
            .on_click(cx.listener(|v, _, _, cx| {
                v.picked = None;
                cx.notify();
            }))
            .child(div().relative().w(at(d.width)).h(at(d.height)).child(lines).children(boxes))
    }
}

impl Render for Diagram {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let drawn = self.drawn.clone();
        let tools = drawn.as_ref().map(|d| {
            let mut about = format!("{}, {}", count(d.tables.len() as u64, "table"), count(d.links.len() as u64, "link"));
            if d.outside > 0 {
                about.push_str(&format!(" ({} more to other schemas)", d.outside));
            }
            h_flex()
                .flex_1()
                .justify_end()
                .gap(px(8.))
                .text_size(UI_TEXT)
                .child(div().text_color(p.secondary_text).child(about))
                .child(Button::new("smaller").label("−").small().outline().disabled(self.zoom == 0).on_click(cx.listener(|v, _, _, cx| v.zoom_by(-1, cx))))
                .child(div().w(px(38.)).text_center().child(format!("{:.0}%", ZOOMS[self.zoom] * 100.)))
                .child(Button::new("larger").label("+").small().outline().disabled(self.zoom + 1 == ZOOMS.len()).on_click(cx.listener(|v, _, _, cx| v.zoom_by(1, cx))))
                .child(Button::new("save-svg").label("Save as SVG...").small().outline().on_click(cx.listener(|v, _, window, cx| v.save(window, cx))))
        });
        let drawing = drawn.map(|d| self.render_drawing(&d, cx).into_any_element());
        v_flex()
            .size_full()
            .px(px(20.))
            .pb(px(16.))
            .gap(px(10.))
            .child(self.place.clone())
            .child(
                h_flex()
                    .gap(px(10.))
                    .child(Button::new("draw").label(if self.drawn.is_some() { "Draw again" } else { "Draw" }).primary().small().loading(self.running).disabled(self.running).on_click(cx.listener(|v, _, window, cx| v.run(window, cx))))
                    .children(tools),
            )
            .children(self.note.as_ref().map(|n| outcome(n, cx)))
            .when(drawing.is_some(), |d| d.child(hint("Click a table to see only its links. The fork is the side where many rows can point to the same one.", cx)))
            .children(drawing)
    }
}
