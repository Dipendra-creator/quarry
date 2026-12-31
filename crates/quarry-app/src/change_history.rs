//! "Change history": earlier versions of a table's rows, whichever program
//! changed them, with a way back. Also a small shop to try it on.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::changes::ColumnValues;
use quarry_core::versions::{Change, DEFAULT_KEEP, Demo, Event, Health, Kept, Op, Restored, Settings, State, Version, Who, differing};
use quarry_core::{Session, TableRef, Value};

use crate::guard;
use crate::prompt;
use crate::state::db;
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::tools::{hint, outcome, section};
use crate::widgets::{icon, placeholder, segmented};
use crate::workspace::ConnWorkspace;

/// Changes read at a time.
const PAGE: u32 = 200;
const LIMITS: [u32; 3] = [10, 50, 100];
const HEIGHT: f32 = 500.;

enum View {
    Loading,
    /// Turning it on, or other settings.
    Setup,
    /// What happened in the whole table.
    Table,
    /// The versions of one row.
    Row { key: String, name: String, versions: Option<Vec<Version>>, selected: usize },
}

type Changed = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ChangeHistory {
    session: Arc<Session>,
    table: TableRef,
    /// Called when rows were put back.
    changed: Changed,
    /// The row it was opened for, until its history is there.
    wanted: Option<ColumnValues>,
    keys: Vec<String>,
    columns: Vec<String>,
    kept: Option<Kept>,
    view: View,
    events: Vec<Event>,
    more: bool,
    only_deleted: bool,
    /// Index into [`LIMITS`], then "another number", then "all".
    limit: usize,
    number: Entity<InputState>,
    left_out: HashSet<String>,
    sql: Option<String>,
    busy: bool,
    note: Option<Result<String, String>>,
    /// In the demo, which explains itself.
    demo: bool,
    _subs: Vec<Subscription>,
}

/// Opens the history of `table`, at one row if its `key` is given.
pub fn open(session: Arc<Session>, workspace: WeakEntity<ConnWorkspace>, table: TableRef, key: Option<ColumnValues>, window: &mut Window, cx: &mut App) {
    let title = SharedString::from(format!("Change history of {}", table.name));
    let of = table.clone();
    let changed: Changed = Rc::new(move |window, cx| {
        let (ws, table) = (workspace.clone(), of.clone());
        window.defer(cx, move |window, cx| {
            let _ = ws.update(cx, |w, cx| w.rows_changed(Some(&table), window, cx));
        });
    });
    let view = cx.new(|cx| ChangeHistory::new(session, table, key, changed, false, window, cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(900.)).child(view.clone()).on_ok(|_, _, _| false));
}

fn when(at: &chrono::DateTime<chrono::Local>) -> String {
    let today = chrono::Local::now().date_naive();
    if at.date_naive() == today { at.format("%H:%M:%S").to_string() } else { at.format("%-d %b %Y, %H:%M:%S").to_string() }
}

fn who(w: &Who) -> String {
    let mut out: Vec<String> = Vec::new();
    out.extend(w.app_user.clone());
    out.extend(w.user.clone().map(|u| if w.app_user.is_some() { format!("as {u}") } else { u }));
    out.extend(w.app.clone().map(|a| format!("with {a}")));
    out.extend(w.address.clone().map(|a| format!("from {a}")));
    out.join(" ")
}

fn shown(v: &Option<String>) -> String {
    v.clone().unwrap_or_else(|| "NULL".into())
}

fn short(v: &Option<String>) -> String {
    let text = shown(v).split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > 28 { format!("{}…", text.chars().take(27).collect::<String>()) } else { text }
}

/// "price 250 → 300, stock 4 → 3".
fn summary(before: Option<&[(String, Option<String>)]>, after: &State, keys: &[String]) -> String {
    let value = |row: &[(String, Option<String>)], c: &str| row.iter().find(|(n, _)| n == c).map(|(_, v)| short(v)).unwrap_or_default();
    let first = |row: &[(String, Option<String>)]| row.iter().filter(|(c, _)| !keys.contains(c)).take(4).map(|(_, v)| short(v)).collect::<Vec<_>>().join(", ");
    match (before, after) {
        (Some(b), State::Row(a)) => {
            let changed = differing(&b.to_vec(), a);
            let mut out: Vec<String> = changed.iter().take(3).map(|c| format!("{c} {} → {}", value(b, c), value(a, c))).collect();
            if changed.len() > 3 {
                out.push(format!("{} more", changed.len() - 3));
            }
            out.join(", ")
        }
        (Some(row), _) => first(row),
        (None, State::Row(row)) => first(row),
        _ => String::new(),
    }
}

fn verb(op: Op) -> &'static str {
    match op {
        Op::Added => "Added",
        Op::Changed => "Changed",
        Op::Deleted => "Deleted",
        Op::Emptied => "Emptied",
    }
}

fn bytes(n: u64) -> String {
    match n {
        n if n < 1 << 20 => format!("{} KB", (n / 1024).max(1)),
        n if n < 1 << 30 => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
        n => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
    }
}

