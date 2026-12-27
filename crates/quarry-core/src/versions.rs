//! Change history: earlier versions of a table's rows, kept inside the
//! database itself, so changes made by any other program are in it too.
//!
//! Turned on for one table at a time. Triggers write what a row held before
//! each change to a table of Quarry's own, and drop the oldest versions past
//! the limit the user set. PostgreSQL keeps it in the schema `quarry_history`,
//! SQLite in two tables that start with `_quarry_history_`. Nothing else is
//! added, and turning it off takes it all out again.
//!
//! It is a history, not proof: whoever owns the database can change it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow, bail};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone as _, Utc};

use crate::changes::ColumnValues;
use crate::model::{ConnectionConfig, DriverKind};
use crate::schema::{TableRef, TableStructure};
use crate::session::Session;
use crate::value::Value;

/// PostgreSQL schema that holds it.
pub const SCHEMA: &str = "quarry_history";
/// What its SQLite tables and triggers start with.
pub const PREFIX: &str = "_quarry_history_";
/// Versions of each row kept unless the user picks another number.
pub const DEFAULT_KEEP: u32 = 50;
/// Rows put back in one go.
const MAX_SET: usize = 5000;

/// Whether a table is where Quarry keeps history, not the user's own.
pub fn is_own(t: &TableRef) -> bool {
    t.schema.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(SCHEMA)) || t.name.to_ascii_lowercase().starts_with(PREFIX)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Versions kept of each row; `None` keeps all of them.
    pub keep: Option<u32>,
    /// Columns whose values are not kept.
    pub left_out: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { keep: Some(DEFAULT_KEEP), left_out: vec![] }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Health {
    On,
    /// Turned off; what was kept is still there.
    Stopped,
    /// It should be on and is not, or not fully. Says why.
    Broken(String),
}

/// What is kept of one table.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub id: i64,
    pub settings: Settings,
    pub since: DateTime<Local>,
    pub health: Health,
    /// Versions of this table's rows.
    pub versions: u64,
    /// Bytes that all history in this database takes.
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Added,
    Changed,
    Deleted,
    /// The whole table was emptied with TRUNCATE.
    Emptied,
}

/// A row's values as text, `None` for NULL.
pub type Cells = Vec<(String, Option<String>)>;

/// Who made a change, as far as the database knows. A website that signs in
/// with one database user looks the same for everyone who uses it, unless it
/// says more with `SET LOCAL quarry.app_user = '…'`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Who {
    pub user: Option<String>,
    pub app: Option<String>,
    pub address: Option<String>,
    pub app_user: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Row(Cells),
    /// There was no such row.
    Gone,
    /// It was not kept.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: i64,
    pub at: DateTime<Local>,
    pub op: Op,
    pub who: Who,
    /// The same for changes made together: by one transaction, or on SQLite
    /// by one statement (or by a few of a kind within the same millisecond).
    pub set: String,
    /// The row, before the change. Opaque: how the engine keeps it.
    pub key: String,
    pub new_key: Option<String>,
    pub before: Option<Cells>,
}

/// A change with what it led to, for the list of a whole table.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub change: Change,
    pub after: State,
}

/// One state a row was in, newest first in [`Session::row_versions`].
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub state: State,
    /// What brought the row into this state; `None` for the oldest known one.
    pub by: Option<Change>,
    /// Hand to [`Session::restore_version`]. `None` for how the row is now,
    /// and where there is nothing to bring back.
    pub restore: Option<i64>,
}

/// What putting rows back did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Restored {
    pub changed: usize,
    pub added: usize,
    /// They already were as asked.
    pub same: usize,
    /// They changed again later, so they were left alone.
    pub skipped: usize,
    pub notes: Vec<String>,
}

impl Restored {
    pub fn text(&self) -> String {
        let rows = |n: usize| if n == 1 { "1 row".to_string() } else { format!("{n} rows") };
        let mut out = Vec::new();
        if self.changed > 0 {
            out.push(format!("{} set back.", rows(self.changed)));
        }
        if self.added > 0 {
            out.push(format!("{} brought back.", rows(self.added)));
        }
        if out.is_empty() {
            out.push(if self.same > 0 { "It already is like that.".into() } else { "Nothing was changed.".to_string() });
        }
        if self.skipped > 0 {
            out.push(format!("{} changed again later and stayed as {}.", rows(self.skipped), if self.skipped == 1 { "it is" } else { "they are" }));
        }
        out.extend(self.notes.iter().cloned());
        out.join(" ")
    }
}

/// Columns whose values differ between two states, in the order of `new`.
pub fn differing(old: &Cells, new: &Cells) -> Vec<String> {
    let mut out: Vec<String> = new.iter().filter(|(c, v)| old.iter().find(|(o, _)| o == c).is_none_or(|(_, o)| o != v)).map(|(c, _)| c.clone()).collect();
    out.extend(old.iter().filter(|(c, _)| !new.iter().any(|(n, _)| n == c)).map(|(c, _)| c.clone()));
    out
}

// ---- SQLite's own notation ------------------------------------------------------

/// One value as SQLite's `quote()` writes it. It keeps every value exactly,
/// with its type, and works in every version of SQLite a program may use.
#[derive(Clone, Debug, PartialEq)]
enum Lit {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Lit {
    fn sql(&self) -> String {
        match self {
            Lit::Null => "NULL".into(),
            Lit::Int(i) => i.to_string(),
            Lit::Real(f) if f.is_infinite() => if *f > 0. { "9e999" } else { "-9e999" }.into(),
            Lit::Real(f) => format!("{f:?}"),
            Lit::Text(t) => format!("'{}'", t.replace('\'', "''")),
            Lit::Blob(b) => format!("X'{}'", &crate::value::hex(b)[2..]),
        }
    }

    fn text(&self) -> Option<String> {
        match self {
            Lit::Null => None,
            Lit::Int(i) => Some(Value::Int(*i).display()),
            Lit::Real(f) => Some(Value::Float(*f).display()),
            Lit::Text(t) => Some(t.clone()),
            Lit::Blob(b) => Some(crate::value::hex(b)),
        }
    }
}

/// Reads a list of values that `quote()` wrote, with commas between them.
/// Nothing else is taken, since what comes out is used in statements.
fn literals(text: &str) -> Result<Vec<Lit>> {
    let bad = || anyhow!("a kept version cannot be read: {}", text.chars().take(80).collect::<String>());
    /// The text after an opening quote, and where it ends.
    fn quoted(s: &str) -> Option<(String, usize)> {
        let mut out = String::new();
        let mut chars = s.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c != '\'' {
                out.push(c);
            } else if chars.peek().is_some_and(|(_, n)| *n == '\'') {
                chars.next();
                out.push('\'');
            } else {
                return Some((out, i + 1));
            }
        }
        None
    }
    fn unescape(s: &str) -> Option<String> {
        let mut out = String::new();
        let mut rest = s;
        while let Some(at) = rest.find('\\') {
            out.push_str(&rest[..at]);
            let tail = &rest[at + 1..];
            let (hex, len) = match tail.as_bytes().first()? {
                b'\\' => {
                    out.push('\\');
                    rest = &tail[1..];
                    continue;
                }
                b'u' => (tail.get(1..5)?, 5),
                b'U' => (tail.get(1..9)?, 9),
                b'+' => (tail.get(1..7)?, 7),
                _ => (tail.get(..4)?, 4),
            };
            out.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
            rest = &tail[len..];
        }
        out.push_str(rest);
        Some(out)
    }
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let (lit, len) = if let Some(s) = rest.strip_prefix("NULL") {
            (Lit::Null, rest.len() - s.len())
        } else if let Some(s) = rest.strip_prefix('\'') {
            let (t, n) = quoted(s).ok_or_else(bad)?;
            (Lit::Text(t), n + 1)
        } else if let Some(s) = rest.strip_prefix("X'") {
            let (hex, n) = quoted(s).ok_or_else(bad)?;
            if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad());
            }
            let bytes = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect::<Result<_, _>>()?;
            (Lit::Blob(bytes), n + 2)
        } else if let Some(s) = rest.strip_prefix("unistr('") {
            // Text with control characters, since SQLite 3.50.
            let (t, n) = quoted(s).ok_or_else(bad)?;
            if !s[n..].starts_with(')') {
                return Err(bad());
            }
            (Lit::Text(unescape(&t).ok_or_else(bad)?), n + 9)
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            let n = &rest[..end];
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) {
                return Err(bad());
            }
            match n.parse::<i64>() {
                Ok(i) => (Lit::Int(i), end),
                Err(_) => (Lit::Real(n.parse().map_err(|_| bad())?), end),
            }
        };
        out.push(lit);
        rest = &rest[len..];
        match rest.strip_prefix(',') {
            Some(r) => rest = r,
            None if rest.is_empty() => return Ok(out),
            None => return Err(bad()),
        }
    }
}

