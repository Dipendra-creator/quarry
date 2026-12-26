//! Compare two databases and write the SQL that would make the second like
//! the first. Quarry never runs that SQL by itself.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::compare::{self, Action, StructureDiff};
use quarry_core::{DriverKind, ItemKind, Session, TableRef};

use super::endpoint::{Endpoint, EndpointEvent};
use super::{hint, outcome, section};
use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};

/// Rows of each kind the SQL holds for one table.
const ROW_LIMIT: usize = 1000;

struct RowsResult {
    table: String,
    text: String,
    equal: bool,
    /// Its statements, without and with the ones that delete.
    sql: Result<(String, String), String>,
}

struct Found {
    diff: StructureDiff,
    rows: Vec<RowsResult>,
    source: String,
    target: String,
    kind: DriverKind,
    session: Arc<Session>,
}

pub struct Compare {
    first: Entity<Endpoint>,
    second: Entity<Endpoint>,
    rows: bool,
    with_losses: bool,
    running: Option<String>,
    error: Option<String>,
    found: Option<Found>,
    note: Option<Result<String, String>>,
    _subs: Vec<Subscription>,
}

impl Compare {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let first = cx.new(|_| Endpoint::new("First", false));
        let second = cx.new(|_| Endpoint::new("Second", false));
        let subs = [&first, &second]
            .map(|e| {
                cx.subscribe(e, |v: &mut Self, _, _: &EndpointEvent, cx| {
                    (v.found, v.error, v.note) = (None, None, None);
                    cx.notify();
                })
            })
            .into();
        Self { first, second, rows: false, with_losses: false, running: None, error: None, found: None, note: None, _subs: subs }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (a, b) = (self.first.read(cx), self.second.read(cx));
        let (Some(source), Some(target)) = (a.session(), b.session()) else {
            self.error = Some("Choose both databases first.".into());
            return cx.notify();
        };
        if a.same_place(b) {
            self.error = Some("Both are the same database.".into());
            return cx.notify();
        }
        let (names, schemas) = ((a.name(), b.name()), (a.schema(), b.schema()));
        (self.running, self.error, self.found, self.note) = (Some("Comparing the structure...".into()), None, None, None);
        cx.notify();
        let with_rows = self.rows;
        cx.spawn_in(window, async move |this, cx| {
            let (s, t, sch) = (source.clone(), target.clone(), schemas.clone());
            let diff = db(async move { compare::structure(&s, &t, sch.0.as_deref(), sch.1.as_deref()).await }).await;
            let diff = match diff {
                Ok(d) => d,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        (v.running, v.error) = (None, Some(format!("{e:#}")));
                        cx.notify();
                    });
                    return;
                }
            };
            let mut rows = Vec::new();
            if with_rows {
                let (s, t, sch) = (source.clone(), target.clone(), schemas.clone());
                let pairs = db(async move {
                    let tables = |items: Vec<quarry_core::Item>| items.into_iter().filter(|i| i.kind == ItemKind::Table).map(|i| i.table).collect::<Vec<TableRef>>();
                    let (a, b) = (tables(s.list_items(sch.0.as_deref()).await?), tables(t.list_items(sch.1.as_deref()).await?));
                    Ok(a.into_iter().filter_map(|x| b.iter().find(|y| y.name.eq_ignore_ascii_case(&x.name)).cloned().map(|y| (x, y))).collect::<Vec<_>>())
                })
                .await
                .unwrap_or_default();
                let n = pairs.len();
                for (i, (x, y)) in pairs.into_iter().enumerate() {
                    let text = format!("Comparing the rows of {} ({} of {n})...", x.name, i + 1);
                    if this.update(cx, |v, cx| {
                        v.running = Some(text);
                        cx.notify();
                    })
                    .is_err()
                    {
                        return;
                    }
                    let (s, t, table) = (source.clone(), target.clone(), x.name.clone());
                    let r = db(async move {
                        let d = compare::rows(&s, &x, &t, &y, ROW_LIMIT).await?;
                        let structure = t.structure(&y).await?;
                        let sql = (d.sql(&t, &structure, false), d.sql(&t, &structure, true));
                        Ok((d, sql))
                    })
                    .await;
                    rows.push(match r {
                        Ok((d, sql)) => RowsResult {
                            table,
                            equal: d.is_equal(),
                            text: if d.is_equal() {
                                format!("all {} rows are the same", d.same)
                            } else {
                                format!("{} the same, {} differ, {} only in the first, {} only in the second", d.same, d.changed, d.only_source, d.only_target)
                            } + &if d.not_compared.is_empty() { String::new() } else { format!(" (not compared: {})", d.not_compared.join(", ")) },
                            sql: if d.has_key || d.is_equal() { Ok(sql) } else { Err("no primary key, so no SQL can name its rows".into()) },
                        },
                        Err(e) => RowsResult { table, equal: false, text: String::new(), sql: Err(format!("{e:#}")) },
                    });
                }
            }
            let _ = this.update(cx, |v, cx| {
                v.running = None;
                v.found = Some(Found { diff, rows, source: names.0, target: names.1, kind: target.kind(), session: target });
                cx.notify();
            });
        })
        .detach();
    }

    fn script(&self) -> Option<String> {
        let f = self.found.as_ref()?;
        let mut out = compare::script(&f.diff, f.kind, &f.source, &f.target, self.with_losses);
        for r in f.rows.iter().filter(|r| !r.equal) {
            out.push_str(&format!("\n-- Rows of {}: {}\n", r.table, r.text));
            match &r.sql {
                Ok((careful, full)) => out.push_str(if self.with_losses { full } else { careful }),
                Err(e) => out.push_str(&format!("-- {}\n", e.replace('\n', " "))),
            }
        }
        Some(out)
    }

    fn open_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(sql), Some(f)) = (self.script(), self.found.as_ref()) else { return };
        let config = f.session.config.clone();
        let (database, target) = (f.session.database(), f.target.clone());
        let sessions = crate::state::AppState::get(cx).sessions.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                Ok(match sessions.get(&config.id) {
                    Some(s) => s,
                    None => sessions.connect(config).await?,
                })
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.note = Some(match r {
                    Ok(s) => {
                        let other = s.database() != database;
                        crate::workspace::open_script(s, "Make it alike".into(), sql, cx);
                        if other {
                            Err(format!("Opened in an SQL editor. That connection is on another database now: switch it to {database} before you run anything."))
                        } else {
                            Ok(format!("Opened in an SQL editor of {target}. Nothing has been run."))
                        }
                    }
                    Err(e) => Err(format!("{e:#}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sql) = self.script() else { return };
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some("make-alike.sql"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let r = std::fs::write(&path, sql);
            let _ = this.update(cx, |v, cx| {
                v.note = Some(r.map(|_| format!("Saved to {}.", path.display())).map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Compare {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let busy = self.running.is_some();
        let results = self.found.as_ref().map(|f| {
            let losses = f.diff.differences.iter().any(|d| d.loses_data) || f.rows.iter().any(|r| r.sql.as_ref().is_ok_and(|(a, b)| a != b));
            let nothing = f.diff.differences.is_empty() && f.rows.iter().all(|r| r.equal);
            let line = |mark: &'static str, color: Hsla, title: String, rest: Option<String>, id: usize| {
                h_flex()
                    .id(("diff", id))
                    .items_start()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(5.))
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(UI_TEXT)
                    .child(div().w(px(64.)).flex_shrink_0().text_color(color).child(mark))
                    .child(v_flex().flex_1().min_w(px(0.)).child(title).children(rest.map(|r| div().text_size(px(11.)).text_color(p.secondary_text).child(r))))
            };
            let mut n = 0;
            let mut lines: Vec<AnyElement> = Vec::new();
            for d in &f.diff.differences {
                let (mark, color) = match d.action {
                    Action::Add => ("Add", p.success),
                    Action::Change => ("Change", p.primary_key),
                    Action::Remove => ("Remove", p.danger),
                };
                let rest = d.by_hand.as_ref().map(|w| format!("By hand: {w}")).or(d.loses_data.then(|| "Can lose data".to_string()));
                n += 1;
                lines.push(line(mark, color, format!("{}: {}", d.object, d.what), rest, n).into_any_element());
            }
            for r in &f.rows {
                n += 1;
                let (mark, color) = if r.equal { ("Same", p.secondary_text) } else { ("Rows", p.primary_key) };
                lines.push(line(mark, color, format!("{}: {}", r.table, r.text), r.sql.as_ref().err().cloned(), n).into_any_element());
            }
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .gap(px(8.))
                .child(section(
                    if nothing {
                        format!("NO DIFFERENCES ({} TABLES THE SAME)", f.diff.same)
                    } else {
                        format!("DIFFERENCES IN STRUCTURE: {}. TABLES THE SAME: {}.", f.diff.differences.len(), f.diff.same)
                    },
                    cx,
                ))
                .child(v_flex().id("differences").flex_1().min_h(px(120.)).overflow_y_scroll().border_1().border_color(p.border).rounded(px(4.)).children(lines))
                .child(hint(format!("Not compared: {}.", f.diff.not_compared.join("; ")), cx))
                .when(!nothing, |d| {
                    d.when(losses, |d| {
                        d.child(
                            h_flex()
                                .gap(px(8.))
                                .child(Switch::new("losses").checked(self.with_losses).on_click(cx.listener(|v, on: &bool, _, cx| {
                                    v.with_losses = *on;
                                    cx.notify();
                                })))
                                .child(div().text_size(UI_TEXT).child(if self.with_losses {
                                    "Statements that can lose data are in the SQL. Read them before you run it."
                                } else {
                                    "Statements that can lose data are in the SQL as comments only."
                                })),
                        )
                    })
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(Button::new("open").label("Open the SQL").primary().small().on_click(cx.listener(|v, _, window, cx| v.open_sql(window, cx))))
                            .child(Button::new("copy").label("Copy").small().on_click(cx.listener(|v, _, _, cx| {
                                if let Some(sql) = v.script() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(sql));
                                    v.note = Some(Ok("Copied.".into()));
                                    cx.notify();
                                }
                            })))
                            .child(Button::new("save").label("Save as file...").small().on_click(cx.listener(|v, _, window, cx| v.save(window, cx)))),
                    )
                })
                .children(self.note.as_ref().map(|r| outcome(r, cx)))
        });
        v_flex()
            .size_full()
            .px(px(20.))
            .pb(px(16.))
            .gap(px(10.))
            .child(self.first.clone())
            .child(self.second.clone())
            .child(hint("The SQL would make the second database like the first. Quarry only writes it: you read it and run it yourself.", cx))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(Button::new("compare").label("Compare").primary().small().loading(busy).disabled(busy).on_click(cx.listener(|v, _, window, cx| v.run(window, cx))))
                    .child(Switch::new("rows").checked(self.rows).on_click(cx.listener(|v, on: &bool, _, cx| {
                        v.rows = *on;
                        cx.notify();
                    })))
                    .child(div().text_size(UI_TEXT).child("Compare the rows of each table too")),
            )
            .children(self.running.clone().map(|t| hint(t, cx)))
            .children(self.error.clone().map(|e| outcome(&Err(e), cx)))
            .children(results)
    }
}