impl ChangeHistory {
    fn new(session: Arc<Session>, table: TableRef, wanted: Option<ColumnValues>, changed: Changed, demo: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let number = cx.new(|cx| InputState::new(window, cx).placeholder("Number"));
        let sub = cx.subscribe_in(&number, window, |v: &mut Self, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                v.sql = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } if v.settings(cx).is_some() && !v.busy && !v.keys.is_empty() && !v.session.read_only() => v.turn_on(window, cx),
            _ => {}
        });
        let mut v = Self {
            session,
            table,
            changed,
            wanted,
            keys: vec![],
            columns: vec![],
            kept: None,
            view: View::Loading,
            events: vec![],
            more: false,
            only_deleted: false,
            limit: LIMITS.iter().position(|l| *l == DEFAULT_KEEP).unwrap_or(0),
            number,
            left_out: HashSet::new(),
            sql: None,
            busy: false,
            note: None,
            demo,
            _subs: vec![sub],
        };
        v.load(window, cx);
        v
    }

    /// Reads whether it is on, and then what there is to show.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, table, wanted) = (self.session.clone(), self.table.clone(), self.wanted.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                let structure = session.structure(&table).await?;
                let kept = session.kept(&table).await?;
                let key = match (&kept, &wanted) {
                    (Some(_), Some(k)) => session.version_key(&table, k).await?,
                    _ => None,
                };
                Ok((structure, kept, key))
            })
            .await;
            let _ = this.update_in(cx, |v, window, cx| {
                match r {
                    Ok((structure, kept, key)) => {
                        v.keys = structure.primary_key();
                        v.columns = structure.columns.iter().map(|c| c.name.clone()).collect();
                        v.kept = kept;
                        match (&v.kept, key) {
                            (None, _) => v.view = View::Setup,
                            (Some(_), Some(key)) => {
                                v.wanted = None;
                                v.show_row(key, window, cx);
                            }
                            (Some(_), None) => {
                                if matches!(v.view, View::Loading | View::Setup) {
                                    v.view = View::Table;
                                }
                                v.refresh(window, cx);
                            }
                        }
                    }
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads again what is on screen.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let View::Row { key, .. } = &self.view {
            return self.show_row(key.clone(), window, cx);
        }
        self.read_events(None, window, cx);
    }

    fn read_events(&mut self, before: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let (session, table) = (self.session.clone(), self.table.clone());
        let deleted = self.only_deleted;
        let only = deleted.then_some(Op::Deleted);
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.table_changes(&table, before, only, PAGE).await }).await;
            let _ = this.update(cx, |v, cx| {
                if v.only_deleted != deleted {
                    return;
                }
                match r {
                    Ok(e) => {
                        v.more = e.len() == PAGE as usize;
                        if before.is_none() {
                            v.events.clear();
                        }
                        v.events.extend(e);
                    }
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_row(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.session.key_text(&self.keys, &key);
        let same = matches!(&self.view, View::Row { key: k, .. } if *k == key);
        if !same {
            self.view = View::Row { key: key.clone(), name, versions: None, selected: 0 };
        }
        let (session, table, of) = (self.session.clone(), self.table.clone(), key.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.row_versions(&table, &of).await }).await;
            let _ = this.update(cx, |v, cx| {
                match (r, &mut v.view) {
                    (Ok(list), View::Row { key: k, versions, selected, .. }) if *k == key => {
                        // The one before now is what most people come for.
                        *selected = if list.len() > 1 { 1 } else { 0 };
                        *versions = Some(list);
                    }
                    (Err(e), _) => v.note = Some(Err(format!("{e:#}"))),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = View::Table;
        self.refresh(window, cx);
        cx.notify();
    }

    // ---- turning on and off --------------------------------------------------------

    fn settings(&self, cx: &App) -> Option<Settings> {
        let keep = match self.limit {
            i if i < LIMITS.len() => Some(LIMITS[i]),
            i if i == LIMITS.len() => Some(self.number.read(cx).value().trim().parse().ok().filter(|n| *n > 0)?),
            _ => None,
        };
        Some(Settings { keep, left_out: self.columns.iter().filter(|c| self.left_out.contains(*c)).cloned().collect() })
    }

    /// Starts from the settings that are there.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(k) = &self.kept else { return };
        self.left_out = k.settings.left_out.iter().cloned().collect();
        self.limit = match k.settings.keep {
            None => LIMITS.len() + 1,
            Some(n) => LIMITS.iter().position(|l| *l == n).unwrap_or(LIMITS.len()),
        };
        let text = k.settings.keep.map(|n| n.to_string()).unwrap_or_default();
        self.number.update(cx, |i, cx| i.set_value(text, window, cx));
        (self.view, self.sql, self.note) = (View::Setup, None, None);
        cx.notify();
    }

    fn toggle_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sql.take().is_some() {
            return cx.notify();
        }
        let Some(settings) = self.settings(cx) else { return };
        let (session, table) = (self.session.clone(), self.table.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.turn_on_sql(&table, &settings).await }).await;
            let _ = this.update(cx, |v, cx| {
                match r {
                    Ok(sql) => v.sql = Some(format!("{};", sql.join(";\n\n"))),
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn turn_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.settings(cx) else { return };
        let new = !self.kept.as_ref().is_some_and(|k| k.health == Health::On);
        let (session, table) = (self.session.clone(), self.table.clone());
        self.run(&format!("-- Keep the change history of {}\nCREATE TRIGGER …", self.table.qualified()), window, cx, async move { session.turn_on(&table, &settings).await }, move |v, _, window, cx| {
            v.note = Some(Ok(if new { "On. From now on every change to this table is kept, whichever program makes it.".into() } else { "Changed.".to_string() }));
            v.view = View::Loading;
            v.load(window, cx);
        });
    }

    /// The same settings once more: new columns, lost triggers.
    fn repair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut settings) = self.kept.as_ref().map(|k| k.settings.clone()) else { return };
        settings.left_out.retain(|c| self.columns.contains(c));
        self.left_out = settings.left_out.iter().cloned().collect();
        let (session, table) = (self.session.clone(), self.table.clone());
        self.run(&format!("-- Keep the change history of {} again\nCREATE TRIGGER …", self.table.qualified()), window, cx, async move { session.turn_on(&table, &settings).await }, |v, _, window, cx| {
            v.note = Some(Ok("On again.".into()));
            v.load(window, cx);
        });
    }

    fn turn_off(&mut self, erase: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (title, text, ok) = if erase {
            ("Delete the history?", "Every kept version of this table's rows is deleted, for good, and all that Quarry added for it is taken out of the database. The rows themselves stay as they are.", "Delete history")
        } else {
            ("Stop keeping history?", "New changes are no longer kept. The versions there are stay, and you can turn it on again.", "Stop")
        };
        let this = cx.entity().downgrade();
        prompt::confirm(title, text, ok, window, cx, move |window, cx| {
            let this = this.clone();
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |v, cx| {
                    let (session, table) = (v.session.clone(), v.table.clone());
                    let sql = format!("-- Change history of {} off\nDROP TRIGGER …", v.table.qualified());
                    v.run(&sql, window, cx, async move { session.turn_off(&table, erase).await }, move |v, _, window, cx| {
                        v.note = Some(Ok(if erase { "The history is deleted, and nothing of it is left in the database.".into() } else { "Stopped. What was kept is still here.".to_string() }));
                        v.view = View::Loading;
                        v.load(window, cx);
                    });
                });
            });
        });
    }

    /// Runs one job that writes, after what safe mode asks for.
    fn run<T: Send + 'static>(
        &mut self,
        sql: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl Future<Output = anyhow::Result<T>> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let this = cx.entity().downgrade();
        guard::guarded(&self.session.clone(), sql, window, cx, move |window, cx| {
            let _ = this.update(cx, |v, cx| {
                (v.busy, v.note) = (true, None);
                cx.notify();
                cx.spawn_in(window, async move |this, cx| {
                    let r = db(job).await;
                    let _ = this.update_in(cx, |v, window, cx| {
                        v.busy = false;
                        match r {
                            Ok(t) => then(v, t, window, cx),
                            Err(e) => {
                                v.note = Some(Err(format!("{e:#}")));
                                // Another program may have been first: show how it is now.
                                if matches!(v.view, View::Row { .. } | View::Table) {
                                    v.refresh(window, cx);
                                }
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            });
        });
    }

    // ---- putting back ---------------------------------------------------------------

    fn done(&mut self, r: Restored, window: &mut Window, cx: &mut Context<Self>) {
        self.note = Some(Ok(r.text()));
        (self.changed.clone())(window, cx);
        self.load(window, cx);
    }

    fn restore(&mut self, change: i64, seen: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let (session, table) = (self.session.clone(), self.table.clone());
        let sql = format!("-- Put a row of {0} back as it was\nUPDATE {0} …", self.table.qualified());
        self.run(&sql, window, cx, async move { session.restore_version(&table, change, seen).await }, Self::done);
    }

    fn restore_set(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        let (session, table) = (self.session.clone(), self.table.clone());
        cx.spawn_in(window, async move |this, cx| {
            let of = change.clone();
            let n = db(async move { session.set_size(&table, &of).await }).await.unwrap_or_default();
            let _ = this.update_in(cx, |v, window, cx| {
                let text = format!(
                    "{} of {} were changed or deleted together at {}. They get the values they had before. Rows that changed again since stay as they are, and so do rows that were added.",
                    quarry_core::chart::count(n, "row"),
                    v.table.name,
                    when(&change.at)
                );
                let this = cx.entity().downgrade();
                prompt::confirm("Put these rows back?", &text, "Put back", window, cx, move |window, cx| {
                    let (this, id) = (this.clone(), change.id);
                    window.defer(cx, move |window, cx| {
                        let _ = this.update(cx, |v, cx| {
                            let (session, table) = (v.session.clone(), v.table.clone());
                            let sql = format!("-- Put {n} rows of {0} back as they were\nUPDATE {0} …", v.table.qualified());
                            v.run(&sql, window, cx, async move { session.restore_set(&table, id).await }, Self::done);
                        });
                    });
                });
            });
        })
        .detach();
    }

    fn forget(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let text = "Every kept version of this row is deleted, for good. Use it for data that has to go, such as a person who asked for it. The row itself, if it is still there, stays as it is.";
        prompt::confirm("Delete this row's history?", text, "Delete versions", window, cx, move |window, cx| {
            let (this, key) = (this.clone(), key.clone());
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |v, cx| {
                    let (session, table) = (v.session.clone(), v.table.clone());
                    v.run("-- Delete the change history of one row\nDELETE FROM …", window, cx, async move { session.forget_row(&table, &key).await }, |v, n, window, cx| {
                        v.note = Some(Ok(format!("Deleted {}.", quarry_core::chart::count(n as u64, "version"))));
                        v.view = View::Table;
                        v.load(window, cx);
                    });
                });
            });
        });
    }

    // ---- drawing --------------------------------------------------------------------

    fn render_setup(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let this = cx.entity().downgrade();
        let new = self.kept.is_none();
        let read_only = self.session.read_only();
        let sqlite = self.session.kind() == quarry_core::DriverKind::Sqlite;
        let labels: Vec<String> = LIMITS.iter().map(|n| n.to_string()).chain(["Other".into(), "All".into()]).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let no_key = self.keys.is_empty() && !self.columns.is_empty();
        let ready = self.settings(cx).is_some() && !no_key;
        let mut notes = vec!["Private values are kept too, also after a row is deleted. Leave such columns out above."];
        notes.push(if sqlite {
            "SQLite does not know who made a change. Rows replaced with INSERT OR REPLACE are not kept, and a kept column cannot be dropped until history is off."
        } else {
            "Rows emptied with TRUNCATE are not kept. If a version cannot be written, the change itself still goes through."
        });
        v_flex()
            .id("setup")
            .size_full()
            .overflow_y_scroll()
            .gap(px(12.))
            .when(new, |d| {
                d.child(div().text_size(UI_TEXT).child(
                    "Keep what every row held before each change, even when another program makes it and Quarry is closed. Then see its earlier versions here, and put any of them back.",
                ))
                .child(
                    h_flex().gap(px(8.)).child(Button::new("try").label("See how it works").icon(icon(IconName::Play, 12., p.icon)).small().outline().on_click(|_, window, cx| open_demo(window, cx))).child(hint("On a small shop made up for it. Your database is not touched.", cx)),
                )
            })
            .when(no_key, |d| d.child(div().text_size(UI_TEXT).text_color(p.danger).child("This table has no primary key. Without one, a row cannot be told from another, so its history cannot be kept.")))
            .child(section("VERSIONS TO KEEP OF EACH ROW", cx))
            .child(
                h_flex()
                    .gap(px(10.))
                    .child(segmented("limit", &labels, self.limit, 62., cx, move |i, _, cx| {
                        let _ = this.update(cx, |v, cx| {
                            (v.limit, v.sql) = (i, None);
                            cx.notify();
                        });
                    }))
                    .when(self.limit == LIMITS.len(), |d| d.child(div().w(px(110.)).child(Input::new(&self.number).small()))),
            )
            .child(hint(if self.limit > LIMITS.len() { "Nothing is dropped. The history only ever grows, so look at its size here now and then." } else { "When a row has more, its oldest version is dropped by itself." }, cx))
            .child(section("COLUMNS TO KEEP", cx))
            .child(h_flex().flex_wrap().gap(px(14.)).children(self.columns.iter().enumerate().map(|(i, c)| {
                let key = self.keys.contains(c);
                let name = c.clone();
                h_flex()
                    .gap(px(6.))
                    .text_size(UI_TEXT)
                    .child(Switch::new(("column", i)).small().checked(!self.left_out.contains(c)).disabled(key).on_click(cx.listener(move |v, on: &bool, _, cx| {
                        if *on {
                            v.left_out.remove(&name);
                        } else {
                            v.left_out.insert(name.clone());
                        }
                        v.sql = None;
                        cx.notify();
                    })))
                    .child(c.clone())
            })))
            .child(section("GOOD TO KNOW", cx))
            .child(hint("Quarry adds triggers to this table, and a place of its own in this database for the old versions. Every change then takes a little longer: in our tests, less than a tenth of a millisecond for one row, and up to two seconds more for 100,000 rows at once.", cx))
            .children(notes.into_iter().map(|n| hint(n, cx)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(Button::new("on").label(if new { "Keep history" } else { "Save" }).primary().small().loading(self.busy).disabled(!ready || read_only || self.busy).on_click(cx.listener(|v, _, window, cx| v.turn_on(window, cx))))
                    .child(Button::new("sql-button").label(if self.sql.is_some() { "Hide the SQL" } else { "Show what is added" }).small().outline().disabled(!ready).on_click(cx.listener(|v, _, window, cx| v.toggle_sql(window, cx))))
                    .when(!new, |d| d.child(Button::new("cancel").label("Cancel").small().outline().on_click(cx.listener(|v, _, window, cx| v.back(window, cx)))))
                    .when(read_only, |d| d.child(hint("Switch to Full access first.", cx))),
            )
            .children(self.sql.clone().map(|sql| {
                div().id("sql").flex_shrink_0().p(px(8.)).rounded(px(4.)).border_1().border_color(p.border).bg(p.window_secondary).font_family(p.mono).text_size(px(11.)).child(sql)
            }))
            .into_any_element()
    }

    fn render_status(&self, k: &Kept, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let read_only = self.session.read_only();
        let limit = k.settings.keep.map_or("all versions".to_string(), |n| if n == 1 { "the last version".into() } else { format!("the last {n} versions") });
        let left_out = if k.settings.left_out.is_empty() { String::new() } else { format!(", without {}", k.settings.left_out.join(", ")) };
        let (color, text) = match &k.health {
            Health::On => (p.success, format!("Keeping {limit} of each row{left_out}")),
            Health::Stopped => (p.secondary_text, "Stopped. New changes are not kept".to_string()),
            Health::Broken(why) => (p.danger, why.clone()),
        };
        let what = if self.session.kind() == quarry_core::DriverKind::Sqlite { "" } else { ", for all tables together" };
        v_flex()
            .gap(px(4.))
            .flex_shrink_0()
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().size(px(8.)).flex_shrink_0().rounded(px(4.)).bg(color))
                    .child(div().flex_1().min_w(px(0.)).text_size(UI_TEXT).child(text))
                    .when(!self.demo, |d| {
                        d.when(k.health != Health::On, |d| d.child(Button::new("again").label("Turn on again").primary().small().disabled(read_only || self.busy).on_click(cx.listener(|v, _, window, cx| v.repair(window, cx)))))
                            .when(k.health == Health::On, |d| {
                                d.child(Button::new("settings").label("Settings...").small().outline().disabled(read_only).on_click(cx.listener(|v, _, window, cx| v.edit(window, cx))))
                                    .child(Button::new("stop").label("Stop...").small().outline().disabled(read_only || self.busy).on_click(cx.listener(|v, _, window, cx| v.turn_off(false, window, cx))))
                            })
                            .child(Button::new("erase").label("Delete history...").small().outline().disabled(read_only || self.busy).on_click(cx.listener(|v, _, window, cx| v.turn_off(true, window, cx))))
                    }),
            )
            .child(hint(
                format!("{} since {}. History takes {} in this database{what}.", quarry_core::chart::count(k.versions, "version"), k.since.format("%-d %B %Y"), bytes(k.bytes)),
                cx,
            ))
            .into_any_element()
    }

    fn badge(op: Op, cx: &App) -> Div {
        let p = cx.palette();
        let bg = match op {
            Op::Added => p.added,
            Op::Changed => p.modified,
            Op::Deleted | Op::Emptied => p.deleted,
        };
        div().w(px(62.)).flex_shrink_0().px(px(6.)).py(px(1.)).rounded(px(3.)).bg(bg).text_color(p.text).text_size(px(10.)).text_center().child(verb(op))
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let this = cx.entity().downgrade();
        let read_only = self.session.read_only();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, e) in self.events.iter().enumerate() {
            let c = &e.change;
            let set = |j: usize| self.events.get(j).map(|e| &e.change.set);
            // A line above what was changed together, where there is more than one.
            if (i == 0 || set(i - 1) != Some(&c.set)) && set(i + 1) == Some(&c.set) {
                let n = self.events[i..].iter().take_while(|e| e.change.set == c.set).count();
                let open_end = i + n == self.events.len() && self.more;
                let can = self.events[i..i + n].iter().find(|e| matches!(e.change.op, Op::Changed | Op::Deleted)).map(|e| e.change.clone());
                rows.push(
                    h_flex()
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .flex_shrink_0()
                        .bg(p.window_secondary)
                        .surface(&p)
                        .border_b_1()
                        .border_color(p.border)
                        .text_size(px(11.))
                        .text_color(p.secondary_text)
                        .child(div().flex_1().child(format!("{}{n} changes made together", if open_end { "Over " } else { "" })))
                        .children(can.map(|c| {
                            Button::new(("set", c.id as usize)).label("Put these rows back...").xsmall().outline().disabled(read_only || self.busy).on_click(cx.listener(move |v, _, window, cx| v.restore_set(c.clone(), window, cx)))
                        }))
                        .into_any_element(),
                );
            }
            let key = c.new_key.clone().unwrap_or_else(|| c.key.clone());
            let emptied = c.op == Op::Emptied;
            let name = if emptied { "The whole table, with TRUNCATE".to_string() } else { self.session.key_text(&self.keys, &key) };
            let id = c.id;
            rows.push(
                h_flex()
                    .id(("event", c.id as usize))
                    .min_h(px(32.))
                    .px(px(10.))
                    .py(px(5.))
                    .gap(px(10.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(UI_TEXT)
                    .when(!emptied, |d| d.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(cx.listener(move |v, _, window, cx| v.show_row(key.clone(), window, cx))))
                    .child(div().flex_shrink_0().min_w(px(62.)).font_family(p.mono).text_size(px(11.)).text_color(p.secondary_text).child(when(&c.at)))
                    .child(Self::badge(c.op, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .child(h_flex().gap(px(8.)).child(div().flex_shrink_0().font_weight(FontWeight::MEDIUM).child(name)).child(div().flex_1().min_w(px(0.)).truncate().child(summary(c.before.as_deref(), &e.after, &self.keys))))
                            .children(Some(who(&c.who)).filter(|w| !w.is_empty()).map(|w| div().text_size(px(10.)).text_color(p.secondary_text).child(w))),
                    )
                    .when(c.op == Op::Deleted, |d| {
                        d.child(Button::new(("bring", id as usize)).label("Bring back").icon(icon(IconName::Undo2, 11., p.icon)).xsmall().disabled(read_only || self.busy).on_click(cx.listener(move |v, _, window, cx| {
                            cx.stop_propagation();
                            v.restore(id, None, window, cx)
                        })))
                    })
                    .into_any_element(),
            );
        }
        let empty = rows.is_empty();
        let last = self.events.last().map(|e| e.change.id);
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .gap(px(8.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(segmented("which", &["All changes", "Deleted rows"], self.only_deleted as usize, 96., cx, move |i, window, cx| {
                        let _ = this.update(cx, |v, cx| {
                            v.only_deleted = i == 1;
                            v.events.clear();
                            v.read_events(None, window, cx);
                            cx.notify();
                        });
                    }))
                    .child(div().flex_1())
                    .child(Button::new("refresh").label("Look again").icon(icon(IconName::RefreshCw, 11., p.icon)).small().outline().on_click(cx.listener(|v, _, window, cx| v.load(window, cx)))),
            )
            .child(
                v_flex()
                    .id("events")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .when(empty, |d| d.child(placeholder(if self.only_deleted { "No deleted rows are kept." } else { "Nothing has changed yet. Change a row, here or in any other program, then look again." }, cx)))
                    .children(rows)
                    .when(self.more, |d| {
                        d.child(h_flex().p(px(8.)).justify_center().child(Button::new("more").label("Show older").small().outline().on_click(cx.listener(move |v, _, window, cx| v.read_events(last, window, cx)))))
                    }),
            )
            .into_any_element()
    }

    fn render_row(&self, key: &str, name: &str, versions: Option<&[Version]>, selected: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let read_only = self.session.read_only();
        let forget = key.to_string();
        let head = h_flex()
            .gap(px(8.))
            .flex_shrink_0()
            .child(Button::new("back").label("All rows").icon(icon(IconName::ChevronLeft, 12., p.icon)).small().outline().on_click(cx.listener(|v, _, window, cx| v.back(window, cx))))
            .child(div().flex_1().min_w(px(0.)).truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(name.to_string()))
            .when(!self.demo, |d| d.child(Button::new("forget").label("Delete this row's history...").small().outline().disabled(read_only || self.busy).on_click(cx.listener(move |v, _, window, cx| v.forget(forget.clone(), window, cx)))));
        let Some(versions) = versions else { return v_flex().flex_1().gap(px(8.)).child(head).child(placeholder("Reading...", cx)).into_any_element() };
        let seen = versions.iter().find_map(|v| v.by.as_ref()).map(|c| c.id);
        let list = versions.iter().enumerate().map(|(i, v)| {
            let on = i == selected;
            let older = versions.get(i + 1).map(|o| &o.state);
            let title = match (&v.by, i) {
                (Some(c), _) => when(&c.at),
                (None, 0) => "Not changed since history is on".into(),
                (None, _) => "Oldest version kept".into(),
            };
            let what = match (&v.state, &v.by, older) {
                (State::Unknown, ..) => "Not kept".to_string(),
                (State::Gone, None, _) => "Not there yet".into(),
                (State::Gone, Some(_), _) => String::new(),
                (s, _, Some(State::Row(o))) => summary(Some(o), s, &[]),
                (s, ..) => summary(None, s, &self.keys),
            };
            let fg = if on { p.selection_text } else { p.text };
            let soft = if on { p.selection_text } else { p.secondary_text };
            v_flex()
                .id(("version", i))
                .px(px(10.))
                .py(px(7.))
                .gap(px(3.))
                .flex_shrink_0()
                .border_b_1()
                .border_color(p.border)
                .text_size(UI_TEXT)
                .text_color(fg)
                .cursor_pointer()
                .when(on, |d| d.bg(p.selection).tinted(&p))
                .when(!on, |d| d.hover(|s| s.bg(p.hover)))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().flex_1().min_w(px(0.)).font_weight(FontWeight::MEDIUM).child(title))
                        .when(i == 0, |d| d.child(div().px(px(6.)).rounded(px(3.)).bg(p.accent).text_color(white()).text_size(px(10.)).child("Now")))
                        .children(v.by.as_ref().map(|c| Self::badge(c.op, cx))),
                )
                .when(!what.is_empty(), |d| d.child(div().truncate().text_color(soft).child(what)))
                .children(v.by.as_ref().map(|c| who(&c.who)).filter(|w| !w.is_empty()).map(|w| div().text_size(px(10.)).text_color(soft).child(w)))
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let View::Row { selected, .. } = &mut v.view {
                        *selected = i;
                    }
                    cx.notify();
                }))
        });
        let chosen = &versions[selected.min(versions.len() - 1)];
        let now = &versions[0].state;
        let detail = match &chosen.state {
            State::Row(cells) => {
                let differ = match now {
                    State::Row(n) if selected > 0 => differing(cells, n),
                    _ => vec![],
                };
                v_flex().children(cells.iter().enumerate().map(|(i, (c, v))| {
                    let changed = differ.contains(c);
                    let current = match now {
                        State::Row(n) if changed => n.iter().find(|(n, _)| n == c).map(|(_, v)| v.clone()),
                        _ => None,
                    };
                    let value = |v: &Option<String>| div().min_w(px(0.)).when(v.is_none(), |d| d.italic().text_color(p.null_value)).child(shown(v).chars().take(2000).collect::<String>());
                    v_flex()
                        .id(("cell", i))
                        .px(px(10.))
                        .py(px(6.))
                        .gap(px(2.))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(p.border)
                        .when(changed, |d| d.bg(p.modified))
                        .child(div().text_size(px(10.)).text_color(p.secondary_text).child(c.clone()))
                        .child(div().text_size(UI_TEXT).child(value(v)))
                        .when_some(current, |d, n| d.child(h_flex().items_start().gap(px(4.)).text_size(px(11.)).text_color(p.secondary_text).child("now:").child(value(&n))))
                }))
                .into_any_element()
            }
            State::Gone => placeholder("The row was not in the table then.", cx).into_any_element(),
            State::Unknown => placeholder("How the row was then is not known: it was replaced or emptied in a way the database does not report.", cx).into_any_element(),
        };
        let can = chosen.restore;
        let same = selected > 0 && *now == chosen.state;
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .gap(px(8.))
            .child(head)
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .items_start()
                    .gap(px(12.))
                    .child(v_flex().id("versions").w(px(if self.demo { 270. } else { 360. })).h_full().flex_shrink_0().overflow_y_scroll().border_1().border_color(p.border).rounded(px(4.)).children(list))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .gap(px(8.))
                            .child(v_flex().id("version-cells").flex_1().min_h(px(0.)).overflow_y_scroll().border_1().border_color(p.border).rounded(px(4.)).child(detail))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("restore")
                                            .label("Restore this version")
                                            .icon(icon(IconName::Undo2, 12., p.selection_text))
                                            .primary()
                                            .small()
                                            .loading(self.busy)
                                            .disabled(can.is_none() || same || read_only || self.busy)
                                            .on_click(cx.listener(move |v, _, window, cx| {
                                                if let Some(id) = can {
                                                    v.restore(id, seen, window, cx);
                                                }
                                            })),
                                    )
                                    .child(hint(
                                        if selected == 0 {
                                            "This is how the row is now."
                                        } else if can.is_none() {
                                            ""
                                        } else if same {
                                            "The row is like this now."
                                        } else if read_only {
                                            "Switch to Full access to restore."
                                        } else {
                                            "What is there now becomes a version too, so you can go back."
                                        },
                                        cx,
                                    )),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ChangeHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.kept.clone().filter(|_| matches!(self.view, View::Table)).map(|k| self.render_status(&k, cx));
        let body = match &self.view {
            View::Loading => placeholder(if self.note.is_some() { "" } else { "Reading..." }, cx).into_any_element(),
            View::Setup => self.render_setup(cx),
            View::Table => self.render_table(cx),
            View::Row { key, name, versions, selected } => {
                let (key, name, versions, selected) = (key.clone(), name.clone(), versions.clone(), *selected);
                self.render_row(&key, &name, versions.as_deref(), selected, cx)
            }
        };
        v_flex().w_full().h(px(HEIGHT)).gap(px(10.)).children(self.note.as_ref().map(|n| outcome(n, cx).flex_shrink_0())).children(status).child(body)
    }
}