/// A kept SQLite row: column name, value, column name, value, …
fn named_literals(text: &str) -> Result<Vec<(String, Lit)>> {
    let mut all = literals(text)?.into_iter();
    let mut out = Vec::new();
    while let Some(name) = all.next() {
        match (name, all.next()) {
            (Lit::Text(n), Some(v)) => out.push((n, v)),
            _ => bail!("a kept version cannot be read"),
        }
    }
    Ok(out)
}

fn cells_of(row: &[(String, Lit)]) -> Cells {
    row.iter().map(|(c, v)| (c.clone(), v.text())).collect()
}

// ---- what is read back ------------------------------------------------------------

fn moment(text: &str) -> Result<DateTime<Local>> {
    let t = text.trim_end_matches('Z');
    let naive = NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f").with_context(|| format!("not a time: {text}"))?;
    Ok(Utc.from_utc_datetime(&naive).with_timezone(&Local))
}

fn string(v: &Value) -> Option<String> {
    v.as_edit_text()
}

fn int(v: &Value) -> i64 {
    v.display().parse().unwrap_or_default()
}

fn names(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// `[["id","5"],["name",null]]`, which keeps the order of the columns.
fn pairs(json: &str) -> Result<Cells> {
    serde_json::from_str::<Vec<(String, Option<String>)>>(json).context("a kept version cannot be read")
}

/// A row kept in `$1` (JSON) as [`pairs`].
fn pg_pairs(json: &str) -> String {
    format!("(SELECT json_agg(json_build_array(e.key, e.value) ORDER BY e.ordinality) FROM json_each_text({json}) WITH ORDINALITY e)::text")
}

/// Which of `row`'s JSON columns hold JSON's own null: `to_json` would make it
/// the same as an empty column.
fn json_nulls(s: &TableStructure, d: crate::sql::Dialect, row: &str) -> String {
    let columns: Vec<String> = s
        .columns
        .iter()
        .filter(|c| matches!(c.data_type.as_str(), "json" | "jsonb"))
        .map(|c| format!("CASE WHEN {row}.{}::text = 'null' THEN {} END", d.quote_ident(&c.name), d.string_literal(&c.name)))
        .collect();
    if columns.is_empty() { "NULL".into() } else { format!("nullif(array_to_json(array_remove(ARRAY[{}], NULL))::text, '[]')", columns.join(", ")) }
}

fn with_nulls(mut cells: Cells, nulls: &Value) -> Cells {
    for name in nulls.as_edit_text().map(|n| names(&n)).unwrap_or_default() {
        if let Some((_, v)) = cells.iter_mut().find(|(c, _)| *c == name) {
            *v = Some("null".into());
        }
    }
    cells
}

const PG_AT: &str = "to_char(c.at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')";

impl Session {
    /// Why change history is not to be had here, if so.
    pub fn no_versions(&self) -> Option<String> {
        match self.kind() {
            DriverKind::Postgres | DriverKind::Sqlite => None,
            k => Some(format!("Change history works with PostgreSQL and SQLite so far, not with {}.", k.label())),
        }
    }

    fn versions_supported(&self) -> Result<()> {
        self.no_versions().map_or(Ok(()), |why| bail!("{why}"))
    }

    fn pg(&self) -> bool {
        self.kind() == DriverKind::Postgres
    }

    fn own(&self, name: &str) -> String {
        if self.pg() { format!("{SCHEMA}.{name}") } else { format!("\"{PREFIX}{name}\"") }
    }

    /// Runs a query of Quarry's own, which has no place in the user's history of statements.
    async fn quiet(&self, sql: &str) -> Result<Vec<Vec<Value>>> {
        Ok(self.driver().execute(sql).await?.rows)
    }

    async fn versions_exist(&self) -> Result<bool> {
        let sql = if self.pg() {
            format!(
                "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = '{SCHEMA}' AND c.relname IN ('tables', 'changes')"
            )
        } else {
            format!("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('{PREFIX}tables', '{PREFIX}changes')")
        };
        Ok(self.quiet(&sql).await?.first().is_some_and(|r| int(&r[0]) == 2))
    }

    /// The history's number that the table's triggers write to, and whether
    /// all of them are there and on.
    async fn armed(&self, table: &TableRef) -> Result<Option<(i64, bool)>> {
        let d = self.dialect();
        let (sql, want) = if self.pg() {
            (
                format!(
                    "SELECT p.proname::text, t.tgenabled::text FROM pg_trigger t JOIN pg_proc p ON p.oid = t.tgfoid JOIN pg_namespace n ON n.oid = p.pronamespace \
                     WHERE t.tgrelid = {}::regclass AND n.nspname = '{SCHEMA}' AND NOT t.tgisinternal",
                    d.string_literal(&d.table(table))
                ),
                2,
            )
        } else {
            (
                format!(
                    "SELECT name, 'O' FROM sqlite_master WHERE type = 'trigger' AND lower(tbl_name) = lower({}) AND substr(name, 1, {}) = '{PREFIX}'",
                    d.string_literal(&table.name),
                    PREFIX.len()
                ),
                3,
            )
        };
        let rows = self.quiet(&sql).await?;
        let id = |name: String| -> Option<i64> { name.trim_start_matches(PREFIX).trim_start_matches("keep_").split('_').next()?.parse().ok() };
        let Some(first) = rows.first().and_then(|r| id(string(&r[0])?)) else { return Ok(None) };
        let on = rows.len() >= want && rows.iter().all(|r| r[1].display() != "D");
        Ok(Some((first, on)))
    }

    /// What is kept of `table`; `None` when history was never on.
    pub async fn kept(&self, table: &TableRef) -> Result<Option<Kept>> {
        self.versions_supported()?;
        if !self.versions_exist().await? {
            return Ok(None);
        }
        let armed = self.armed(table).await?;
        let d = self.dialect();
        let which = match armed {
            Some((id, _)) => format!("id = {id}"),
            // Its triggers are gone: stopped, or the table was made anew.
            None if self.pg() => format!(
                "schema_name = {} AND table_name = {}",
                d.string_literal(table.schema.as_deref().unwrap_or("public")),
                d.string_literal(&table.name)
            ),
            None => format!("lower(table_name) = lower({})", d.string_literal(&table.name)),
        };
        let since = if self.pg() { PG_AT.replace("c.at", "since") } else { "since".into() };
        let sql = format!(
            "SELECT id, keep, left_out, key_columns, columns, {since}, stopped FROM {} WHERE {which} ORDER BY id DESC LIMIT 1",
            self.own("tables")
        );
        let rows = self.quiet(&sql).await.map_err(|e| {
            let text = format!("{e:#}");
            if text.contains("permission denied") {
                anyhow!("This database keeps change history, but the user you are signed in with may not read it. Sign in as the user who turned it on.")
            } else {
                e
            }
        })?;
        let Some(r) = rows.into_iter().next() else { return Ok(None) };
        let id = int(&r[0]);
        let settings = Settings { keep: string(&r[1]).and_then(|k| k.parse().ok()), left_out: names(&r[2].display()) };
        let (keys, columns) = (names(&r[3].display()), names(&r[4].display()));
        let stopped = matches!(r[6].display().as_str(), "1" | "t" | "true");
        let structure = self.structure(table).await?;
        let now: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();
        let missing: Vec<&String> = settings.left_out.iter().filter(|c| !now.contains(c)).collect();
        let health = match armed {
            None if stopped => Health::Stopped,
            None => Health::Broken("The table was made anew since, by a migration for example, and lost its triggers. Changes are not kept.".into()),
            Some((_, false)) => Health::Broken("Its triggers were switched off or removed in part, so not every change is kept.".into()),
            Some(_) if keys != structure.primary_key() => Health::Broken("The primary key is another one now, so changes are not kept.".into()),
            Some(_) if !missing.is_empty() => {
                Health::Broken(format!("The column {} was to be left out and is gone or has another name now, so its values may be kept.", missing[0]))
            }
            Some(_) if !self.pg() && columns != now => Health::Broken("The table's columns changed, so newer ones are not kept.".into()),
            Some(_) => Health::On,
        };
        let size = if self.pg() {
            format!("pg_total_relation_size('{SCHEMA}.changes')")
        } else {
            format!("(SELECT coalesce(sum(length(before) + length(\"key\") + 40), 0) FROM {})", self.own("changes"))
        };
        let r2 = self.quiet(&format!("SELECT count(*), {size} FROM {} WHERE table_id = {id} AND op <> 'T'", self.own("changes"))).await?;
        let (versions, bytes) = r2.first().map(|r| (int(&r[0]) as u64, int(&r[1]) as u64)).unwrap_or_default();
        Ok(Some(Kept { id, settings, since: moment(&r[5].display())?, health, versions, bytes }))
    }

    /// The statements that turn history on, or apply new settings. They show
    /// everything that is added to the database.
    pub async fn turn_on_sql(&self, table: &TableRef, settings: &Settings) -> Result<Vec<String>> {
        self.versions_supported()?;
        if is_own(table) {
            bail!("this is where Quarry keeps the history itself");
        }
        if settings.keep == Some(0) {
            bail!("keep at least one version, or turn history off");
        }
        let structure = self.structure(table).await?;
        let keys = structure.primary_key();
        if keys.is_empty() {
            bail!("{} has no primary key. Without one, a row cannot be told from another, so its history cannot be kept", table.name);
        }
        if let Some(k) = settings.left_out.iter().find(|c| keys.contains(c)) {
            bail!("{k} is part of the primary key, so it cannot be left out");
        }
        let id = match self.kept(table).await? {
            Some(k) => k.id,
            None if self.versions_exist().await? => {
                self.quiet(&format!("SELECT coalesce(max(id), 0) + 1 FROM {}", self.own("tables"))).await?.first().map_or(1, |r| int(&r[0]))
            }
            None => 1,
        };
        Ok(if self.pg() { self.pg_on(id, table, &structure, &keys, settings) } else { self.lite_on(id, table, &structure, &keys, settings) })
    }

    fn pg_on(&self, id: i64, table: &TableRef, s: &TableStructure, keys: &[String], settings: &Settings) -> Vec<String> {
        let d = self.dialect();
        let q = |t: &str| d.string_literal(t);
        let t = d.table(table);
        let json = |v: &[String]| q(&serde_json::to_string(v).unwrap_or_default());
        let key = |row: &str| format!("jsonb_build_array({})", keys.iter().map(|k| format!("{row}.{}", d.quote_ident(k))).collect::<Vec<_>>().join(", "));
        let keep = settings.keep.map_or("NULL".into(), |k| k.to_string());
        let out: String = settings.left_out.iter().map(|c| format!(" - {}", q(c))).collect();
        // Rows that are the same after the change are no version.
        let (same, before) = match out.is_empty() {
            true => ("NOT (OLD *<> NEW)".to_string(), "to_json(OLD)".to_string()),
            false => (format!("(to_jsonb(OLD){out}) = (to_jsonb(NEW){out})"), format!("(to_jsonb(OLD){out})::json")),
        };
        let trim = settings.keep.map_or(String::new(), |k| {
            format!(
                "\n  DELETE FROM {SCHEMA}.changes WHERE table_id = {id} AND key = k AND id <= \
                 (SELECT c.id FROM {SCHEMA}.changes c WHERE c.table_id = {id} AND c.key = k ORDER BY c.id DESC OFFSET {k} LIMIT 1);"
            )
        });
        let columns: Vec<String> = s.columns.iter().map(|c| c.name.clone()).collect();
        let mut sql = vec![
            // Do not hold up everyone else while a long transaction keeps the table.
            "SET LOCAL lock_timeout = '5s'".to_string(),
            format!("CREATE SCHEMA IF NOT EXISTS {SCHEMA}"),
            format!(
                "CREATE TABLE IF NOT EXISTS {SCHEMA}.tables (\n  id int PRIMARY KEY, schema_name text NOT NULL, table_name text NOT NULL,\n  key_columns text NOT NULL, columns text NOT NULL, left_out text NOT NULL, keep int,\n  since timestamptz NOT NULL DEFAULT now(), stopped boolean NOT NULL DEFAULT false\n)"
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {SCHEMA}.changes (\n  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, table_id int NOT NULL,\n  key jsonb, new_key jsonb, op text NOT NULL, at timestamptz NOT NULL DEFAULT clock_timestamp(),\n  tx bigint NOT NULL DEFAULT txid_current(), db_user text, app text, address text, app_user text, before json, json_nulls text\n)"
            ),
            format!("CREATE INDEX IF NOT EXISTS changes_key ON {SCHEMA}.changes (table_id, key, id)"),
            format!("CREATE INDEX IF NOT EXISTS changes_new_key ON {SCHEMA}.changes (table_id, new_key) WHERE new_key IS NOT NULL"),
            format!(
                "INSERT INTO {SCHEMA}.tables (id, schema_name, table_name, key_columns, columns, left_out, keep)\nVALUES ({id}, {}, {}, {}, {}, {}, {keep})\n\
                 ON CONFLICT (id) DO UPDATE SET schema_name = excluded.schema_name, table_name = excluded.table_name, key_columns = excluded.key_columns,\n  \
                 columns = excluded.columns, left_out = excluded.left_out, keep = excluded.keep, stopped = false",
                q(table.schema.as_deref().unwrap_or("public")),
                q(&table.name),
                json(keys),
                json(&columns),
                json(&settings.left_out)
            ),
            format!(
                "CREATE OR REPLACE FUNCTION {SCHEMA}.keep_{id}() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $quarry$\n\
DECLARE k jsonb; n jsonb;\n\
BEGIN\n  \
  IF TG_OP = 'TRUNCATE' THEN\n    \
    INSERT INTO {SCHEMA}.changes (table_id, op, db_user, app, address, app_user)\n    \
    VALUES ({id}, 'T', session_user, current_setting('application_name', true), host(inet_client_addr()), nullif(current_setting('quarry.app_user', true), ''));\n    \
    RETURN NULL;\n  \
  END IF;\n  \
  IF TG_OP = 'UPDATE' THEN\n    \
    IF {same} THEN RETURN NULL; END IF;\n    \
    n := {new_key};\n  \
  END IF;\n  \
  IF TG_OP = 'INSERT' THEN k := {new_key}; ELSE k := {old_key}; END IF;\n  \
  INSERT INTO {SCHEMA}.changes (table_id, key, new_key, op, db_user, app, address, app_user, before, json_nulls)\n  \
  VALUES ({id}, k, nullif(n, k), left(TG_OP, 1), session_user, current_setting('application_name', true), host(inet_client_addr()),\n    \
    nullif(current_setting('quarry.app_user', true), ''), CASE WHEN TG_OP <> 'INSERT' THEN {before} END,\n    \
    CASE WHEN TG_OP <> 'INSERT' THEN {nulls} END);{trim}\n  \
  RETURN NULL;\n\
EXCEPTION WHEN OTHERS THEN\n  \
  -- The change itself goes through, whatever is wrong with the history.\n  \
  RAISE WARNING 'Quarry did not keep a version of %: %', TG_TABLE_NAME, SQLERRM;\n  \
  RETURN NULL;\n\
END $quarry$",
                new_key = key("NEW"),
                old_key = key("OLD"),
                nulls = json_nulls(s, d, "OLD"),
            ),
            format!("REVOKE ALL ON FUNCTION {SCHEMA}.keep_{id}() FROM PUBLIC"),
            format!("DROP TRIGGER IF EXISTS quarry_history ON {t}"),
            format!("DROP TRIGGER IF EXISTS quarry_history_truncate ON {t}"),
            format!("CREATE TRIGGER quarry_history AFTER INSERT OR UPDATE OR DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION {SCHEMA}.keep_{id}()"),
            format!("CREATE TRIGGER quarry_history_truncate AFTER TRUNCATE ON {t} FOR EACH STATEMENT EXECUTE FUNCTION {SCHEMA}.keep_{id}()"),
        ];
        sql.extend(self.trim_sql(id, settings.keep));
        sql
    }

    fn lite_on(&self, id: i64, table: &TableRef, s: &TableStructure, keys: &[String], settings: &Settings) -> Vec<String> {
        let d = self.dialect();
        let q = |t: &str| d.string_literal(t);
        let t = d.table(table);
        let json = |v: &[String]| q(&serde_json::to_string(v).unwrap_or_default());
        let (tables, changes) = (self.own("tables"), self.own("changes"));
        let all: Vec<String> = s.columns.iter().map(|c| c.name.clone()).collect();
        let kept: Vec<&String> = all.iter().filter(|c| !settings.left_out.contains(c)).collect();
        let key = |row: &str| keys.iter().map(|k| format!("quote({row}.{})", d.quote_ident(k))).collect::<Vec<_>>().join(" || ',' || ");
        let row = kept.iter().map(|c| format!("{} || quote(OLD.{})", q(&format!("{},", q(c))), d.quote_ident(c))).collect::<Vec<_>>().join(" || ',' ||\n    ");
        let differs = kept.iter().map(|c| format!("OLD.{0} IS NOT NEW.{0} COLLATE BINARY", d.quote_ident(c))).collect::<Vec<_>>().join(" OR ");
        let trim = |row: &str| {
            settings.keep.map_or(String::new(), |k| {
                format!(
                    "\n  DELETE FROM {changes} WHERE table_id = {id} AND \"key\" = {key} AND id <= \
                     (SELECT id FROM {changes} WHERE table_id = {id} AND \"key\" = {key} ORDER BY id DESC LIMIT 1 OFFSET {k});",
                    key = key(row)
                )
            })
        };
        const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
        // SQLite has no number for a statement. Its clock stands still during one,
        // though, and one statement changes a row once and in one way.
        // Two of the same kind within a millisecond, on other rows, count as one.
        let part_of = |op: &str, key: &str| {
            format!(
                "coalesce(\n    (SELECT l.part_of FROM {changes} l WHERE l.id = (SELECT max(id) FROM {changes} WHERE table_id = {id}) AND l.op = '{op}' AND l.at = {NOW}\n      \
                 AND NOT EXISTS (SELECT 1 FROM {changes} e WHERE e.table_id = {id} AND e.\"key\" = {key} AND e.id >= l.part_of)),\n    \
                 (SELECT coalesce(max(id), 0) + 1 FROM {changes}))"
            )
        };
        let trigger = |what: &str| format!("{PREFIX}{id}_{what}");
        let mut sql = vec![
            format!(
                "CREATE TABLE IF NOT EXISTS {tables} (\n  id INTEGER PRIMARY KEY, table_name TEXT NOT NULL, key_columns TEXT NOT NULL, columns TEXT NOT NULL,\n  left_out TEXT NOT NULL, keep INTEGER, since TEXT NOT NULL, stopped INTEGER NOT NULL DEFAULT 0\n)"
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS {changes} (\n  id INTEGER PRIMARY KEY AUTOINCREMENT, table_id INTEGER NOT NULL, \"key\" TEXT, new_key TEXT,\n  op TEXT NOT NULL, at TEXT NOT NULL, part_of INTEGER NOT NULL, before TEXT\n)"
            ),
            format!("CREATE INDEX IF NOT EXISTS \"{PREFIX}key\" ON {changes} (table_id, \"key\", id)"),
            format!("CREATE INDEX IF NOT EXISTS \"{PREFIX}table\" ON {changes} (table_id)"),
            format!("CREATE INDEX IF NOT EXISTS \"{PREFIX}new_key\" ON {changes} (table_id, new_key) WHERE new_key IS NOT NULL"),
            format!(
                "INSERT INTO {tables} (id, table_name, key_columns, columns, left_out, keep, since)\nVALUES ({id}, {}, {}, {}, {}, {}, {NOW})\n\
                 ON CONFLICT (id) DO UPDATE SET table_name = excluded.table_name, key_columns = excluded.key_columns, columns = excluded.columns,\n  \
                 left_out = excluded.left_out, keep = excluded.keep, stopped = 0",
                q(&table.name),
                json(keys),
                json(&all),
                json(&settings.left_out),
                settings.keep.map_or("NULL".into(), |k| k.to_string())
            ),
        ];
        sql.extend(["insert", "update", "delete"].map(|w| format!("DROP TRIGGER IF EXISTS \"{}\"", trigger(w))));
        sql.push(format!(
            "CREATE TRIGGER \"{}\" AFTER INSERT ON {t}\nBEGIN\n  INSERT INTO {changes} (table_id, \"key\", op, at, part_of) VALUES ({id}, {new}, 'I', {NOW},\n    {});{}\nEND",
            trigger("insert"),
            part_of("I", &key("NEW")),
            trim("NEW"),
            new = key("NEW")
        ));
        sql.push(format!(
            "CREATE TRIGGER \"{}\" AFTER UPDATE ON {t} WHEN {differs}\nBEGIN\n  INSERT INTO {changes} (table_id, \"key\", new_key, op, at, part_of, before)\n  VALUES ({id}, {old}, nullif({new}, {old}), 'U', {NOW},\n    {},\n    {row});{}\nEND",
            trigger("update"),
            part_of("U", &key("OLD")),
            trim("OLD"),
            old = key("OLD"),
            new = key("NEW"),
        ));
        sql.push(format!(
            "CREATE TRIGGER \"{}\" AFTER DELETE ON {t}\nBEGIN\n  INSERT INTO {changes} (table_id, \"key\", op, at, part_of, before)\n  VALUES ({id}, {old}, 'D', {NOW},\n    {},\n    {row});{}\nEND",
            trigger("delete"),
            part_of("D", &key("OLD")),
            trim("OLD"),
            old = key("OLD")
        ));
        sql.extend(self.trim_sql(id, settings.keep));
        sql
    }

    /// Drops what a new, lower limit has no room for.
    fn trim_sql(&self, id: i64, keep: Option<u32>) -> Option<String> {
        let changes = self.own("changes");
        keep.map(|k| {
            format!(
                "DELETE FROM {changes} WHERE table_id = {id} AND id IN (\n  SELECT id FROM (SELECT id, row_number() OVER (PARTITION BY \"key\" ORDER BY id DESC) AS n FROM {changes}\n    WHERE table_id = {id} AND op <> 'T') AS v WHERE n > {k})"
            )
        })
    }

    async fn run_own(&self, statements: &[String], what: String) -> Result<()> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        self.driver().execute_batch(statements).await?;
        self.record_history(&format!("-- {what}\n{};", statements.join(";\n")));
        self.note_change(&what, "Change it back in the table's change history.");
        Ok(())
    }

    /// Starts keeping `table`'s versions, or applies new settings.
    pub async fn turn_on(&self, table: &TableRef, settings: &Settings) -> Result<()> {
        self.ensure_writable()?;
        let sql = self.turn_on_sql(table, settings).await?;
        self.run_own(&sql, format!("Change history on for {}", table.qualified())).await.map_err(|e| {
            let text = format!("{e:#}");
            if text.contains("lock timeout") {
                anyhow!("{} is in use by a transaction that has been open for a while, so nothing was changed. Try again when it has ended.", table.name)
            } else if text.contains("must be owner") || text.contains("permission denied") {
                anyhow!("The user you are signed in with may not do this ({text}). It takes the owner of the table, with the right to create a schema in this database.")
            } else {
                e
            }
        })
    }

    /// The statements that stop it, and with `erase` delete what was kept.
    pub async fn turn_off_sql(&self, table: &TableRef, erase: bool) -> Result<Vec<String>> {
        let kept = self.kept(table).await?.ok_or_else(|| anyhow!("{} has no change history", table.name))?;
        let (id, t) = (kept.id, self.dialect().table(table));
        let (tables, changes) = (self.own("tables"), self.own("changes"));
        let mut sql = if self.pg() {
            vec![
                "SET LOCAL lock_timeout = '5s'".to_string(),
                format!("DROP TRIGGER IF EXISTS quarry_history ON {t}"),
                format!("DROP TRIGGER IF EXISTS quarry_history_truncate ON {t}"),
                format!("DROP FUNCTION IF EXISTS {SCHEMA}.keep_{id}()"),
            ]
        } else {
            ["insert", "update", "delete"].map(|w| format!("DROP TRIGGER IF EXISTS \"{PREFIX}{id}_{w}\"")).to_vec()
        };
        if !erase {
            sql.push(format!("UPDATE {tables} SET stopped = {} WHERE id = {id}", if self.pg() { "true" } else { "1" }));
            return Ok(sql);
        }
        let others = self.quiet(&format!("SELECT count(*) FROM {tables} WHERE id <> {id}")).await?.first().map_or(0, |r| int(&r[0]));
        if others > 0 {
            sql.push(format!("DELETE FROM {changes} WHERE table_id = {id}"));
            sql.push(format!("DELETE FROM {tables} WHERE id = {id}"));
        } else {
            // The last one: nothing of Quarry's stays behind.
            sql.push(format!("DROP TABLE {changes}"));
            sql.push(format!("DROP TABLE {tables}"));
            if self.pg() {
                sql.push(format!("DROP SCHEMA {SCHEMA}"));
            }
        }
        Ok(sql)
    }

    pub async fn turn_off(&self, table: &TableRef, erase: bool) -> Result<()> {
        self.ensure_writable()?;
        let sql = self.turn_off_sql(table, erase).await?;
        let what = if erase { "Change history off and deleted for" } else { "Change history off for" };
        self.run_own(&sql, format!("{what} {}", table.qualified())).await
    }

    // ---- reading ---------------------------------------------------------------

    fn change_columns(&self) -> String {
        if self.pg() {
            format!(
                "c.id, {PG_AT}, c.op, c.key::text, c.new_key::text, c.tx::text, c.db_user, c.app, c.address, c.app_user, {}, c.json_nulls",
                pg_pairs("c.before")
            )
        } else {
            "c.id, c.at, c.op, c.\"key\", c.new_key, c.part_of, NULL, NULL, NULL, NULL, c.before, NULL".into()
        }
    }

    fn change(&self, r: &[Value]) -> Result<Change> {
        let before = match string(&r[10]) {
            None => None,
            Some(b) if self.pg() => Some(with_nulls(pairs(&b)?, &r[11])),
            Some(b) => Some(cells_of(&named_literals(&b)?)),
        };
        let filled = |v: &Value| string(v).filter(|s| !s.is_empty());
        Ok(Change {
            id: int(&r[0]),
            at: moment(&r[1].display())?,
            op: match r[2].display().as_str() {
                "I" => Op::Added,
                "U" => Op::Changed,
                "D" => Op::Deleted,
                _ => Op::Emptied,
            },
            key: string(&r[3]).unwrap_or_default(),
            new_key: string(&r[4]),
            set: r[5].display(),
            who: Who { user: filled(&r[6]), app: filled(&r[7]), address: filled(&r[8]), app_user: filled(&r[9]) },
            before,
        })
    }

    async fn changes_where(&self, id: i64, rest: &str) -> Result<Vec<Change>> {
        let sql = format!("SELECT {} FROM {} c WHERE c.table_id = {id} AND {rest}", self.change_columns(), self.own("changes"));
        self.quiet(&sql).await?.iter().map(|r| self.change(r)).collect()
    }

    fn key_literal(&self, key: &str) -> String {
        let s = self.dialect().string_literal(key);
        if self.pg() { format!("{s}::jsonb") } else { s }
    }

    /// FROM and WHERE that find the row with a kept key as it is now.
    fn at_key(&self, table: &TableRef, keys: &[String], key: &str) -> Result<(String, String)> {
        let d = self.dialect();
        if self.pg() {
            let object = keys.iter().enumerate().map(|(i, k)| format!("{}, {}->{i}", d.string_literal(k), self.key_literal(key))).collect::<Vec<_>>().join(", ");
            return Ok((
                format!("json_populate_record(NULL::{}, json_build_object({object})) k", d.table(table)),
                keys.iter().map(|k| format!("now.{0} = k.{0}", d.quote_ident(k))).collect::<Vec<_>>().join(" AND "),
            ));
        }
        let values = literals(key)?;
        if values.len() != keys.len() {
            bail!("the primary key was another one then, so the row cannot be found");
        }
        Ok((String::new(), keys.iter().zip(&values).map(|(k, v)| format!("now.{} IS {}", d.quote_ident(k), v.sql())).collect::<Vec<_>>().join(" AND ")))
    }

    /// Rows as they are now, by kept key.
    async fn rows_now(&self, table: &TableRef, keys: &[String], wanted: &HashSet<String>) -> Result<HashMap<String, Cells>> {
        let d = self.dialect();
        let mut out = HashMap::new();
        let structure = self.structure(table).await?;
        for key in wanted {
            let (from, on) = self.at_key(table, keys, key)?;
            if self.pg() {
                let sql = format!("SELECT {}, {} FROM {} AS now, {from} WHERE {on}", pg_pairs("to_json(now)"), json_nulls(&structure, d, "now"), d.table(table));
                if let Some(r) = self.quiet(&sql).await?.first() {
                    out.insert(key.clone(), with_nulls(pairs(&r[0].display())?, &r[1]));
                }
            } else {
                let columns = &structure.columns;
                let list = columns.iter().map(|c| format!("quote(now.{})", d.quote_ident(&c.name))).collect::<Vec<_>>().join(", ");
                if let Some(r) = self.quiet(&format!("SELECT {list} FROM {} AS now WHERE {on}", d.table(table))).await?.first() {
                    let row = columns.iter().zip(r).map(|(c, v)| Ok((c.name.clone(), literals(&v.display())?.remove(0).text()))).collect::<Result<_>>()?;
                    out.insert(key.clone(), row);
                }
            }
        }
        Ok(out)
    }

    async fn on(&self, table: &TableRef) -> Result<(Kept, TableStructure)> {
        let kept = self.kept(table).await?.ok_or_else(|| anyhow!("{} has no change history", table.name))?;
        Ok((kept, self.structure(table).await?))
    }

    /// How history names a row that is in the table now; `key` as the grid
    /// has it. `None` when there is no such row.
    pub async fn version_key(&self, table: &TableRef, key: &ColumnValues) -> Result<Option<String>> {
        let d = self.dialect();
        let keys = self.structure(table).await?.primary_key();
        let part = |k: &String| if self.pg() { d.quote_ident(k) } else { format!("quote({})", d.quote_ident(k)) };
        let parts = keys.iter().map(part).collect::<Vec<_>>();
        let expr = if self.pg() { format!("jsonb_build_array({})::text", parts.join(", ")) } else { parts.join(" || ',' || ") };
        Ok(self.quiet(&format!("SELECT {expr} FROM {} WHERE {}", d.table(table), d.where_key(key))).await?.first().and_then(|r| string(&r[0])))
    }

    /// "id = 5", for people.
    pub fn key_text(&self, keys: &[String], key: &str) -> String {
        let values: Vec<String> = if self.pg() {
            serde_json::from_str::<Vec<serde_json::Value>>(key).unwrap_or_default().iter().map(|v| v.as_str().map_or_else(|| v.to_string(), Into::into)).collect()
        } else {
            literals(key).unwrap_or_default().iter().map(|l| l.text().unwrap_or("NULL".into())).collect()
        };
        keys.iter().zip(values).map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", ")
    }

    /// Everything that happened to one row, newest first, also under keys it had before.
    async fn row_changes(&self, id: i64, key: &str) -> Result<Vec<Change>> {
        let mut out: Vec<Change> = Vec::new();
        let (mut key, mut bound) = (key.to_string(), i64::MAX);
        loop {
            let k = self.key_literal(&key);
            let found = self.changes_where(id, &format!("c.id < {bound} AND (c.\"key\" = {k} OR c.new_key = {k} OR c.op = 'T') ORDER BY c.id DESC")).await?;
            // It got this key from another one: what is older is about a different row.
            match found.iter().position(|c| c.new_key.as_deref() == Some(key.as_str())) {
                Some(at) => {
                    (key, bound) = (found[at].key.clone(), found[at].id);
                    out.extend(found.into_iter().take(at + 1));
                }
                None => {
                    out.extend(found);
                    return Ok(out);
                }
            }
        }
    }

    /// The states a row was in, newest first; the first one is how it is now.
    pub async fn row_versions(&self, table: &TableRef, key: &str) -> Result<Vec<Version>> {
        let (kept, structure) = self.on(table).await?;
        let keys = structure.primary_key();
        let changes = self.row_changes(kept.id, key).await?;
        let now = self.rows_now(table, &keys, &HashSet::from([key.to_string()])).await?.remove(key);
        let mut out = vec![Version { state: now.map_or(State::Gone, State::Row), by: None, restore: None }];
        let older: Vec<Option<Op>> = changes.iter().skip(1).map(|c| Some(c.op)).chain([None]).collect();
        for (c, older) in changes.into_iter().zip(older) {
            // What the row held before this change is the next older state.
            let state = match (&c.before, c.op) {
                (Some(b), _) => State::Row(b.clone()),
                // Added while it was there: SQLite's INSERT OR REPLACE, which
                // takes the old row away without telling the triggers.
                (None, Op::Added) if matches!(older, Some(Op::Added | Op::Changed)) => State::Unknown,
                (None, Op::Added) => State::Gone,
                (None, _) => State::Unknown,
            };
            let restore = matches!(state, State::Row(_)).then_some(c.id);
            out.last_mut().unwrap().by = Some(c);
            out.push(Version { state, by: None, restore });
        }
        Ok(out)
    }

    /// The changes of a whole table, newest first: `limit` of them before the
    /// change `before`, all or of one kind.
    pub async fn table_changes(&self, table: &TableRef, before: Option<i64>, only: Option<Op>, limit: u32) -> Result<Vec<Event>> {
        let (kept, structure) = self.on(table).await?;
        let op = only.map_or(String::new(), |o| {
            let letter = match o {
                Op::Added => "I",
                Op::Changed => "U",
                Op::Deleted => "D",
                Op::Emptied => "T",
            };
            format!(" AND c.op = '{letter}'")
        });
        let changes = self.changes_where(kept.id, &format!("c.id < {}{op} ORDER BY c.id DESC LIMIT {limit}", before.unwrap_or(i64::MAX))).await?;
        // What came of a change is what the row held before its next one.
        let ids = changes.iter().filter(|c| matches!(c.op, Op::Added | Op::Changed)).map(|c| c.id.to_string()).collect::<Vec<_>>().join(", ");
        let mut next: HashMap<i64, State> = HashMap::new();
        if !ids.is_empty() {
            let (own, held) = (self.own("changes"), if self.pg() { pg_pairs("n.before") } else { "n.before".into() });
            let sql = format!(
                "SELECT c.id, {held}, {} FROM {own} c JOIN {own} n ON n.table_id = c.table_id AND n.id = \
                 (SELECT min(m.id) FROM {own} m WHERE m.table_id = c.table_id AND m.\"key\" = coalesce(c.new_key, c.\"key\") AND m.id > c.id) WHERE c.id IN ({ids})",
                if self.pg() { "n.json_nulls" } else { "NULL" }
            );
            for r in self.quiet(&sql).await? {
                let state = match string(&r[1]) {
                    None => State::Unknown,
                    Some(b) if self.pg() => State::Row(with_nulls(pairs(&b)?, &r[2])),
                    Some(b) => State::Row(cells_of(&named_literals(&b)?)),
                };
                next.insert(int(&r[0]), state);
            }
        }
        let key_now = |c: &Change| c.new_key.clone().unwrap_or_else(|| c.key.clone());
        let wanted: HashSet<String> = changes.iter().filter(|c| matches!(c.op, Op::Added | Op::Changed) && !next.contains_key(&c.id)).map(key_now).collect();
        let now = self.rows_now(table, &structure.primary_key(), &wanted).await?;
        Ok(changes
            .into_iter()
            .map(|c| {
                let after = match c.op {
                    Op::Deleted | Op::Emptied => State::Gone,
                    _ => next.remove(&c.id).or_else(|| now.get(&key_now(&c)).cloned().map(State::Row)).unwrap_or(State::Unknown),
                };
                Event { change: c, after }
            })
            .collect())
    }

    // ---- putting back ------------------------------------------------------------

    /// Puts a row back as it was in one version. `seen` is the newest change
    /// the user was looking at: if there is a newer one by now, it refuses.
    /// The row's present state becomes a version too, so this can be taken back.
    pub async fn restore_version(&self, table: &TableRef, change: i64, seen: Option<i64>) -> Result<Restored> {
        self.ensure_writable()?;
        let (kept, _) = self.on(table).await?;
        let c = self.changes_where(kept.id, &format!("c.id = {change}")).await?.pop().ok_or_else(|| anyhow!("that version is no longer kept"))?;
        if let Some(seen) = seen {
            if self.latest(kept.id, &c).await?.0 > seen {
                bail!("The row was changed again just now, so nothing was put back. Pick a version once more.");
            }
        }
        self.put_back(table, vec![c]).await
    }

    /// Puts back every row of `table` that one transaction (on SQLite, one
    /// statement) changed or deleted, given any change of it. Rows it added
    /// stay, and so do rows that changed again since.
    pub async fn restore_set(&self, table: &TableRef, change: i64) -> Result<Restored> {
        self.ensure_writable()?;
        let (kept, _) = self.on(table).await?;
        let c = self.changes_where(kept.id, &format!("c.id = {change}")).await?.pop().ok_or_else(|| anyhow!("that change is no longer kept"))?;
        let all = self.changes_where(kept.id, &format!("{} AND c.op IN ('U', 'D') ORDER BY c.id LIMIT {}", self.same_set(&c), MAX_SET + 1)).await?;
        if all.len() > MAX_SET {
            bail!("more than {MAX_SET} rows were changed together. That is too many to put back from here; restore a backup, or run a statement on {}", self.own("changes"));
        }
        // A row it changed twice goes back to before the first time.
        let mut first: Vec<Change> = Vec::new();
        let mut last: HashMap<String, (usize, i64)> = HashMap::new();
        for c in all {
            let now = c.new_key.clone().unwrap_or_else(|| c.key.clone());
            let at = match last.remove(&c.key) {
                Some((at, _)) => at,
                None => {
                    first.push(c.clone());
                    first.len() - 1
                }
            };
            last.insert(now, (at, c.id));
        }
        let mut skipped = 0;
        let mut go: Vec<(usize, Change)> = Vec::new();
        let newest = self.newest(kept.id, last.keys()).await?;
        for (key, (at, id)) in last {
            if newest.get(&key).copied().unwrap_or(id) > id {
                skipped += 1;
            } else {
                go.push((at, first[at].clone()));
            }
        }
        go.sort_by_key(|(at, _)| *at);
        let mut done = if go.is_empty() { Restored::default() } else { self.put_back(table, go.into_iter().map(|(_, c)| c).collect()).await? };
        done.skipped = skipped;
        Ok(done)
    }

    fn same_set(&self, c: &Change) -> String {
        let set = self.dialect().string_literal(&c.set);
        if self.pg() {
            // Numbers of transactions start over when a database is moved.
            format!("c.tx = {set}::bigint AND c.at BETWEEN {0}::timestamptz - interval '1 day' AND {0}::timestamptz + interval '1 day'", self.dialect().string_literal(&c.at.to_rfc3339()))
        } else {
            format!("c.part_of = {}", c.set.parse::<i64>().unwrap_or(-1))
        }
    }

    /// How many rows of this table were changed or deleted together with it.
    pub async fn set_size(&self, table: &TableRef, change: &Change) -> Result<u64> {
        let (kept, _) = self.on(table).await?;
        let sql = format!("SELECT count(DISTINCT c.\"key\") FROM {} c WHERE c.table_id = {} AND c.op IN ('U', 'D') AND {}", self.own("changes"), kept.id, self.same_set(change));
        Ok(self.quiet(&sql).await?.first().map_or(0, |r| int(&r[0]) as u64))
    }

    async fn newest(&self, id: i64, keys: impl Iterator<Item = &String>) -> Result<HashMap<String, i64>> {
        let mut out = HashMap::new();
        let keys: Vec<&String> = keys.collect();
        for some in keys.chunks(500) {
            let list = some.iter().map(|k| self.key_literal(k)).collect::<Vec<_>>().join(", ");
            let key = if self.pg() { "c.key::text" } else { "c.\"key\"" };
            for r in self.quiet(&format!("SELECT {key}, max(c.id) FROM {} c WHERE c.table_id = {id} AND c.\"key\" IN ({list}) GROUP BY c.\"key\"", self.own("changes"))).await? {
                out.insert(r[0].display(), int(&r[1]));
            }
        }
        Ok(out)
    }

    /// The newest change of the row that `c` is about, and the key it has now.
    async fn latest(&self, id: i64, c: &Change) -> Result<(i64, String)> {
        let (mut last, mut key) = (c.id, c.new_key.clone().unwrap_or_else(|| c.key.clone()));
        loop {
            let k = self.key_literal(&key);
            let later = self.changes_where(id, &format!("c.id > {last} AND c.\"key\" = {k} ORDER BY c.id")).await?;
            match later.iter().find(|c| c.new_key.is_some()) {
                Some(moved) => (last, key) = (moved.id, moved.new_key.clone().unwrap()),
                None => return Ok((later.last().map_or(last, |c| c.id), key)),
            }
        }
    }

    async fn put_back(&self, table: &TableRef, wanted: Vec<Change>) -> Result<Restored> {
        let (kept, structure) = self.on(table).await?;
        let d = self.dialect();
        let (t, keys) = (d.table(table), structure.primary_key());
        let mut done = Restored::default();
        let mut statements = Vec::new();
        let (mut lost, mut empty): (Vec<String>, Vec<String>) = (vec![], vec![]);
        let add = |list: &mut Vec<String>, c: &String| {
            if !list.contains(c) {
                list.push(c.clone());
            }
        };
        for c in wanted {
            let Some(before) = &c.before else { bail!("that version has no values to bring back") };
            let (_, key) = self.latest(kept.id, &c).await?;
            let now = self.rows_now(table, &keys, &HashSet::from([key.clone()])).await?.remove(&key);
            // Columns that are gone by now cannot take their value back.
            let mut columns: Vec<&String> = Vec::new();
            for (name, value) in before {
                match structure.column(name) {
                    Some(col) if col.is_generated() => {}
                    Some(_) => columns.push(name),
                    None if value.is_some() => add(&mut lost, name),
                    None => {}
                }
            }
            for col in structure.columns.iter().filter(|c| !c.is_generated() && !before.iter().any(|(b, _)| *b == c.name)) {
                add(&mut empty, &col.name);
            }
            // SQLite's values come from Quarry, PostgreSQL reads them itself.
            let raw: HashMap<String, Lit> = if self.pg() {
                HashMap::new()
            } else {
                let r = self.quiet(&format!("SELECT before FROM {} WHERE id = {}", self.own("changes"), c.id)).await?;
                named_literals(&r.first().ok_or_else(|| anyhow!("that version is no longer kept"))?[0].display())?.into_iter().collect()
            };
            let json = |n: &String| structure.column(n).is_some_and(|c| matches!(c.data_type.as_str(), "json" | "jsonb"));
            let value = |n: &String| match json(n) && before.iter().any(|(b, v)| b == n && v.as_deref() == Some("null")) {
                true => "'null'".to_string(),
                false => format!("r.{}", d.quote_ident(n)),
            };
            let source = format!("{SCHEMA}.changes c, json_populate_record(NULL::{t}, c.before) r");
            match now {
                Some(now) => {
                    let differ: Vec<&&String> = columns
                        .iter()
                        .filter(|n| {
                            let cell = |row: &Cells| row.iter().find(|(c, _)| c == **n).map(|(_, v)| v.clone());
                            cell(&now) != cell(before)
                        })
                        .collect();
                    if differ.is_empty() {
                        done.same += 1;
                        continue;
                    }
                    done.changed += 1;
                    let (from, on) = self.at_key(table, &keys, &key)?;
                    statements.push(if self.pg() {
                        let set = differ.iter().map(|c| format!("{} = {}", d.quote_ident(c), value(c))).collect::<Vec<_>>().join(", ");
                        format!("UPDATE {t} AS now SET {set} FROM {source}, {from} WHERE c.id = {} AND {on}", c.id)
                    } else {
                        let set = differ.iter().map(|c| format!("{} = {}", d.quote_ident(c), raw[**c].sql())).collect::<Vec<_>>().join(", ");
                        format!("UPDATE {t} AS now SET {set} WHERE {on}")
                    });
                }
                None => {
                    done.added += 1;
                    let list = columns.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ");
                    statements.push(if self.pg() {
                        let identity = structure.columns.iter().any(|c| c.extra.as_deref() == Some("identity"));
                        let overriding = if identity { " OVERRIDING SYSTEM VALUE" } else { "" };
                        let values = columns.iter().map(|c| value(c)).collect::<Vec<_>>().join(", ");
                        format!("INSERT INTO {t} ({list}){overriding} SELECT {values} FROM {source} WHERE c.id = {}", c.id)
                    } else {
                        format!("INSERT INTO {t} ({list}) VALUES ({})", columns.iter().map(|c| raw[*c].sql()).collect::<Vec<_>>().join(", "))
                    });
                }
            }
        }
        if !lost.is_empty() {
            done.notes.push(format!("{} had a value then, and the table has no such column now (it may have another name).", lost.join(", ")));
        }
        if !empty.is_empty() && done.added > 0 {
            done.notes.push(format!("{} was not kept, so it is empty or has its default.", empty.join(", ")));
        }
        if !statements.is_empty() {
            for s in &statements {
                self.record_history(&format!("{s};"));
            }
            self.batch(&statements).await.map_err(|e| {
                let text = format!("{e:#}").to_lowercase();
                if text.contains("foreign key") {
                    e.context("A row it points to is missing. Bring that one back first")
                } else {
                    e
                }
            })?;
            self.note_change(&format!("Put back from the change history of {}: {}", table.qualified(), done.text()), "Go back to any version in the change history.");
        }
        Ok(done)
    }

    /// Deletes every version kept of one row, for data that has to go for good.
    /// The row itself stays as it is.
    pub async fn forget_row(&self, table: &TableRef, key: &str) -> Result<usize> {
        self.ensure_writable()?;
        let (kept, _) = self.on(table).await?;
        let ids: Vec<String> = self.row_changes(kept.id, key).await?.iter().filter(|c| c.op != Op::Emptied).map(|c| c.id.to_string()).collect();
        if !ids.is_empty() {
            let sql = format!("DELETE FROM {} WHERE id IN ({})", self.own("changes"), ids.join(", "));
            self.batch(std::slice::from_ref(&sql)).await?;
            self.record_history(&format!("{sql};"));
            self.note_change(&format!("Deleted the change history of one row of {}", table.qualified()), "Deleted versions cannot be brought back.");
        }
        Ok(ids.len())
    }
}

