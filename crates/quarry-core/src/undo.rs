//! Undo for changes that are already saved. While rows are saved from the
//! grid (or by an AI tool's row edits), the session keeps what they held
//! before and after, in memory only. Undoing checks that nobody has changed
//! those rows since, then puts the old values back in one transaction.

use std::collections::HashSet;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Local};

use crate::changes::{ColumnValues, KeyKind, RowChange, order_changes};
use crate::schema::{TableRef, TableStructure};
use crate::session::Session;
use crate::sql::Dialect;
use crate::value::Value;

/// Saves remembered for one session.
const KEEP: usize = 50;
/// Rows one save may hold and still be undone.
const MAX_ROWS: usize = 1000;
/// Bytes of old and new values one save may hold.
const MAX_BYTES: usize = 32 << 20;
/// Rows read in one query while capturing.
const CHUNK: usize = 50;

/// What one save did to one row, with what the row held.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// `key` finds the row now; `before` and `after` are the changed columns.
    /// Those not in `own` the server changed along with them (a trigger, a
    /// "last updated" time), so a later value there is no conflict.
    Updated { key: ColumnValues, own: Vec<String>, before: ColumnValues, after: ColumnValues },
    Inserted { key: ColumnValues, row: ColumnValues },
    Deleted { key: ColumnValues, row: ColumnValues },
}

#[derive(Clone, Debug, PartialEq)]
pub enum UndoState {
    /// Can be undone, if its rows have not changed since.
    Ready,
    /// Cannot be undone, and why.
    Impossible(String),
    Undone,
}

/// One change this session saved, newest first in [`Session::saved_changes`].
#[derive(Clone, Debug)]
pub struct SavedChange {
    pub id: u64,
    pub at: DateTime<Local>,
    pub database: String,
    /// The table, for row edits.
    pub table: Option<TableRef>,
    /// "2 rows changed, 1 deleted", or the start of a statement.
    pub what: String,
    pub state: UndoState,
    steps: Vec<Step>,
}

#[derive(Default)]
pub(crate) struct UndoLog {
    next: u64,
    entries: Vec<SavedChange>,
}

impl UndoLog {
    pub fn newest(&self) -> u64 {
        self.next
    }

    /// Drops what came after `id`: it was rolled back.
    pub fn forget_after(&mut self, id: u64) {
        self.entries.retain(|e| e.id <= id);
    }

    fn push(&mut self, database: String, table: Option<TableRef>, what: String, state: UndoState, steps: Vec<Step>) {
        self.next += 1;
        self.entries.insert(0, SavedChange { id: self.next, at: Local::now(), database, table, what, state, steps });
        self.entries.truncate(KEEP);
    }
}

/// What rows held before a save, or why they could not be read.
pub(crate) struct Before {
    structure: TableStructure,
    /// Per change: the whole row an update or delete is about.
    rows: Vec<Option<ColumnValues>>,
}

/// Same cell, for finding out whether someone else changed it.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Float(x), Value::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        _ => a == b,
    }
}

fn get<'a>(row: &'a ColumnValues, column: &str) -> Option<&'a Value> {
    row.iter().find(|(c, _)| c == column).map(|(_, v)| v)
}

