//! The database doctor: examines a database and reports.

use std::rc::Rc;

use chrono::Local;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use quarry_core::chart::count;
use quarry_core::doctor::{Report, examine, milliseconds, times};

use super::endpoint::{Endpoint, EndpointEvent};
use super::{hint, outcome, section};
use crate::risk::level_color;
use crate::state::db;
use crate::theme::{MONO, PaletteExt as _, UI_TEXT};

pub struct Doctor {
    place: Entity<Endpoint>,
    running: bool,
    report: Option<Rc<Report>>,
    note: Option<Result<String, String>>,
    _sub: Subscription,
}

impl Doctor {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let place = cx.new(|_| Endpoint::new("Database", false));
        let sub = cx.subscribe(&place, |v: &mut Self, _, _: &EndpointEvent, cx| {
            (v.report, v.note) = (None, None);
            cx.notify();
        });
        Self { place, running: false, report: None, note: None, _sub: sub }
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
        (self.running, self.report, self.note) = (true, None, None);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { examine(&session, schema.as_deref()).await }).await;
            let _ = this.update(cx, |v, cx| {
                v.running = false;
                match r {
                    Ok(r) => v.report = Some(Rc::new(r)),
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.report else { return };
        let text = r.markdown(&self.place.read(cx).name(), &Local::now().format("%d %b %Y, %H:%M").to_string());
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some("database-report.md"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let r = std::fs::write(&path, text);
            let _ = this.update(cx, |v, cx| {
                v.note = Some(r.map(|_| format!("Saved to {}.", path.display())).map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
    }

    fn render_report(&self, r: &Rc<Report>, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let copy = |id: ElementId, text: String| Button::new(id).label("Copy").xsmall().ghost().on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())));
        let code = |text: String| div().p(px(8.)).rounded(px(4.)).border_1().border_color(p.border).bg(p.window_secondary).font_family(MONO).text_size(px(11.)).child(text);
        let list = |title: &str, items: &[String], cx: &App| {
            v_flex().gap(px(2.)).child(section(title.to_uppercase(), cx)).children(items.iter().map(|i| div().text_size(UI_TEXT).text_color(p.secondary_text).child(i.clone())))
        };
        let mut out = v_flex().gap(px(12.)).child(
            h_flex()
                .gap(px(10.))
                .child(section(format!("{} IN {}", count(r.problems.len() as u64, "problem"), count(r.tables as u64, "table")).to_uppercase(), cx).flex_1())
                .child(Button::new("save-report").label("Save the report...").small().outline().on_click(cx.listener(|v, _, window, cx| v.save(window, cx)))),
        );
        for (i, problem) in r.problems.iter().enumerate() {
            let more = problem.about.len().saturating_sub(12);
            out = out.child(
                v_flex()
                    .p(px(12.))
                    .gap(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .text_size(UI_TEXT)
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .child(div().flex_1().min_w(px(0.)).text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(problem.title.clone()))
                            .child(div().text_color(level_color(problem.level, &p)).child(problem.level.label())),
                    )
                    .child(div().text_color(p.secondary_text).child(problem.why.clone()))
                    .children(problem.about.iter().take(12).map(|a| div().child(a.clone())))
                    .children((more > 0).then(|| div().text_color(p.secondary_text).child(format!("and {more} more, in the saved report"))))
                    .children(problem.fix.clone().map(|f| {
                        let shown: Vec<&str> = f.lines().take(12).collect();
                        let cut = if f.lines().count() > 12 { "\n..." } else { "" };
                        v_flex()
                            .gap(px(4.))
                            .child(h_flex().gap(px(8.)).text_color(p.secondary_text).child("SQL that solves it, for you to read and run:").child(copy(("fix", i).into(), f.clone())))
                            .child(code(format!("{}{cut}", shown.join("\n"))))
                    })),
            );
        }
        if !r.slow.is_empty() {
            out = out.child(section("QUERIES THAT TAKE THE MOST TIME", cx)).child(v_flex().border_1().border_color(p.border).rounded(px(6.)).children(r.slow.iter().enumerate().map(|(i, q)| {
                let sql: String = q.sql.chars().take(260).collect();
                h_flex()
                    .items_start()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(7.))
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(UI_TEXT)
                    .child(
                        v_flex()
                            .w(px(130.))
                            .flex_shrink_0()
                            .child(format!("{} in all", milliseconds(q.total_ms)))
                            .child(div().text_size(px(11.)).text_color(p.secondary_text).child(if q.calls == 1 { times(1) } else { format!("{}, {} each", times(q.calls), milliseconds(q.mean_ms)) })),
                    )
                    .child(div().flex_1().min_w(px(0.)).font_family(MONO).text_size(px(11.)).child(sql))
                    .child(copy(("slow", i).into(), q.sql.clone()))
            })));
        }
        if !r.fine.is_empty() {
            out = out.child(list("Fine", &r.fine, cx));
        }
        if !r.skipped.is_empty() {
            out = out.child(list("Not examined", &r.skipped, cx));
        }
        out
    }
}

impl Render for Doctor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.report.clone().map(|r| self.render_report(&r, cx).into_any_element());
        v_flex()
            .id("doctor")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(16.))
            .gap(px(10.))
            .child(self.place.clone())
            .child(hint("It only reads. What it suggests is for you to run, best at a quiet hour.", cx))
            .child(h_flex().child(Button::new("examine").label("Examine").primary().small().loading(self.running).disabled(self.running).on_click(cx.listener(|v, _, window, cx| v.run(window, cx)))))
            .children(self.note.as_ref().map(|n| outcome(n, cx)))
            .children(report)
    }
}