/// A small shop to try change history on, in a database of its own, open
/// twice: once as Quarry would have it, once as some other program would.
pub struct Demo {
    pub quarry: Arc<Session>,
    pub other: Arc<Session>,
    pub table: TableRef,
}

/// How the name of a demo's file starts, in the folder for temporary files.
const DEMO: &str = "quarry-history-demo-";

impl Demo {
    pub async fn open() -> Result<Demo> {
        clear_old_demos();
        let path = std::env::temp_dir().join(format!("{DEMO}{}.db", uuid::Uuid::new_v4()));
        let mut config = ConnectionConfig::new(DriverKind::Sqlite);
        config.name = "Demo shop".into();
        config.file_path = path.to_string_lossy().into_owned();
        let quarry = Session::connect(config.clone()).await?;
        quarry.set_read_only(false).await?;
        let table = TableRef::new(None, "products");
        quarry
            .driver()
            .execute_batch(&[
                "CREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price INTEGER NOT NULL, stock INTEGER NOT NULL)".into(),
                "INSERT INTO products VALUES (1, 'Coffee', 250, 40), (2, 'Tea', 120, 85), (3, 'Mug', 399, 12)".into(),
            ])
            .await?;
        quarry.driver().execute_batch(&quarry.turn_on_sql(&table, &Settings { keep: Some(5), left_out: vec![] }).await?).await?;
        let other = Session::connect(config).await?;
        other.set_read_only(false).await?;
        Ok(Demo { quarry, other, table })
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let path = self.quarry.config.file_path.clone();
        // Windows deletes no file that is open, and the connections close after this.
        if std::fs::remove_file(&path).is_err() {
            std::thread::spawn(move || {
                for _ in 0..100 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if std::fs::remove_file(&path).is_ok() || !std::path::Path::new(&path).exists() {
                        break;
                    }
                }
            });
        }
    }
}