fn size(row: &ColumnValues) -> usize {
    row.iter()
        .map(|(_, v)| match v {
            Value::Text(t) => t.len(),
            Value::Bytes(b) => b.len(),
            _ => 8,
        })
        .sum()
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// "2 rows changed, 1 added".
fn summary(changes: &[RowChange]) -> String {
    let count = |f: fn(&RowChange) -> bool| changes.iter().filter(|c| f(c)).count();
    let parts = [
        (count(|c| matches!(c, RowChange::Update { .. })), "changed"),
        (count(|c| matches!(c, RowChange::Insert { .. })), "added"),
        (count(|c| matches!(c, RowChange::Delete { .. })), "deleted"),
    ];
    let mut out: Vec<String> = Vec::new();
    for (n, verb) in parts.into_iter().filter(|(n, _)| *n > 0) {
        out.push(if out.is_empty() { format!("{} {verb}", plural(n, "row")) } else { format!("{n} {verb}") });
    }
    out.join(", ")
}

impl Dialect {
    /// INSERTs that put `rows` in exactly as they are, automatic numbers
    /// included. Columns the server computes are left to it.
    pub fn insert_exact(self, s: &TableStructure, rows: &[ColumnValues]) -> Vec<String> {
        use crate::model::DriverKind::{Postgres, SqlServer};
        let identity = s.columns.iter().any(|c| c.extra.as_deref() == Some("identity"));
        let table = self.table(&s.table);
        let mut out: Vec<String> = Vec::new();
        for row in rows {
            let kept: Vec<&(String, Value)> = row.iter().filter(|(c, _)| s.column(c).is_none_or(|c| !c.is_generated())).collect();
            // CockroachDB takes explicit values without the clause.
            let overriding = if identity && self.0.base() == Postgres && self.0 != crate::model::DriverKind::CockroachDb { " OVERRIDING SYSTEM VALUE" } else { "" };
            out.push(format!(
                "INSERT INTO {table} ({}){overriding} VALUES ({});",
                kept.iter().map(|(c, _)| self.quote_ident(c)).collect::<Vec<_>>().join(", "),
                kept.iter().map(|(_, v)| self.literal(v)).collect::<Vec<_>>().join(", ")
            ));
        }
        if identity && self.base() == SqlServer && !out.is_empty() {
            out.insert(0, format!("SET IDENTITY_INSERT {table} ON;"));
            out.push(format!("SET IDENTITY_INSERT {table} OFF;"));
        }
        out
    }
}

impl Session {
    /// What this session saved, newest first, with whether each can be undone.
    /// Kept in memory only: closing the connection forgets it.
    pub fn saved_changes(&self) -> Vec<SavedChange> {
        self.undo.lock().unwrap().entries.clone()
    }

    /// Notes a change that cannot be undone, so the list does not hide it.
    pub(crate) fn note_change(&self, what: &str, why: &str) {
        let mut text: String = what.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.chars().count() > 120 {
            text = text.chars().take(120).collect::<String>() + "…";
        }
        self.undo.lock().unwrap().push(self.database(), None, text, UndoState::Impossible(why.into()), vec![]);
    }

    /// Whole rows by key, in the order of `keys`; `None` where there is none.
    async fn rows_by_key(&self, table: &TableRef, keys: &[&ColumnValues]) -> Result<Vec<Option<ColumnValues>>> {
        let d = self.dialect();
        let mut out: Vec<Option<ColumnValues>> = vec![None; keys.len()];
        // Matched by the key's text: an AI tool may give "5" for 5.
        let text = |k: &ColumnValues| k.iter().map(|(_, v)| v.display()).collect::<Vec<_>>();
        let named = |r: &crate::query::QueryResult, row: &[Value]| -> ColumnValues {
            r.columns.iter().map(|c| c.name.clone()).zip(row.iter().cloned()).collect()
        };
        for (at, chunk) in keys.chunks(CHUNK).enumerate() {
            let any = chunk.iter().map(|k| format!("({})", d.where_key(k))).collect::<Vec<_>>().join(" OR ");
            let r = self.driver().execute(&format!("SELECT * FROM {} WHERE {any}", d.table(table))).await?;
            let rows: Vec<ColumnValues> = r.rows.iter().map(|row| named(&r, row)).collect();
            for (i, key) in chunk.iter().enumerate() {
                let want = text(key);
                let found = rows.iter().find(|row| {
                    key.iter().zip(&want).all(|((c, _), t)| get(row, c).is_some_and(|v| v.display() == *t))
                });
                out[at * CHUNK + i] = match found {
                    Some(row) => Some(row.clone()),
                    // Same row, other spelling ("1.0" for 1, other case): ask for it alone.
                    None if chunk.len() > 1 || !rows.is_empty() => {
                        let r = self.driver().execute(&format!("SELECT * FROM {} WHERE {}", d.table(table), d.where_key(key))).await?;
                        r.rows.first().map(|row| named(&r, row))
                    }
                    None => None,
                };
            }
        }
        Ok(out)
    }

    /// Reads what a save is about to change. `Err` says why undo is off.
    pub(crate) async fn before_changes(&self, table: &TableRef, changes: &[RowChange], key: KeyKind) -> Result<Before, String> {
        if !self.kind().is_relational() {
            return Err(format!("Undo works on SQL databases; {} changes cannot be undone yet.", self.kind().label()));
        }
        if key != KeyKind::PrimaryKey {
            return Err("The table has no primary key, so its rows cannot be found again for sure.".into());
        }
        if changes.len() > MAX_ROWS {
            return Err(format!("More than {MAX_ROWS} rows were saved at once."));
        }
        let unreadable = |e: anyhow::Error| format!("The old values could not be read: {e:#}");
        let structure = self.structure(table).await.map_err(unreadable)?;
        if structure.primary_key().is_empty() {
            return Err("The table has no primary key, so its rows cannot be found again for sure.".into());
        }
        let (at, keys): (Vec<usize>, Vec<&ColumnValues>) = changes
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                RowChange::Update { key, .. } | RowChange::Delete { key } => Some((i, key)),
                RowChange::Insert { .. } => None,
            })
            .unzip();
        let mut rows = vec![None; changes.len()];
        for (i, row) in at.into_iter().zip(self.rows_by_key(table, &keys).await.map_err(unreadable)?) {
            rows[i] = row;
        }
        if rows.iter().flatten().map(size).sum::<usize>() > MAX_BYTES {
            return Err("The old values are too large to keep in memory.".into());
        }
        Ok(Before { structure, rows })
    }

    /// Statements of a save, each with the column whose generated value an
    /// INSERT must report.
    pub(crate) fn keyed_statements(&self, table: &TableRef, changes: &[RowChange], key: KeyKind, before: Option<&Before>) -> (Vec<usize>, Vec<(String, Option<String>)>) {
        let order = order_changes(changes);
        let statements = order
            .iter()
            .map(|&i| {
                let sql = self.dialect().change_sql(table, &changes[i], key);
                let missing = match (&changes[i], before) {
                    (RowChange::Insert { values }, Some(b)) => {
                        let pk = b.structure.primary_key();
                        let mut missing = pk.into_iter().filter(|k| get(values, k).is_none_or(Value::is_null));
                        // Two generated parts could not be told apart.
                        missing.next().filter(|_| missing.next().is_none())
                    }
                    _ => None,
                };
                (sql, missing)
            })
            .collect();
        (order, statements)
    }

    /// Records a finished save. `keys` are the generated values, in the order
    /// the statements ran.
    pub(crate) async fn record_changes(&self, table: &TableRef, changes: &[RowChange], before: Result<Before, String>, order: &[usize], keys: Vec<Option<Value>>) {
        let result = match before {
            Err(why) => Err(why),
            Ok(b) => self.steps(table, changes, &b, order, keys).await.map_err(|e| format!("{e:#}")),
        };
        let (state, steps) = match result {
            Ok(steps) => (UndoState::Ready, steps),
            Err(why) => (UndoState::Impossible(why), vec![]),
        };
        self.undo.lock().unwrap().push(self.database(), Some(table.clone()), summary(changes), state, steps);
    }

    async fn steps(&self, table: &TableRef, changes: &[RowChange], before: &Before, order: &[usize], keys: Vec<Option<Value>>) -> Result<Vec<Step>> {
        let pk = before.structure.primary_key();
        let mut generated: Vec<Option<Value>> = vec![None; changes.len()];
        for (&i, k) in order.iter().zip(keys) {
            generated[i] = k;
        }
        // Where each updated or added row is now.
        let mut now: Vec<(usize, ColumnValues)> = Vec::new();
        for (i, c) in changes.iter().enumerate() {
            let find = |k: &String| -> Option<Value> {
                match c {
                    RowChange::Update { values, .. } => get(values, k).or_else(|| before.rows[i].as_ref().and_then(|r| get(r, k))).cloned(),
                    RowChange::Insert { values } => get(values, k).filter(|v| !v.is_null()).cloned().or_else(|| generated[i].clone()),
                    RowChange::Delete { .. } => None,
                }
            };
            if matches!(c, RowChange::Delete { .. }) || (matches!(c, RowChange::Update { .. }) && before.rows[i].is_none()) {
                continue;
            }
            let key: Option<ColumnValues> = pk.iter().map(|k| find(k).map(|v| (k.clone(), v))).collect();
            let key = key.ok_or_else(|| anyhow!("The database did not report the new row's key, so it cannot be found again."))?;
            now.push((i, key));
        }
        let rows = self.rows_by_key(table, &now.iter().map(|(_, k)| k).collect::<Vec<_>>()).await?;
        let mut after: Vec<Option<(ColumnValues, ColumnValues)>> = vec![None; changes.len()];
        for ((i, key), row) in now.into_iter().zip(rows) {
            after[i] = row.map(|r| (key, r));
        }
        let key_of = |row: &ColumnValues| -> ColumnValues { pk.iter().filter_map(|k| get(row, k).map(|v| (k.clone(), v.clone()))).collect() };
        let mut steps = Vec::new();
        let mut deleted: HashSet<Vec<String>> = HashSet::new();
        for (i, c) in changes.iter().enumerate() {
            match (c, &before.rows[i], after[i].take()) {
                (RowChange::Delete { .. }, Some(row), _) => {
                    let key = key_of(row);
                    if deleted.insert(key.iter().map(|(_, v)| v.display()).collect()) {
                        steps.push(Step::Deleted { key, row: row.clone() });
                    }
                }
                (RowChange::Update { values, .. }, Some(old), Some((_, new))) => {
                    // What the server really changed: a trigger or an ON
                    // UPDATE column counts too, computed columns do not.
                    let changed: Vec<&(String, Value)> = old
                        .iter()
                        .filter(|(c, v)| before.structure.column(c).is_none_or(|c| !c.is_generated()) && get(&new, c).is_some_and(|n| !same(v, n)))
                        .collect();
                    if changed.is_empty() {
                        continue;
                    }
                    steps.push(Step::Updated {
                        key: key_of(&new),
                        own: values.iter().map(|(c, _)| c.clone()).collect(),
                        before: changed.iter().map(|(c, v)| (c.clone(), v.clone())).collect(),
                        after: changed.iter().filter_map(|(c, _)| get(&new, c).map(|v| (c.clone(), v.clone()))).collect(),
                    });
                }
                (RowChange::Insert { .. }, _, Some((_, new))) => steps.push(Step::Inserted { key: key_of(&new), row: new }),
                _ => {}
            }
        }
        if steps.is_empty() {
            bail!("Nothing changed in the table.");
        }
        Ok(steps)
    }

    /// Undoes one saved change, if its rows are still as it left them. The
    /// undo is a saved change of its own, so it can be undone too.
    pub async fn undo(&self, id: u64) -> Result<()> {
        self.ensure_writable()?;
        let entry = self
            .saved_changes()
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| anyhow!("that change is no longer remembered"))?;
        match &entry.state {
            UndoState::Ready => {}
            UndoState::Undone => bail!("that change is already undone"),
            UndoState::Impossible(why) => bail!("{why}"),
        }
        let table = entry.table.clone().ok_or_else(|| anyhow!("that change has no table"))?;
        if entry.database != self.database() {
            bail!("switch to the database {} first; the change was made there", entry.database);
        }
        let structure = self.structure(&table).await?;
        let keys: Vec<&ColumnValues> = entry
            .steps
            .iter()
            .map(|s| match s {
                Step::Updated { key, .. } | Step::Inserted { key, .. } | Step::Deleted { key, .. } => key,
            })
            .collect();
        let current = self.rows_by_key(&table, &keys).await?;
        let name = |key: &ColumnValues| key.iter().map(|(c, v)| format!("{c} = {}", v.display())).collect::<Vec<_>>().join(", ");
        for (step, row) in entry.steps.iter().zip(&current) {
            match (step, row) {
                (Step::Deleted { .. }, None) => {}
                (Step::Deleted { key, .. }, Some(_)) => bail!("a row with {} exists again, so nothing was undone", name(key)),
                (Step::Updated { key, .. } | Step::Inserted { key, .. }, None) => bail!("the row with {} is gone, so nothing was undone", name(key)),
                (Step::Updated { key, after, .. } | Step::Inserted { key, row: after }, Some(row)) => {
                    let own = |c: &String| if let Step::Updated { own, .. } = step { own.contains(c) } else { true };
                    if let Some((c, _)) = after.iter().find(|(c, v)| own(c) && !get(row, c).is_some_and(|n| same(v, n))) {
                        bail!("{c} of the row with {} has changed since, so nothing was undone", name(key));
                    }
                }
            }
        }
        // Leave alone what the server has set again since.
        let steps: Vec<Step> = entry
            .steps
            .iter()
            .zip(&current)
            .map(|(step, row)| match (step, row) {
                (Step::Updated { key, own, before, after }, Some(row)) => {
                    let still = |c: &String| get(after, c).zip(get(row, c)).is_some_and(|(a, n)| same(a, n));
                    let keep = |v: &ColumnValues| v.iter().filter(|(c, _)| own.contains(c) || still(c)).cloned().collect();
                    Step::Updated { key: key.clone(), own: own.clone(), before: keep(before), after: keep(after) }
                }
                _ => step.clone(),
            })
            .collect();
        // Rows come back before others that may point to them, and added rows
        // go last.
        let d = self.dialect();
        let deleted: Vec<ColumnValues> = steps.iter().filter_map(|s| if let Step::Deleted { row, .. } = s { Some(row.clone()) } else { None }).collect();
        let mut statements = d.insert_exact(&structure, &deleted);
        for s in steps.iter().rev() {
            if let Step::Updated { key, before, .. } = s {
                statements.push(d.change_sql(&table, &RowChange::Update { key: key.clone(), values: before.clone() }, KeyKind::PrimaryKey));
            }
        }
        for s in steps.iter().rev() {
            if let Step::Inserted { key, .. } = s {
                statements.push(d.change_sql(&table, &RowChange::Delete { key: key.clone() }, KeyKind::PrimaryKey));
            }
        }
        for s in &statements {
            self.record_history(s);
        }
        if let Err(e) = self.batch(&statements).await {
            if statements.first().is_some_and(|s| s.starts_with("SET IDENTITY_INSERT")) {
                let _ = self.driver().execute(statements.last().unwrap()).await;
            }
            return Err(e);
        }

        // The way back: each step turned around, with the row as it is now.
        let mut back = Vec::new();
        let mut differs = None;
        let pk = structure.primary_key();
        let keys: Vec<ColumnValues> = steps
            .iter()
            .map(|s| match s {
                Step::Updated { key, before, .. } => pk.iter().filter_map(|k| get(before, k).or_else(|| get(key, k)).map(|v| (k.clone(), v.clone()))).collect(),
                Step::Inserted { key, .. } | Step::Deleted { key, .. } => key.clone(),
            })
            .collect();
        let rows = self.rows_by_key(&table, &keys.iter().collect::<Vec<_>>()).await.unwrap_or_else(|_| vec![None; keys.len()]);
        for ((step, key), row) in steps.iter().zip(keys).zip(rows) {
            let mut check = |want: &ColumnValues, row: &ColumnValues| {
                if differs.is_none() {
                    differs = want
                        .iter()
                        .find(|(c, v)| structure.column(c).is_none_or(|c| !c.is_generated()) && !get(row, c).is_some_and(|n| same(v, n)))
                        .map(|(c, _)| c.clone());
                }
            };
            match (step, row) {
                (Step::Updated { own, before, after, .. }, Some(row)) => {
                    check(before, &row);
                    back.push(Step::Updated { key, own: own.clone(), before: after.clone(), after: before.iter().filter_map(|(c, _)| get(&row, c).map(|v| (c.clone(), v.clone()))).collect() });
                }
                (Step::Deleted { row: want, .. }, Some(row)) => {
                    check(want, &row);
                    back.push(Step::Inserted { key, row });
                }
                (Step::Inserted { row, .. }, _) => back.push(Step::Deleted { key, row: row.clone() }),
                _ => {}
            }
        }
        {
            let mut log = self.undo.lock().unwrap();
            if let Some(e) = log.entries.iter_mut().find(|e| e.id == id) {
                e.state = UndoState::Undone;
                e.steps.clear();
            }
            log.push(entry.database, Some(table), format!("Undo of: {}", entry.what), UndoState::Ready, back);
        }
        if let Some(c) = differs {
            bail!("undone, but the database now holds a different value in {c} than before (a trigger or an automatic column). Check the row.");
        }
        Ok(())
    }
}
