//! The safe test copy: some rows of a real database, with stand-ins for
//! personal data, in another database.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::copy::Progress;
use quarry_core::testcopy::{self, ColumnChoice, Mask, Report};
use quarry_core::{ItemKind, Session};
use tokio::sync::mpsc;

use super::copy::{render_progress, render_results};
use super::endpoint::{Endpoint, EndpointEvent, dropdown};
use super::{hint, outcome, section};
use crate::prompt;
use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::widgets::segmented;

const SIZES: [u32; 4] = [100, 500, 1000, 5000];

pub struct TestCopy {
    source: Entity<Endpoint>,
    target: Entity<Endpoint>,
    choices: Vec<ColumnChoice>,
    size: usize,
    /// Show every column, not only the masked ones and those to look at.
    all: bool,
    looking: bool,
    step: Option<Progress>,
    cancel: Arc<AtomicBool>,
    error: Option<String>,
    done: Option<Report>,
    _subs: Vec<Subscription>,
}

impl TestCopy {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|_| Endpoint::new("Real database", false));
        let target = cx.new(|_| Endpoint::new("Test database", true));
        let subs = vec![
            cx.subscribe_in(&source, window, |v, _, _: &EndpointEvent, window, cx| {
                (v.choices, v.done, v.error) = (vec![], None, None);
                v.look(window, cx);
            }),
            cx.subscribe(&target, |v: &mut Self, _, _: &EndpointEvent, cx| {
                (v.done, v.error) = (None, None);
                cx.notify();
            }),
        ];
        Self { source, target, choices: vec![], size: 1, all: false, looking: false, step: None, cancel: Arc::default(), error: None, done: None, _subs: subs }
    }

    /// Reads the tables and suggests what to mask.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, schema) = {
            let s = self.source.read(cx);
            (s.session(), s.schema())
        };
        let Some(session) = session else { return cx.notify() };
        self.looking = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                let tables: Vec<_> = session.list_items(schema.as_deref()).await?.into_iter().filter(|i| i.kind == ItemKind::Table && !quarry_core::versions::is_own(&i.table)).map(|i| i.table).collect();
                testcopy::suggest(&session, &tables).await
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.looking = false;
                match r {
                    Ok(c) if c.is_empty() => v.error = Some("That database has no tables.".into()),
                    Ok(c) => v.choices = c,
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sessions(&self, cx: &App) -> Result<(Arc<Session>, Arc<Session>), String> {
        let (a, b) = (self.source.read(cx), self.target.read(cx));
        let (Some(s), Some(t)) = (a.session(), b.session()) else { return Err("Choose both databases first.".into()) };
        if a.same_place(b) {
            return Err("Both are the same database. Choose another one for the test copy.".into());
        }
        Ok((s, t))
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.sessions(cx) {
            self.error = Some(e);
            return cx.notify();
        }
        let look: Vec<String> = self.choices.iter().filter(|c| c.mask == Mask::Keep && c.look).map(|c| format!("{}.{}", c.table.name, c.column)).collect();
        let masked = self.choices.iter().filter(|c| c.mask != Mask::Keep).count();
        let mut text = format!(
            "This makes the tables in {} with about {} rows each, and stand-ins in {masked} columns. Tables that are already there are left out. The real database is only read.",
            self.target.read(cx).name(),
            SIZES[self.size]
        );
        if !look.is_empty() {
            let shown: Vec<String> = look.iter().take(8).cloned().collect();
            text.push_str(&format!(
                "\n\nThese columns are copied as they are, though they may hold personal data: {}{}.",
                shown.join(", "),
                if look.len() > shown.len() { format!(" and {} more", look.len() - shown.len()) } else { String::new() }
            ));
        }
        if self.target.read(cx).is_production() {
            text.push_str("\n\nThe test database's connection is tagged production.");
        }
        let this = cx.entity().downgrade();
        prompt::confirm("Make the test copy", &text, "Make it", window, cx, move |window, cx| {
            let _ = this.update(cx, |v, cx| v.start(window, cx));
        });
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok((source, target)) = self.sessions(cx) else { return };
        let schema = self.target.read(cx).schema();
        self.cancel = Arc::default();
        (self.error, self.done, self.step) = (None, None, Some(Progress::default()));
        let (choices, rows, cancel) = (self.choices.clone(), SIZES[self.size], self.cancel.clone());
        let (tx, mut rx) = mpsc::unbounded_channel::<Progress>();
        cx.spawn(async move |this, cx| {
            while let Some(p) = rx.recv().await {
                let alive = this.update(cx, |v, cx| {
                    if v.step.is_some() {
                        v.step = Some(p);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                target.set_read_only(false).await?;
                let r = testcopy::run(&source, &target, &choices, rows, schema.as_deref(), &move |p| drop(tx.send(p)), &cancel).await;
                let _ = target.set_read_only(true).await;
                r
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.step = None;
                match r {
                    Ok(done) => v.done = Some(done),
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_columns(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let kind = self.source.read(cx).session().map(|s| s.kind());
        let masked = self.choices.iter().filter(|c| c.mask != Mask::Keep).count();
        let look = self.choices.iter().filter(|c| c.mask == Mask::Keep && c.look).count();
        let shown = self.choices.iter().enumerate().filter(|(_, c)| self.all || c.look || c.mask != Mask::Keep);
        v_flex()
            .flex_1()
            .min_h(px(180.))
            .gap(px(6.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .child(section(format!("{masked} COLUMNS GET STAND-INS, {} STAY AS THEY ARE, {look} OF THOSE DESERVE A LOOK", self.choices.len() - masked), cx))
                    .child(Button::new("all-columns").label(if self.all { "Show fewer" } else { "Show every column" }).xsmall().ghost().on_click(cx.listener(|v, _, _, cx| {
                        v.all = !v.all;
                        cx.notify();
                    }))),
            )
            .child(v_flex().id("columns").flex_1().overflow_y_scroll().border_1().border_color(p.border).rounded(px(4.)).children(shown.map(|(i, c)| {
                let options = kind.map(|k| testcopy::choices(k, &c.data_type)).unwrap_or_default();
                let this = cx.entity().downgrade();
                let keep_marked = c.mask == Mask::Keep && c.look;
                h_flex()
                    .id(("column", i))
                    .px(px(10.))
                    .py(px(4.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(UI_TEXT)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .child(h_flex().gap(px(8.)).child(format!("{}.{}", c.table.name, c.column)).child(div().text_size(px(11.)).text_color(p.secondary_text).child(c.data_type.clone())))
                            .children(c.why.clone().map(|w| {
                                let text = if keep_marked { format!("Not masked: {w}") } else { w };
                                div().text_size(px(11.)).text_color(if keep_marked { p.danger } else { p.secondary_text }).child(text)
                            })),
                    )
                    .child(dropdown(("mask", i), c.mask.label().into(), options.iter().map(|m| m.label().to_string()).collect(), move |at, _, cx| {
                        let mask = options[at];
                        let _ = this.update(cx, |v, cx| {
                            v.choices[i].mask = mask;
                            v.choices[i].why = None;
                            cx.notify();
                        });
                    }))
            })))
    }
}

impl Render for TestCopy {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.step.is_some();
        let this = cx.entity().downgrade();
        let have = !self.choices.is_empty();
        v_flex()
            .id("testcopy")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(16.))
            .gap(px(10.))
            .child(self.source.clone())
            .child(self.target.clone())
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().w(px(120.)).flex_shrink_0().text_size(UI_TEXT).child("Rows per table"))
                    .child(segmented("size", &["100", "500", "1000", "5000"], self.size, 56., cx, move |i, _, cx| {
                        let _ = this.update(cx, |v, cx| {
                            v.size = i;
                            cx.notify();
                        });
                    }))
                    .child(div().flex_1().min_w(px(0.)).child(hint("The newest ones, and every row they point to.", cx))),
            )
            .child(hint(
                "The same real value gets the same stand-in everywhere, so rows still match. This is not full anonymity: whatever stays as it is, and how rows relate, can still point to a person. Check the columns below.",
                cx,
            ))
            .when(self.looking, |d| d.child(hint("Reading the tables...", cx)))
            .when(have && !busy && self.done.is_none(), |d| d.child(self.render_columns(cx)))
            .when(have && !busy, |d| {
                d.child(h_flex().gap(px(8.)).child(
                    Button::new("make").label(if self.done.is_some() { "Make another..." } else { "Make the test copy..." }).primary().small().disabled(busy).on_click(cx.listener(|v, _, window, cx| {
                        if v.done.take().is_some() {
                            cx.notify();
                        } else {
                            v.ask(window, cx);
                        }
                    })),
                ))
            })
            .children(self.error.clone().map(|e| outcome(&Err(e), cx)))
            .children(self.step.as_ref().map(|s| render_progress(s, self.cancel.clone(), cx)))
            .children(self.done.as_ref().map(|r| {
                let list = |title: String, names: &[String], cx: &App| {
                    v_flex().gap(px(2.)).child(section(title, cx)).child(div().text_size(UI_TEXT).child(if names.is_empty() { "None".to_string() } else { names.join(", ") }))
                };
                v_flex()
                    .gap(px(10.))
                    .child(render_results(&r.tables, cx))
                    .child(list(format!("STAND-INS ({})", r.masked.len()), &r.masked, cx))
                    .child(list(format!("REAL VALUES, WORTH A LOOK ({})", r.look_at.len()), &r.look_at, cx))
                    .child(list(format!("ALL COLUMNS WITH REAL VALUES ({})", r.kept.len()), &r.kept, cx))
            }))
    }
}