/// Removes the demos of a Quarry that was closed in the middle of one.
fn clear_old_demos() {
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for f in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let old = f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > day));
        if old && name.starts_with(DEMO) && name.ends_with(".db") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_are_read_exactly() {
        let all = literals(r"NULL,5,-7,1.5,-9.0e+999,'it''s, ok',X'00FF','',unistr('a\u000ab\\c')").unwrap();
        assert_eq!(all, vec![
            Lit::Null,
            Lit::Int(5),
            Lit::Int(-7),
            Lit::Real(1.5),
            Lit::Real(f64::NEG_INFINITY),
            Lit::Text("it's, ok".into()),
            Lit::Blob(vec![0, 255]),
            Lit::Text(String::new()),
            Lit::Text("a\nb\\c".into()),
        ]);
        // A whole number in a REAL column stays one.
        assert_eq!(literals("2.0").unwrap()[0].sql(), "2.0");
        assert_eq!(Lit::Text("it's".into()).sql(), "'it''s'");
    }

    #[test]
    fn nothing_but_literals_is_taken() {
        for bad in ["", "1,", "(SELECT 1)", "'a' || 'b'", "1; DROP TABLE t", "'open", "X'0'", "X'zz'", "random()", "unistr('a'"] {
            assert!(literals(bad).is_err(), "{bad}");
        }
        assert!(named_literals("'a',1,'b'").is_err());
    }

    #[test]
    fn own_tables() {
        assert!(is_own(&TableRef::new(Some("quarry_history"), "changes")));
        assert!(is_own(&TableRef::new(None, "_quarry_history_changes")));
        assert!(!is_own(&TableRef::new(Some("public"), "changes")));
    }
}
