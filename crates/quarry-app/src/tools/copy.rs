//! Copying tables, or a whole database, into another database.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::count;
use quarry_core::copy::{self, IfExists, Options, Plan, Progress, TableResult};
use quarry_core::{ItemKind, Session, TableRef, compare, dump};
use tokio::sync::mpsc;

use super::endpoint::{Endpoint, EndpointEvent};
use super::{hint, outcome, section};
use crate::prompt;
use crate::state::db;
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Tables,
    /// Every table, then views, then a check of every row.
    Database,
}

/// What a whole database's move found when it checked itself.
#[derive(Default)]
struct Checked {
    /// Per table: how its rows compare.
    rows: Vec<(String, Result<String, String>)>,
    modules_made: Vec<String>,
    modules_left: Vec<String>,
}

enum Step {
    Copying(Progress),
    Checking(String),
}

pub struct Copy {
    mode: Mode,
    source: Entity<Endpoint>,
    target: Entity<Endpoint>,
    tables: Vec<TableRef>,
    left_out: HashSet<TableRef>,
    append: bool,
    with_rows: bool,
    plan: Option<Arc<Plan>>,
    planning: bool,
    show_sql: bool,
    step: Option<Step>,
    cancel: Arc<AtomicBool>,
    error: Option<String>,
    done: Option<(Vec<TableResult>, Option<Checked>)>,
    _subs: Vec<Subscription>,
}