// ---- the demo -------------------------------------------------------------------------

struct Shop {
    demo: Option<Arc<Demo>>,
    history: Option<Entity<ChangeHistory>>,
    rows: Vec<Vec<Value>>,
    error: Option<String>,
}

/// "How it works": a made-up shop, another program that changes it, and the
/// real change history next to it.
pub fn open_demo(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        cx.spawn_in(window, async move |this: WeakEntity<Shop>, cx| {
            let r = db(Demo::open()).await;
            let _ = this.update_in(cx, |v, window, cx| match r {
                Ok(d) => {
                    let d = Arc::new(d);
                    let shop = cx.entity().downgrade();
                    let changed: Changed = Rc::new(move |window, cx| {
                        let shop = shop.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = shop.update(cx, |s, cx| s.read(window, cx));
                        });
                    });
                    v.history = Some(cx.new(|cx| ChangeHistory::new(d.quarry.clone(), d.table.clone(), None, changed, true, window, cx)));
                    v.demo = Some(d);
                    v.read(window, cx);
                }
                Err(e) => {
                    v.error = Some(format!("{e:#}"));
                    cx.notify();
                }
            });
        })
        .detach();
        Shop { demo: None, history: None, rows: vec![], error: None }
    });
    window.open_dialog(cx, move |dialog, _, _| dialog.title("How change history works").w(px(1040.)).child(view.clone()).on_ok(|_, _, _| false));
}