impl Copy {
    pub fn new(mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|_| Endpoint::new("From", false));
        let target = cx.new(|_| Endpoint::new("To", true));
        let subs = vec![
            cx.subscribe_in(&source, window, |v, _, _: &EndpointEvent, window, cx| {
                v.forget(cx);
                v.load_tables(window, cx);
            }),
            cx.subscribe(&target, |v: &mut Self, _, _: &EndpointEvent, cx| v.forget(cx)),
        ];
        Self {
            mode,
            source,
            target,
            tables: vec![],
            left_out: HashSet::new(),
            append: false,
            with_rows: true,
            plan: None,
            planning: false,
            show_sql: false,
            step: None,
            cancel: Arc::default(),
            error: None,
            done: None,
            _subs: subs,
        }
    }

    /// The plan no longer fits what is chosen.
    fn forget(&mut self, cx: &mut Context<Self>) {
        (self.plan, self.error, self.done) = (None, None, None);
        cx.notify();
    }

    fn load_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tables.clear();
        self.left_out.clear();
        let (session, schema) = {
            let s = self.source.read(cx);
            (s.session(), s.schema())
        };
        let Some(session) = session else { return };
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.list_items(schema.as_deref()).await }).await;
            let _ = this.update(cx, |v, cx| {
                match r {
                    Ok(items) => v.tables = items.into_iter().filter(|i| i.kind == ItemKind::Table && !quarry_core::versions::is_own(&i.table)).map(|i| i.table).collect(),
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn chosen(&self) -> Vec<TableRef> {
        self.tables.iter().filter(|t| self.mode == Mode::Database || !self.left_out.contains(t)).cloned().collect()
    }

    fn sessions(&self, cx: &App) -> Result<(Arc<Session>, Arc<Session>), String> {
        let (a, b) = (self.source.read(cx), self.target.read(cx));
        let (Some(s), Some(t)) = (a.session(), b.session()) else { return Err("Choose both databases first.".into()) };
        if a.same_place(b) {
            return Err("Both are the same database. Choose another one to copy to.".into());
        }
        Ok((s, t))
    }

    fn make_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget(cx);
        let (source, target) = match self.sessions(cx) {
            Ok(x) => x,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let tables = self.chosen();
        if tables.is_empty() {
            self.error = Some("Choose at least one table.".into());
            return;
        }
        let options = Options {
            target_schema: self.target.read(cx).schema(),
            if_exists: if self.append { IfExists::Append } else { IfExists::Skip },
            rows: self.with_rows,
        };
        self.planning = true;
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { copy::plan(&source, &target, &tables, &options).await }).await;
            let _ = this.update(cx, |v, cx| {
                v.planning = false;
                match r {
                    Ok(p) => v.plan = Some(Arc::new(p)),
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.clone() else { return };
        let target = self.target.read(cx);
        let live: Vec<_> = plan.tables.iter().filter(|t| t.blocked.is_none()).collect();
        let new = live.iter().filter(|t| !t.exists).count();
        let added = live.len() - new;
        let mut text = format!("This makes {new} table{} in {} and writes {} there.", if new == 1 { "" } else { "s" }, target.name(), count(plan.total_rows(), "row"));
        if added > 0 {
            text.push_str(&format!(" {added} of the tables are already there; their rows are added to what is in them."));
        }
        if target.is_production() {
            text.push_str("\n\nThat connection is tagged production.");
        }
        text.push_str("\n\nThe source is only read. Quarry cannot undo a copy.");
        let this = cx.entity().downgrade();
        prompt::confirm(if self.mode == Mode::Tables { "Copy tables" } else { "Copy the whole database" }, &text, "Start", window, cx, move |window, cx| {
            let _ = this.update(cx, |v, cx| v.start(window, cx));
        });
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(plan), Ok((source, target))) = (self.plan.clone(), self.sessions(cx)) else { return };
        let schemas = (self.source.read(cx).schema(), self.target.read(cx).schema());
        self.cancel = Arc::default();
        (self.error, self.done) = (None, None);
        self.step = Some(Step::Copying(Progress::default()));
        let (cancel, whole, rows) = (self.cancel.clone(), self.mode == Mode::Database, self.with_rows);
        let (tx, mut rx) = mpsc::unbounded_channel::<Step>();
        cx.spawn(async move |this, cx| {
            while let Some(step) = rx.recv().await {
                let alive = this.update(cx, |v, cx| {
                    if v.step.is_some() {
                        v.step = Some(step);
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
                let report = tx.clone();
                let result = copy::run(&source, &target, &plan, &move |p| drop(report.send(Step::Copying(p))), &cancel).await;
                let mut checked = None;
                if let (Ok(done), true) = (&result, whole && !cancel.load(Ordering::Relaxed)) {
                    let mut c = Checked::default();
                    let _ = tx.send(Step::Checking("Copying views and functions...".into()));
                    (c.modules_made, c.modules_left) = dump::copy_modules(&source, &target, schemas.0.as_deref(), schemas.1.as_deref()).await.unwrap_or_else(|e| (vec![], vec![format!("{e:#}")]));
                    if rows {
                        for (t, r) in plan.tables.iter().zip(done) {
                            if t.exists || r.error.is_some() || r.skipped.is_some() {
                                continue;
                            }
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            let _ = tx.send(Step::Checking(format!("Checking every row of {}...", t.source.name)));
                            let same = match compare::rows(&source, &t.source, &target, &t.target, 0).await {
                                Ok(d) if d.is_equal() => Ok(format!("{} checked, all the same", count(d.same, "row"))),
                                Ok(d) => Err(format!("{} the same, {} differ, {} missing, {} extra", count(d.same, "row"), d.changed, d.only_source, d.only_target)),
                                Err(e) => Err(format!("could not be checked: {e:#}")),
                            };
                            c.rows.push((r.table.clone(), same));
                        }
                    }
                    checked = Some(c);
                }
                let _ = target.set_read_only(true).await;
                Ok((result?, checked))
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.step = None;
                v.plan = None;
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

    fn render_tables(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let all = self.left_out.is_empty();
        v_flex()
            .gap(px(6.))
            .child(
                h_flex().gap(px(10.)).child(section(format!("TABLES ({})", self.tables.len()), cx)).child(Button::new("all").label(if all { "Choose none" } else { "Choose all" }).xsmall().ghost().on_click(cx.listener(
                    |v, _, _, cx| {
                        v.left_out = if v.left_out.is_empty() { v.tables.iter().cloned().collect() } else { HashSet::new() };
                        v.forget(cx);
                    },
                ))),
            )
            .child(
                h_flex()
                    .id("tables")
                    .items_start()
                    .flex_wrap()
                    .max_h(px(150.))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .gap(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .children(self.tables.iter().map(|t| {
                        let table = t.clone();
                        div().w(px(210.)).child(Checkbox::new(SharedString::from(format!("t-{}", t.name))).label(t.name.clone()).checked(!self.left_out.contains(t)).on_click(cx.listener(
                            move |v, on: &bool, _, cx| {
                                if *on { v.left_out.remove(&table) } else { v.left_out.insert(table.clone()) };
                                v.forget(cx);
                            },
                        )))
                    })),
            )
    }

    fn render_plan(&self, plan: &Plan, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let live = plan.tables.iter().filter(|t| t.blocked.is_none()).count();
        v_flex()
            .gap(px(8.))
            .child(section(format!("PLAN: {live} OF {} TABLES, {} ROWS", plan.tables.len(), plan.total_rows()), cx))
            .child(v_flex().id("plan").max_h(px(260.)).overflow_y_scroll().border_1().border_color(p.border).rounded(px(4.)).children(plan.tables.iter().enumerate().map(|(i, t)| {
                let (what, color) = match (&t.blocked, t.exists) {
                    (Some(why), _) => (format!("Left out: {why}"), p.danger),
                    (None, true) => (format!("{} added to the table that is there", count(t.rows, "row")), p.primary_key),
                    (None, false) => (format!("New table, {}", count(t.rows, "row")), p.secondary_text),
                };
                v_flex()
                    .id(("plan", i))
                    .px(px(10.))
                    .py(px(5.))
                    .gap(px(2.))
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(UI_TEXT)
                    .child(h_flex().gap(px(10.)).child(div().font_weight(FontWeight::MEDIUM).child(t.source.name.clone())).child(div().flex_1().min_w(px(0.)).text_color(color).child(what)))
                    .when(t.blocked.is_none(), |d| d.children(t.notes.iter().map(|n| div().text_size(px(11.)).text_color(p.secondary_text).child(n.clone()))))
            })))
            .when(self.show_sql, |d| {
                d.child(
                    div()
                        .id("sql")
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .p(px(8.))
                        .border_1()
                        .border_color(p.border)
                        .rounded(px(4.))
                        .bg(p.window_secondary)
                        .surface(&p)
                        .font_family(p.mono)
                        .text_size(px(11.))
                        .child(plan.sql()),
                )
            })
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(Button::new("start").label("Start copying...").primary().small().disabled(live == 0).on_click(cx.listener(|v, _, window, cx| v.ask(window, cx))))
                    .child(Button::new("show-sql").label(if self.show_sql { "Hide the SQL" } else { "Show the SQL" }).small().on_click(cx.listener(|v, _, _, cx| {
                        v.show_sql = !v.show_sql;
                        cx.notify();
                    }))),
            )
    }
}

/// How a run went, table by table. Shared with the test copy.
pub fn render_results(done: &[TableResult], cx: &App) -> Div {
    let p = cx.palette().clone();
    let ok = done.iter().filter(|r| r.complete()).count();
    let rows: u64 = done.iter().map(|r| r.copied).sum();
    v_flex()
        .gap(px(8.))
        .child(outcome(&if ok == done.len() { Ok(format!("Done: {}, {}.", count(ok as u64, "table"), count(rows, "row"))) } else { Err(format!("{ok} of {} tables were copied whole, {}. The others are listed below.", done.len(), count(rows, "row"))) }, cx))
        .child(v_flex().id("results").max_h(px(300.)).overflow_y_scroll().border_1().border_color(p.border).rounded(px(4.)).children(done.iter().enumerate().map(|(i, r)| {
            let (text, color) = match (&r.error, &r.skipped) {
                (Some(e), _) => (e.clone(), p.danger),
                (_, Some(s)) => (format!("Left out: {s}"), p.primary_key),
                _ if r.complete() => (format!("{}, as many as were read", count(r.copied, "row")), p.success),
                _ => (format!("read {}, and {} there", count(r.source_rows, "row"), count(r.target_rows, "row")), p.danger),
            };
            v_flex()
                .id(("result", i))
                .px(px(10.))
                .py(px(5.))
                .gap(px(2.))
                .border_b_1()
                .border_color(p.border)
                .text_size(UI_TEXT)
                .child(h_flex().items_start().gap(px(10.)).child(div().flex_shrink_0().font_weight(FontWeight::MEDIUM).child(r.table.clone())).child(div().flex_1().min_w(px(0.)).text_color(color).child(text)))
                .children(r.warnings.iter().map(|w| div().text_size(px(11.)).text_color(p.secondary_text).child(w.clone())))
        })))
}

/// The bar and Stop button of a running copy. Shared with the test copy.
pub fn render_progress(p: &Progress, cancel: Arc<AtomicBool>, cx: &App) -> Div {
    let share = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0. };
    let all = if p.tables > 0 { (p.tables_done as f32 + share) / p.tables as f32 * 100. } else { 0. };
    let stopping = cancel.load(Ordering::Relaxed);
    v_flex()
        .gap(px(6.))
        .child(Bar::new("copy-progress").value(all))
        .child(
            h_flex()
                .gap(px(10.))
                .child(hint(
                    if stopping {
                        "Stopping...".to_string()
                    } else if p.total > 0 {
                        format!("{}: {} of {} rows. Table {} of {}.", p.table, p.done, p.total, p.tables_done + 1, p.tables)
                    } else {
                        format!("{} ({} of {})", p.table, p.tables_done + 1, p.tables.max(1))
                    },
                    cx,
                ))
                .child(Button::new("stop").label("Stop").small().disabled(stopping).on_click(move |_, window, _| {
                    cancel.store(true, Ordering::Relaxed);
                    window.refresh();
                })),
        )
}

impl Render for Copy {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let busy = self.step.is_some();
        let database = self.mode == Mode::Database;
        let switch = |id: &'static str, on: bool, text: &'static str, set: fn(&mut Self, bool), cx: &mut Context<Self>| {
            h_flex()
                .gap(px(8.))
                .child(Switch::new(id).checked(on).disabled(busy).on_click(cx.listener(move |v, on: &bool, _, cx| {
                    set(v, *on);
                    v.forget(cx);
                })))
                .child(div().text_size(UI_TEXT).child(text))
        };
        let progress = self.step.as_ref().map(|s| match s {
            Step::Copying(at) => render_progress(at, self.cancel.clone(), cx),
            Step::Checking(what) => v_flex().gap(px(6.)).child(Bar::new("checking").loading(true)).child(hint(what.clone(), cx)),
        });
        let checked = self.done.as_ref().and_then(|(_, c)| c.as_ref()).map(|c| {
            v_flex()
                .gap(px(6.))
                .when(!c.rows.is_empty(), |d| {
                    let bad = c.rows.iter().filter(|(_, r)| r.is_err()).count();
                    d.child(section("EVERY ROW COMPARED WITH THE SOURCE", cx))
                        .when(bad == 0, |d| d.child(outcome(&Ok(format!("All rows of {} are the same on both sides.", count(c.rows.len() as u64, "table"))), cx)))
                        .children(c.rows.iter().filter(|(_, r)| r.is_err()).map(|(t, r)| outcome(&Err(format!("{t}: {}", r.as_ref().unwrap_err())), cx)))
                })
                .when(!c.modules_made.is_empty(), |d| d.child(hint(format!("Views and functions made too: {}.", c.modules_made.join(", ")), cx)))
                .when(!c.modules_left.is_empty(), |d| d.child(section("TO MAKE BY HAND", cx)).children(c.modules_left.iter().map(|m| div().text_size(UI_TEXT).text_color(p.text).child(m.clone()))))
                .child(hint("Triggers, users and permissions are not moved.", cx))
        });
        v_flex()
            .id("copy")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(16.))
            .gap(px(10.))
            .child(self.source.clone())
            .child(self.target.clone())
            .when(!database && !self.tables.is_empty(), |d| d.child(self.render_tables(cx)))
            .when(database && !self.tables.is_empty(), |d| d.child(hint(format!("All {} tables, then the views and functions when both sides are the same engine, then a check of every row.", self.tables.len()), cx)))
            .child(switch("with-rows", self.with_rows, "Copy the rows, not only the tables' structure", |v, on| v.with_rows = on, cx))
            .when(!database, |d| d.child(switch("append", self.append, "Add rows to tables that are already there (otherwise those are left out)", |v, on| v.append = on, cx)))
            .child(
                h_flex().child(
                    Button::new("plan")
                        .label("Look at both and make a plan")
                        .small()
                        .when(self.plan.is_none(), |b| b.primary())
                        .loading(self.planning)
                        .disabled(self.planning || busy)
                        .on_click(cx.listener(|v, _, window, cx| v.make_plan(window, cx))),
                ),
            )
            .children(self.error.clone().map(|e| outcome(&Err(e), cx)))
            .when(!busy, |d| d.children(self.plan.clone().map(|plan| self.render_plan(&plan, cx).into_any_element())))
            .children(progress)
            .children(self.done.as_ref().map(|(r, _)| render_results(r, cx)))
            .children(checked)
    }
}