impl Shop {
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.act(None, window, cx);
    }

    /// Runs a statement as the other program does, and shows the shop again.
    fn act(&mut self, sql: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.demo.clone() else { return };
        let wrote = sql.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                if let Some(sql) = sql {
                    d.other.driver().execute(&sql).await?;
                }
                Ok(d.other.driver().execute("SELECT id, name, price, stock FROM products ORDER BY id").await?.rows)
            })
            .await;
            let _ = this.update_in(cx, |v, window, cx| {
                match r {
                    Ok(rows) => (v.rows, v.error) = (rows, None),
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                if wrote && let Some(h) = &v.history {
                    h.update(cx, |h, cx| {
                        h.note = None;
                        h.load(window, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Shop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let step = |n: &'static str, text: &'static str| {
            h_flex()
                .items_start()
                .gap(px(8.))
                .text_size(UI_TEXT)
                .child(div().size(px(18.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(9.)).bg(p.accent).text_color(white()).text_size(px(10.)).child(n))
                .child(div().flex_1().min_w(px(0.)).child(text))
        };
        let shop = v_flex()
            .w(px(310.))
            .h_full()
            .flex_shrink_0()
            .gap(px(12.))
            .child(step("1", "Change a price or delete a product here. This side is another program with a connection of its own, not Quarry."))
            .child(step("2", "The change shows up on the right at once: the database keeps the old version by itself, even with Quarry closed."))
            .child(step("3", "Click a change, pick an earlier version and restore it. Only the last 5 versions of each product are kept, so older ones go."))
            .child(section("ANOTHER PROGRAM: THE SHOP", cx))
            .child(
                v_flex()
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(6.))
                    .when(self.rows.is_empty(), |d| d.child(div().p(px(10.)).text_size(UI_TEXT).text_color(p.secondary_text).child("No products left. Bring them back on the right.")))
                    .children(self.rows.iter().enumerate().map(|(i, r)| {
                        let id = r[0].display();
                        let act = |label: &'static str, key: &'static str, sql: String, cx: &mut Context<Self>| {
                            Button::new((key, i)).label(label).xsmall().outline().on_click(cx.listener(move |s, _, window, cx| s.act(Some(sql.clone()), window, cx)))
                        };
                        h_flex()
                            .h(px(36.))
                            .px(px(10.))
                            .gap(px(6.))
                            .border_b_1()
                            .border_color(p.border)
                            .text_size(UI_TEXT)
                            .child(div().flex_1().min_w(px(0.)).truncate().child(r[1].display()))
                            .child(div().w(px(44.)).font_family(p.mono).child(r[2].display()))
                            .child(act("−10", "less", format!("UPDATE products SET price = price - 10 WHERE id = {id}"), cx))
                            .child(act("+10", "add", format!("UPDATE products SET price = price + 10 WHERE id = {id}"), cx))
                            .child(act("Delete", "delete", format!("DELETE FROM products WHERE id = {id}"), cx))
                    })),
            )
            .child(
                Button::new("oops")
                    .label("Oops: set every price to 0")
                    .small()
                    .outline()
                    .disabled(self.rows.is_empty())
                    .on_click(cx.listener(|s, _, window, cx| s.act(Some("UPDATE products SET price = 0".into()), window, cx))),
            )
            .child(hint("An UPDATE without its WHERE. On the right, all of it can be put back in one go.", cx))
            .children(self.error.clone().map(|e| div().text_size(UI_TEXT).text_color(p.danger).child(e)));
        h_flex()
            .w_full()
            .h(px(HEIGHT))
            .items_start()
            .gap(px(18.))
            .child(shop)
            .child(div().w(px(1.)).h_full().flex_shrink_0().bg(p.separator))
            .child(div().flex_1().min_w(px(0.)).h_full().children(self.history.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        cells.iter().map(|(c, v)| (c.to_string(), v.map(Into::into))).collect()
    }

    #[::core::prelude::v1::test]
    fn changes_in_one_line() {
        let (a, b) = (row(&[("id", Some("1")), ("price", Some("250")), ("note", None)]), row(&[("id", Some("1")), ("price", Some("300")), ("note", Some("x\ny"))]));
        assert_eq!(summary(Some(&a), &State::Row(b), &[]), "price 250 → 300, note NULL → x y");
        assert_eq!(summary(Some(&a), &State::Gone, &["id".into()]), "250, NULL");
        assert_eq!(short(&Some("x".repeat(60))).chars().count(), 28);
    }

    #[::core::prelude::v1::test]
    fn who_made_it() {
        let w = Who { user: Some("shop".into()), app: Some("api".into()), address: None, app_user: Some("priya".into()) };
        assert_eq!(who(&w), "priya as shop with api");
        assert_eq!(who(&Who::default()), "");
    }
}
