//! Copying tables from one database to another, of the same engine or not.
//! [`plan`] reads both sides and says what would be made and what is lost on
//! the way; [`run`] does it. The source is only read. Each table's rows go in
//! as one transaction, so a table is copied whole or not at all.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Serialize;

use crate::model::DriverKind;
use crate::schema::{ColumnInfo, ForeignKeyInfo, TableRef, TableStructure};
use crate::session::Session;
use crate::sql::Dialect;
use crate::types::{self, Generic};
use crate::value::Value;

/// Rows read and written at once.
const BATCH: u32 = 500;
/// Text one INSERT may hold: servers limit the size of a statement.
const MAX_STATEMENT: usize = 4 << 20;
/// Rows of a table without a key, which must be read in one go.
const MAX_KEYLESS: u64 = 200_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IfExists {
    /// Leave the target's table alone and say so.
    #[default]
    Skip,
    /// Add the rows to it.
    Append,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Schema for the new tables, on engines that have them.
    pub target_schema: Option<String>,
    pub if_exists: IfExists,
    /// Copy rows too, not only the tables' structure.
    pub rows: bool,
}

#[derive(Clone, Debug)]
pub struct CopyColumn {
    pub name: String,
    /// Its name in the target.
    pub target: String,
    pub generic: Generic,
    pub nullable: bool,
}

/// One table's copy, as [`plan`] worked it out.
#[derive(Clone, Debug)]
pub struct TableCopy {
    pub source: TableRef,
    pub target: TableRef,
    /// Whether the target has it already.
    pub exists: bool,
    /// Why it will not be copied.
    pub blocked: Option<String>,
    /// CREATE TABLE and what must come before the rows.
    pub create: Vec<String>,
    /// Indexes, made after the rows.
    pub indexes: Vec<String>,
    pub foreign_keys: Vec<String>,
    /// Sets the automatic number past the copied rows.
    pub after_rows: Vec<String>,
    pub columns: Vec<CopyColumn>,
    /// Columns rows are read in the order of.
    pub key: Vec<String>,
    /// The target numbers rows itself, so explicit numbers need permission.
    pub(crate) identity: bool,
    pub rows: u64,
    /// What will differ from the source.
    pub notes: Vec<String>,
    parents: Vec<TableRef>,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Parents before the tables that refer to them.
    pub tables: Vec<TableCopy>,
    /// Types the target needs first (PostgreSQL enums).
    pub types: Vec<String>,
}

impl Plan {
    /// Everything that would run on the target besides the rows, to read
    /// before starting.
    pub fn sql(&self) -> String {
        let live: Vec<&TableCopy> = self.tables.iter().filter(|t| t.blocked.is_none()).collect();
        let mut out: Vec<String> = self.types.clone();
        for t in &live {
            out.extend(t.create.iter().cloned());
        }
        for t in &live {
            out.extend(t.indexes.iter().cloned());
        }
        for t in &live {
            out.extend(t.foreign_keys.iter().cloned());
        }
        out.join("\n\n")
    }

    pub fn total_rows(&self) -> u64 {
        self.tables.iter().filter(|t| t.blocked.is_none()).map(|t| t.rows).sum()
    }
}

/// Where a running copy is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub table: String,
    /// Rows of this table so far, and in all.
    pub done: u64,
    pub total: u64,
    /// Tables finished, and in all.
    pub tables_done: usize,
    pub tables: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TableResult {
    pub table: String,
    pub copied: u64,
    /// Rows the source had, and the target has now.
    pub source_rows: u64,
    pub target_rows: u64,
    pub error: Option<String>,
    pub skipped: Option<String>,
    /// Indexes and foreign keys that could not be made, values that became
    /// NULL, and the plan's own notes.
    pub warnings: Vec<String>,
}

impl TableResult {
    /// Copied, with as many rows in the target as were sent.
    pub fn complete(&self) -> bool {
        self.error.is_none() && self.skipped.is_none() && self.target_rows == self.source_rows
    }
}

/// A default value's meaning, apart from its spelling.
enum DefaultValue {
    Null,
    Now,
    NewUuid,
    Literal(Value),
    Expression(String),
}

fn unquote(s: &str) -> Option<String> {
    let s = s.strip_prefix(['N', 'n', 'E', 'e']).filter(|r| r.starts_with('\'')).unwrap_or(s);
    let inner = s.strip_prefix('\'')?.strip_suffix('\'')?;
    // One literal, not two joined by an operator.
    let plain = inner.replace("''", "");
    (!plain.contains('\'')).then(|| inner.replace("''", "'"))
}

fn read_default(kind: DriverKind, c: &ColumnInfo) -> Option<DefaultValue> {
    let raw = c.default.as_deref()?.trim();
    let mut text = raw.to_string();
    // SQL Server and SQLite may wrap a value in parentheses.
    while text.starts_with('(') && text.ends_with(')') && !text[1..text.len() - 1].contains(['(', ')']) {
        text = text[1..text.len() - 1].trim().to_string();
    }
    let extra = c.extra.as_deref().unwrap_or_default().to_ascii_uppercase();
    if kind.base() == DriverKind::MySql && !extra.contains("DEFAULT_GENERATED") {
        // MySQL gives a literal's text, without quotes.
        return Some(DefaultValue::Literal(Value::Text(text)));
    }
    let lower = text.to_ascii_lowercase();
    if lower == "null" || lower.starts_with("null::") {
        return Some(DefaultValue::Null);
    }
    let call = lower.split('(').next().unwrap_or_default().trim();
    if ["now", "current_timestamp", "sysdatetime", "getdate", "localtimestamp", "sysutcdatetime", "getutcdate", "sysdatetimeoffset", "transaction_timestamp"].contains(&call)
        && !lower.contains("::")
    {
        return Some(DefaultValue::Now);
    }
    if ["gen_random_uuid", "uuid_generate_v4", "newid", "newsequentialid", "uuid"].contains(&call) && lower.contains('(') {
        return Some(DefaultValue::NewUuid);
    }
    if lower == "true" || lower == "false" {
        return Some(DefaultValue::Literal(Value::Bool(lower == "true")));
    }
    // PostgreSQL: 'x'::character varying
    let value = match text.rfind("'::") {
        Some(at) if kind.is_postgres() => &text[..=at],
        _ => text.as_str(),
    };
    if let Some(s) = unquote(value) {
        return Some(DefaultValue::Literal(Value::Text(s)));
    }
    let number = value.split("::").next().unwrap_or(value).trim_matches(['(', ')']);
    if number.parse::<f64>().is_ok() {
        return Some(DefaultValue::Literal(Value::Text(number.to_string())));
    }
    Some(DefaultValue::Expression(raw.to_string()))
}

/// Whether the source numbers this column itself.
pub(crate) fn is_auto(kind: DriverKind, c: &ColumnInfo, s: &TableStructure) -> bool {
    match kind.base() {
        DriverKind::Postgres => c.extra.as_deref() == Some("identity") || c.default.as_deref().is_some_and(|d| d.starts_with("nextval(")),
        DriverKind::MySql | DriverKind::MariaDb => c.extra.as_deref().is_some_and(|e| e.to_ascii_lowercase().contains("auto_increment")),
        DriverKind::SqlServer => c.extra.as_deref() == Some("identity"),
        _ => c.primary_key && s.primary_key().len() == 1 && c.data_type.eq_ignore_ascii_case("integer"),
    }
}

/// Labels of the PostgreSQL enums of a database, by the type's name.
pub(crate) async fn pg_enums(s: &Session) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    if !s.kind().is_postgres() {
        return out;
    }
    let sql = "SELECT format_type(e.enumtypid, NULL), e.enumlabel::text FROM pg_enum e ORDER BY e.enumtypid, e.enumsortorder";
    if let Ok(r) = s.driver().execute(sql).await {
        for row in r.rows {
            out.entry(row[0].display()).or_default().push(row[1].display());
        }
    }
    out
}

pub(crate) fn quoted_list(d: Dialect, names: &[String]) -> String {
    names.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn fk_actions(fk: &ForeignKeyInfo, to: DriverKind) -> String {
    let mut out = String::new();
    for (verb, action) in [("UPDATE", &fk.on_update), ("DELETE", &fk.on_delete)] {
        match action.to_ascii_uppercase().as_str() {
            "" | "NO ACTION" => {}
            "RESTRICT" if to.base() == DriverKind::SqlServer => {}
            "SET DEFAULT" if to.is_mysql() => {}
            a => out.push_str(&format!(" ON {verb} {a}")),
        }
    }
    out
}

impl Dialect {
    /// `INSERT INTO t (…) VALUES (…), (…)`.
    pub(crate) fn insert_many(self, table: &TableRef, columns: &[String], overriding: bool, rows: &[Vec<Value>]) -> String {
        let mut sql = format!("INSERT INTO {} ({})", self.table(table), quoted_list(self, columns));
        if overriding {
            sql.push_str(" OVERRIDING SYSTEM VALUE");
        }
        sql.push_str(" VALUES ");
        for (i, row) in rows.iter().enumerate() {
            sql.push_str(if i > 0 { ", (" } else { "(" });
            for (j, v) in row.iter().enumerate() {
                if j > 0 {
                    sql.push_str(", ");
                }
                sql.push_str(&self.literal(v));
            }
            sql.push(')');
        }
        sql
    }
}

/// A column in a SELECT list. Types the driver cannot read come as text.
pub(crate) fn select_expr(d: Dialect, c: &CopyColumn) -> String {
    let q = d.quote_ident(&c.name);
    if d.0 == DriverKind::SqlServer && matches!(c.generic, Generic::Other(_)) { format!("CAST({q} AS nvarchar(max)) AS {q}") } else { q }
}

/// A column's default as its own engine's DEFAULT clause takes it. MySQL
/// reports a literal without its quotes.
pub(crate) fn same_engine_default(kind: DriverKind, c: &ColumnInfo) -> Option<String> {
    let raw = c.default.clone()?;
    let expression = c.extra.as_deref().is_some_and(|e| e.to_ascii_uppercase().contains("DEFAULT_GENERATED"));
    if kind.base() == DriverKind::MySql && !expression && !raw.to_ascii_uppercase().starts_with("CURRENT_TIMESTAMP") && raw.parse::<f64>().is_err() {
        return Some(Dialect(kind).string_literal(&raw));
    }
    Some(raw)
}

/// Reads a table in pages, in the order of its key.
pub struct Reader<'a> {
    session: &'a Session,
    table: TableRef,
    /// SELECT expressions: the wanted columns, then key columns not among them.
    select: String,
    columns: usize,
    key: Vec<String>,
    key_at: Vec<usize>,
    last: Option<Vec<Value>>,
    done: bool,
}

impl<'a> Reader<'a> {
    pub fn new(session: &'a Session, table: &TableRef, columns: &[CopyColumn], key: &[String]) -> Self {
        let d = session.dialect();
        let mut select: Vec<String> = columns.iter().map(|c| select_expr(d, c)).collect();
        let wanted = select.len();
        let mut key_at = Vec::new();
        for k in key {
            key_at.push(columns.iter().position(|c| &c.name == k).unwrap_or_else(|| {
                select.push(d.quote_ident(k));
                select.len() - 1
            }));
        }
        Self { session, table: table.clone(), select: select.join(", "), columns: wanted, key: key.to_vec(), key_at, last: None, done: false }
    }

    /// `(a > x) OR (a = x AND b > y)`: rows after the last one read.
    fn after(&self, d: Dialect, last: &[Value]) -> String {
        let mut any = Vec::new();
        for i in 0..self.key.len() {
            let mut all: Vec<String> = (0..i).map(|j| format!("{} = {}", d.quote_ident(&self.key[j]), d.literal(&last[j]))).collect();
            all.push(format!("{} > {}", d.quote_ident(&self.key[i]), d.literal(&last[i])));
            any.push(format!("({})", all.join(" AND ")));
        }
        any.join(" OR ")
    }

    /// The next rows, or `None` at the end.
    pub async fn next(&mut self) -> Result<Option<Vec<Vec<Value>>>> {
        if self.done {
            return Ok(None);
        }
        let d = self.session.dialect();
        let t = d.table(&self.table);
        let mssql = d.0 == DriverKind::SqlServer;
        let sql = if self.key.is_empty() {
            self.done = true;
            format!("SELECT {} FROM {t}", self.select)
        } else {
            let filter = self.last.as_ref().map(|l| format!(" WHERE {}", self.after(d, l))).unwrap_or_default();
            let order = quoted_list(d, &self.key);
            if mssql {
                format!("SELECT TOP ({BATCH}) {} FROM {t}{filter} ORDER BY {order}", self.select)
            } else {
                format!("SELECT {} FROM {t}{filter} ORDER BY {order} LIMIT {BATCH}", self.select)
            }
        };
        let mut rows = self.session.driver().execute(&sql).await.with_context(|| format!("could not read {}", self.table.qualified()))?.rows;
        if !self.key.is_empty() {
            self.done = rows.len() < BATCH as usize;
            if let Some(row) = rows.last() {
                self.last = Some(self.key_at.iter().map(|&i| row[i].clone()).collect());
            }
            rows.iter_mut().for_each(|r| r.truncate(self.columns));
        }
        Ok((!rows.is_empty()).then_some(rows))
    }
}

/// Columns whose pages come in a stable order: the primary key, or a unique
/// index without NULLs.
fn paging_key(s: &TableStructure) -> Vec<String> {
    let pk = s.primary_key();
    if !pk.is_empty() {
        return pk;
    }
    s.indexes
        .iter()
        .find(|i| i.unique && !i.columns.is_empty() && !partial(i) && i.columns.iter().all(|c| s.column(c).is_some_and(|c| !c.nullable)))
        .map(|i| i.columns.clone())
        .unwrap_or_default()
}

fn partial(i: &crate::schema::IndexInfo) -> bool {
    i.definition.as_deref().is_some_and(|d| d.to_ascii_uppercase().contains(" WHERE "))
}

/// Numbered keys, and links to them, fit in the signed kind everywhere;
/// PostgreSQL and SQL Server cannot number an unsigned one.
pub(crate) fn key_type(g: Generic, s: &TableStructure, c: &ColumnInfo, to: DriverKind) -> Generic {
    let key = c.primary_key || s.foreign_keys.iter().any(|f| f.columns.contains(&c.name));
    if g == (Generic::Int { bits: 64, unsigned: true }) && !to.is_mysql() && key { Generic::Int { bits: 64, unsigned: false } } else { g }
}

/// Column types in a source table, checked against its rows where a name
/// alone can mislead.
async fn generics(source: &Session, s: &TableStructure, enums: &HashMap<String, Vec<String>>, to: DriverKind, notes: &mut Vec<String>) -> Result<Vec<Generic>> {
    let d = source.dialect();
    let mut out = Vec::new();
    for c in &s.columns {
        let mut g = types::parse(source.kind(), &c.data_type);
        if let Generic::Other(t) = &g {
            if let Some(labels) = enums.get(t) {
                g = Generic::Enum(labels.clone());
            }
        }
        g = key_type(g, s, c, to);
        let q = d.quote_ident(&c.name);
        let count = |condition: String| {
            let sql = format!("SELECT COUNT(*) FROM {} WHERE {condition}", d.table(&s.table));
            async move { source.driver().execute(&sql).await.map(|r| r.rows.first().is_some_and(|r| r[0].display() != "0")) }
        };
        match (&g, source.kind().base()) {
            (Generic::Bool, DriverKind::MySql | DriverKind::MariaDb) if !to.is_mysql() && count(format!("{q} NOT IN (0, 1)")).await? => {
                notes.push(format!("{} holds numbers other than 0 and 1, so it becomes a small number, not a yes/no", c.name));
                g = Generic::Int { bits: 16, unsigned: false };
            }
            // SQLite takes any value in any column.
            (Generic::Date | Generic::DateTime(_) | Generic::Time(_), DriverKind::Sqlite)
                if to.base() != DriverKind::Sqlite && count(format!("{q} IS NOT NULL AND (typeof({q}) <> 'text' OR datetime({q}) IS NULL)")).await? =>
            {
                notes.push(format!("{} holds values that are not dates, so it becomes text", c.name));
                g = Generic::Text;
            }
            (Generic::Int { .. }, DriverKind::Sqlite) if to.base() != DriverKind::Sqlite && count(format!("{q} IS NOT NULL AND typeof({q}) <> 'integer'")).await? => {
                notes.push(format!("{} holds values that are not whole numbers, so it becomes text", c.name));
                g = Generic::Text;
            }
            (Generic::Float64 | Generic::Decimal(_), DriverKind::Sqlite)
                if to.base() != DriverKind::Sqlite && count(format!("{q} IS NOT NULL AND typeof({q}) NOT IN ('integer', 'real')")).await? =>
            {
                notes.push(format!("{} holds values that are not numbers, so it becomes text", c.name));
                g = Generic::Text;
            }
            _ => {}
        }
        out.push(g);
    }
    Ok(out)
}

/// How the source computes its computed columns, as its own CREATE TABLE
/// spells it after the column's name.
async fn computed(source: &Session, s: &TableStructure) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if !s.columns.iter().any(ColumnInfo::is_generated) {
        return out;
    }
    let d = source.dialect();
    let name = d.string_literal(&s.table.name);
    match source.kind().base() {
        DriverKind::Postgres => {
            for c in s.columns.iter().filter(|c| c.is_generated()) {
                if let Some(e) = &c.default {
                    out.insert(c.name.clone(), format!("{} GENERATED ALWAYS AS ({e}) STORED", c.data_type));
                }
            }
        }
        DriverKind::MySql | DriverKind::MariaDb => {
            let sql = format!(
                "SELECT COLUMN_NAME, COLUMN_TYPE, GENERATION_EXPRESSION, EXTRA FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = {name} AND GENERATION_EXPRESSION <> ''"
            );
            if let Ok(r) = source.driver().execute(&sql).await {
                for r in r.rows {
                    let r: Vec<String> = r.iter().map(Value::display).collect();
                    let kept = if r[3].to_ascii_uppercase().contains("VIRTUAL") { "VIRTUAL" } else { "STORED" };
                    out.insert(r[0].clone(), format!("{} GENERATED ALWAYS AS ({}) {kept}", r[1], r[2].replace("\\'", "'")));
                }
            }
        }
        DriverKind::SqlServer => {
            let sql = format!("SELECT name, definition, is_persisted FROM sys.computed_columns WHERE object_id = OBJECT_ID({})", d.string_literal(&d.table(&s.table)));
            if let Ok(r) = source.driver().execute(&sql).await {
                for r in r.rows {
                    out.insert(r[0].display(), format!("AS {}{}", r[1].display(), if r[2].display() == "true" { " PERSISTED" } else { "" }));
                }
            }
        }
        _ => {}
    }
    out
}

/// SQLite keeps the statements a table and its indexes were made with.
async fn sqlite_own_sql(source: &Session, table: &TableRef) -> Option<(String, Vec<String>)> {
    let name = source.dialect().string_literal(&table.name);
    let sql = format!("SELECT type, sql FROM sqlite_master WHERE tbl_name = {name} AND type IN ('table', 'index') AND sql IS NOT NULL ORDER BY type DESC, rowid");
    let mut rows = source.driver().execute(&sql).await.ok()?.rows.into_iter().map(|r| (r[0].display(), format!("{};", r[1].display())));
    let (kind, create) = rows.next()?;
    (kind == "table").then(|| (create, rows.map(|(_, s)| s).collect()))
}

/// Works out how `tables` of `source` would be copied into `target`.
pub async fn plan(source: &Session, target: &Session, tables: &[TableRef], options: &Options) -> Result<Plan> {
    plan_with(source, target, tables, options, false).await
}

/// The statements that would make `tables` again in an empty database of the
/// same engine, under the same names.
pub(crate) async fn plan_script(source: &Session, tables: &[TableRef], options: &Options) -> Result<Plan> {
    plan_with(source, source, tables, options, true).await
}

async fn plan_with(source: &Session, target: &Session, tables: &[TableRef], options: &Options, script: bool) -> Result<Plan> {
    if !source.kind().is_relational() || !target.kind().is_relational() {
        bail!("tables can be copied between SQL databases; Redis and MongoDB are not supported yet");
    }
    let (from, to) = (source.kind(), target.kind());
    let d = target.dialect();
    let same_engine = from.base() == to.base();
    let enums = pg_enums(source).await;
    let have_enums = if script { HashMap::new() } else { pg_enums(target).await };
    let schema = options.target_schema.as_deref().or(target.schema().as_deref()).map(str::to_string);
    let there = if script { vec![] } else { target.list_items(schema.as_deref()).await? };
    let existing: HashMap<String, TableRef> =
        there.into_iter().filter(|i| i.kind.has_rows()).map(|i| (i.table.name.to_lowercase(), i.table)).collect();
    let copied: HashSet<TableRef> = tables.iter().cloned().collect();
    let mut plan = Plan::default();
    let mut index_names: HashSet<String> = HashSet::new();
    let mut needed_types: HashSet<String> = HashSet::new();
    for table in tables {
        let s = source.structure(table).await?;
        if s.columns.is_empty() {
            bail!("{} was not found, or has no columns", table.qualified());
        }
        let mut notes = Vec::new();
        let generics = generics(source, &s, &enums, to, &mut notes).await?;
        let rows = if options.rows { source.count(table, &[]).await? } else { 0 };
        let mut t = TableCopy {
            source: table.clone(),
            target: if script { table.clone() } else { existing.get(&table.name.to_lowercase()).cloned().unwrap_or_else(|| target.table_ref(schema.as_deref(), &table.name)) },
            exists: existing.contains_key(&table.name.to_lowercase()),
            blocked: None,
            create: vec![],
            indexes: vec![],
            foreign_keys: vec![],
            after_rows: vec![],
            columns: vec![],
            key: paging_key(&s),
            identity: false,
            rows,
            notes,
            parents: vec![],
        };
        if options.rows && t.key.is_empty() && rows > MAX_KEYLESS {
            t.blocked = Some(format!("it has no primary key and {rows} rows; without a key Quarry can only read {MAX_KEYLESS} at once"));
        }
        if t.exists {
            if options.if_exists == IfExists::Skip {
                t.blocked = Some("a table with this name is already there".into());
            } else {
                existing_columns(&mut t, &s, &generics, target).await?;
            }
            plan.tables.push(t);
            continue;
        }

        if from == DriverKind::Sqlite && to == DriverKind::Sqlite {
            if let Some((create, indexes)) = sqlite_own_sql(source, table).await {
                (t.create, t.indexes) = (vec![create], indexes);
                t.columns = s
                    .columns
                    .iter()
                    .zip(&generics)
                    .filter(|(c, _)| !c.is_generated())
                    .map(|(c, g)| CopyColumn { name: c.name.clone(), target: c.name.clone(), generic: g.clone(), nullable: c.nullable })
                    .collect();
                t.parents = s.foreign_keys.iter().map(|f| TableRef::new(None, &f.ref_table)).collect();
                plan.tables.push(t);
                continue;
            }
        }
        let computed = if same_engine { computed(source, &s).await } else { HashMap::new() };
        let pk = s.primary_key();
        let in_key = |c: &str| {
            pk.iter().any(|k| k == c) || s.indexes.iter().any(|i| i.columns.iter().any(|k| k == c)) || s.foreign_keys.iter().any(|f| f.columns.iter().any(|k| k == c))
        };
        let mut lines = Vec::new();
        let mut inline_pk = false;
        for (c, g) in s.columns.iter().zip(&generics) {
            if let Some(clause) = computed.get(&c.name) {
                lines.push(format!("    {} {clause}", d.quote_ident(&c.name)));
                continue;
            }
            let mut ty = if same_engine {
                if let Generic::Enum(labels) = g {
                    if to.is_postgres() && !have_enums.contains_key(&c.data_type) && needed_types.insert(c.data_type.clone()) {
                        let labels = labels.iter().map(|l| d.string_literal(l)).collect::<Vec<_>>().join(", ");
                        plan.types.push(format!("CREATE TYPE {} AS ENUM ({labels});", c.data_type));
                    }
                }
                c.data_type.clone()
            } else {
                let (ty, note) = g.render(to, in_key(&c.name));
                t.notes.extend(note.map(|n| format!("{}: {n}", c.name)));
                ty
            };
            if to.base() == DriverKind::SqlServer && ty == "timestamp" {
                ty = "varbinary(8)".into();
            }
            let auto = is_auto(from, c, &s);
            let mut line = format!("    {} ", d.quote_ident(&c.name));
            if auto {
                match to.base() {
                    DriverKind::Postgres => line.push_str(&format!("{} GENERATED BY DEFAULT AS IDENTITY", if ty.starts_with("numeric") { "bigint" } else { &ty })),
                    DriverKind::MySql | DriverKind::MariaDb => line.push_str(&format!("{ty} NOT NULL AUTO_INCREMENT")),
                    DriverKind::SqlServer => line.push_str(&format!("{} IDENTITY(1,1)", if ty.starts_with("decimal") { "bigint" } else { &ty })),
                    _ if pk.len() == 1 && c.primary_key => {
                        line.push_str("INTEGER PRIMARY KEY");
                        inline_pk = true;
                    }
                    _ => line.push_str(&ty),
                }
                t.identity = matches!(to.base(), DriverKind::SqlServer);
                if to.is_postgres() && options.rows {
                    let (name, col) = (d.string_literal(&d.table(&t.target)), d.string_literal(&c.name));
                    t.after_rows.push(format!(
                        "SELECT setval(pg_get_serial_sequence({name}, {col}), COALESCE((SELECT MAX({q}) FROM {tb}), 0) + 1, false)",
                        q = d.quote_ident(&c.name),
                        tb = d.table(&t.target)
                    ));
                }
            } else {
                line.push_str(&ty);
                if !c.nullable && !line.contains("NOT NULL") {
                    line.push_str(" NOT NULL");
                } else if c.nullable && to.is_mysql() && ty.starts_with("timestamp") {
                    line.push_str(" NULL");
                }
                if c.is_generated() {
                    t.notes.push(format!("{} is computed in the source; the copy holds its values as ordinary data", c.name));
                } else {
                    match default_sql(from, to, c, g, &ty) {
                        Ok(Some(def)) => line.push_str(&format!(" DEFAULT {def}")),
                        Ok(None) => {}
                        Err(why) => t.notes.push(why),
                    }
                    if let Some(on) = c.extra.as_deref().and_then(|e| e.to_ascii_lowercase().find("on update").map(|at| e[at..].to_string())) {
                        if same_engine {
                            line.push_str(&format!(" {}", on.trim_end_matches(')').trim()));
                            if on.contains('(') {
                                line.push(')');
                            }
                        } else {
                            t.notes.push(format!("{} no longer updates itself when a row changes", c.name));
                        }
                    }
                }
            }
            lines.push(line);
            t.columns.push(CopyColumn { name: c.name.clone(), target: c.name.clone(), generic: g.clone(), nullable: c.nullable });
        }
        if !pk.is_empty() && !inline_pk {
            lines.push(format!("    PRIMARY KEY ({})", quoted_list(d, &pk)));
        }
        for fk in &s.foreign_keys {
            let parent = TableRef::new(fk.ref_schema.as_deref(), &fk.ref_table);
            let known = copied.iter().find(|c| c.name == parent.name && (parent.schema.is_none() || c.schema.is_none() || c.schema == parent.schema));
            let there = existing.get(&fk.ref_table.to_lowercase());
            let ref_target = match (known, there) {
                (_, Some(t)) => t.clone(),
                (Some(k), None) if script => k.clone(),
                (Some(k), None) => target.table_ref(schema.as_deref(), &k.name),
                (None, None) => {
                    t.notes.push(format!("its link to {} is left out, because that table is not copied", fk.ref_table));
                    continue;
                }
            };
            if let Some(k) = known {
                t.parents.push(k.clone());
            }
            let ref_columns: Vec<String> = fk.ref_columns.iter().filter(|c| !c.is_empty()).cloned().collect();
            let body = format!(
                "FOREIGN KEY ({}) REFERENCES {}{}{}",
                quoted_list(d, &fk.columns),
                d.table(&ref_target),
                if ref_columns.is_empty() { String::new() } else { format!(" ({})", quoted_list(d, &ref_columns)) },
                fk_actions(fk, to)
            );
            if to.base() == DriverKind::Sqlite {
                lines.push(format!("    {body}"));
            } else {
                t.foreign_keys.push(format!("ALTER TABLE {} ADD CONSTRAINT {} {body};", d.table(&t.target), d.quote_ident(&fk.name)));
            }
        }
        let suffix = if to.is_mysql() { " DEFAULT CHARSET=utf8mb4" } else { "" };
        t.create.push(format!("CREATE TABLE {} (\n{}\n){suffix};", d.table(&t.target), lines.join(",\n")));
        for i in s.indexes.iter().filter(|i| !i.primary) {
            let plain = !i.columns.is_empty() && i.columns.iter().all(|c| s.column(c).is_some());
            // PostgreSQL gives the whole statement, whatever the index does.
            if let Some((_, rest)) = i.definition.as_deref().filter(|_| same_engine && to.is_postgres()).and_then(|d| d.split_once(" USING ")) {
                index_names.insert(i.name.to_lowercase());
                t.indexes.push(format!("CREATE {}INDEX {} ON {} USING {rest};", if i.unique { "UNIQUE " } else { "" }, d.quote_ident(&i.name), d.table(&t.target)));
                continue;
            }
            if !plain || partial(i) || i.method.as_deref().is_some_and(|m| matches!(m.to_ascii_lowercase().as_str(), "gin" | "gist" | "fulltext" | "spatial" | "brin" | "spgist" | "hash")) {
                t.notes.push(format!("the index {} is left out, because it is more than a plain list of columns", i.name));
                continue;
            }
            // Index names are unique per table here, per schema there.
            let name = if index_names.insert(i.name.to_lowercase()) && !i.name.starts_with("sqlite_autoindex") { i.name.clone() } else { format!("{}_{}", table.name, i.columns.join("_")) };
            // SQL Server allows one NULL in a unique index, the others any number.
            let nullable: Vec<String> = i.columns.iter().filter(|c| s.column(c).is_some_and(|c| c.nullable)).cloned().collect();
            let filter = if i.unique && to.base() == DriverKind::SqlServer && from.base() != DriverKind::SqlServer && !nullable.is_empty() {
                format!(" WHERE {}", nullable.iter().map(|c| format!("{} IS NOT NULL", d.quote_ident(c))).collect::<Vec<_>>().join(" AND "))
            } else {
                String::new()
            };
            t.indexes.push(format!(
                "CREATE {}INDEX {} ON {} ({}){filter};",
                if i.unique { "UNIQUE " } else { "" },
                d.quote_ident(&name),
                d.table(&t.target),
                quoted_list(d, &i.columns)
            ));
        }
        plan.tables.push(t);
    }
    order_by_parents(&mut plan.tables);
    Ok(plan)
}

/// Matches the source's columns with those of a table the target has.
async fn existing_columns(t: &mut TableCopy, s: &TableStructure, generics: &[Generic], target: &Session) -> Result<()> {
    let have = target.structure(&t.target).await?;
    for (c, g) in s.columns.iter().zip(generics) {
        match have.columns.iter().find(|h| h.name.eq_ignore_ascii_case(&c.name)) {
            Some(h) if h.is_generated() => t.notes.push(format!("{} is computed there, so it is not written", h.name)),
            Some(h) => t.columns.push(CopyColumn { name: c.name.clone(), target: h.name.clone(), generic: g.clone(), nullable: h.nullable }),
            None => t.notes.push(format!("{} is not in the target's table, so its values are left out", c.name)),
        }
    }
    let missing: Vec<&str> = have
        .columns
        .iter()
        .filter(|h| !h.nullable && h.default.is_none() && h.extra.is_none() && !s.columns.iter().any(|c| c.name.eq_ignore_ascii_case(&h.name)))
        .map(|h| h.name.as_str())
        .collect();
    if !missing.is_empty() {
        t.blocked = Some(format!("the target's table needs a value for {}, which the source does not have", missing.join(", ")));
    }
    if t.columns.is_empty() {
        t.blocked = Some("no column has the same name on both sides".into());
    }
    let auto = |c: &ColumnInfo| is_auto(target.kind(), c, &have) && t.columns.iter().any(|x| x.target == c.name);
    t.identity = target.kind() == DriverKind::SqlServer && have.columns.iter().any(auto);
    if target.kind().is_postgres() {
        let d = target.dialect();
        for c in have.columns.iter().filter(|c| auto(c)) {
            let (name, col, q, tb) = (d.string_literal(&d.table(&t.target)), d.string_literal(&c.name), d.quote_ident(&c.name), d.table(&t.target));
            t.after_rows.push(format!("SELECT setval(pg_get_serial_sequence({name}, {col}), GREATEST(COALESCE((SELECT MAX({q}) FROM {tb}), 0) + 1, 1), false)"));
        }
    }
    t.parents = s.foreign_keys.iter().map(|f| TableRef::new(f.ref_schema.as_deref(), &f.ref_table)).collect();
    Ok(())
}

/// The DEFAULT clause's value in the target's SQL, or why there is none.
fn default_sql(from: DriverKind, to: DriverKind, c: &ColumnInfo, g: &Generic, ty: &str) -> Result<Option<String>, String> {
    if from.base() == to.base() {
        return Ok(same_engine_default(from, c));
    }
    let Some(value) = read_default(from, c) else { return Ok(None) };
    let d = Dialect(to);
    let lost = |what: &str| Err(format!("{}: its default ({what}) is left out, because {} has nothing like it", c.name, to.label()));
    let time = matches!(g, Generic::Date | Generic::DateTime(_) | Generic::DateTimeTz(_));
    Ok(Some(match value {
        DefaultValue::Null => return Ok(None),
        DefaultValue::Now if !time => return lost("the current time"),
        DefaultValue::Now => match to.base() {
            DriverKind::Postgres => "now()".into(),
            DriverKind::SqlServer => if matches!(g, Generic::DateTimeTz(_)) { "sysdatetimeoffset()" } else { "sysdatetime()" }.into(),
            DriverKind::Sqlite => "CURRENT_TIMESTAMP".into(),
            // The digits must match the column's.
            _ if ty.starts_with("date") && !ty.starts_with("datetime") => return lost("today"),
            _ => match ty.find('(').map(|at| ty[at..].trim_end().to_string()).filter(|p| p != "(0)") {
                Some(p) => format!("CURRENT_TIMESTAMP{p}"),
                None => "CURRENT_TIMESTAMP".into(),
            },
        },
        DefaultValue::NewUuid => match to.base() {
            DriverKind::Postgres => "gen_random_uuid()".into(),
            DriverKind::SqlServer => "newid()".into(),
            DriverKind::MySql | DriverKind::MariaDb => "(uuid())".into(),
            _ => return lost("a new UUID"),
        },
        DefaultValue::Literal(_) if to.base() == DriverKind::MySql && ["longtext", "longblob", "json", "text", "blob"].contains(&ty) => return lost("a text"),
        DefaultValue::Literal(v) => {
            // MySQL gives '1' for a yes/no column's default.
            let v = types::convert(v, g, to).map_err(|e| format!("{}: its default is left out ({e})", c.name))?;
            let number = matches!(g, Generic::Int { .. } | Generic::Decimal(_) | Generic::Float32 | Generic::Float64);
            match &v {
                Value::Text(t) if number && t.parse::<f64>().is_ok() => t.clone(),
                Value::Bool(b) if to.is_postgres() || to.base() == DriverKind::SqlServer => {
                    if to.is_postgres() { b.to_string() } else { i32::from(*b).to_string() }
                }
                v => d.literal(v),
            }
        }
        DefaultValue::Expression(e) => return lost(&e),
    }))
}

/// Parents first, so rows never point to a row that is not there yet.
fn order_by_parents(tables: &mut Vec<TableCopy>) {
    let mut left = std::mem::take(tables);
    while !left.is_empty() {
        let names: Vec<TableRef> = left.iter().map(|t| t.source.clone()).collect();
        let waits = |t: &TableCopy| t.parents.iter().any(|p| names.iter().any(|n| n != &t.source && n.name == p.name && (n.schema == p.schema || p.schema.is_none())));
        // Tables that point at each other cannot be ordered; take the first.
        let at = left.iter().position(|t| !waits(t)).unwrap_or(0);
        tables.push(left.remove(at));
    }
}

/// Settings both sides of a copy need, on sessions of their own.
pub async fn prepare(source: &Session, target: &Session) -> Result<()> {
    target.ensure_no_transaction()?;
    for s in [source, target] {
        if s.kind().is_mysql() {
            s.driver().execute("SET time_zone = '+00:00'").await?;
        }
    }
    match target.kind().base() {
        DriverKind::MySql | DriverKind::MariaDb => {
            // 0 is a number like any other, not "the next one".
            target.driver().execute("SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_AUTO_VALUE_ON_ZERO')").await?;
        }
        DriverKind::Sqlite => {
            target.driver().execute("PRAGMA foreign_keys = OFF").await?;
        }
        _ => {}
    }
    Ok(())
}

/// One view of the source for the whole copy, where the engine offers it
/// without holding others up.
pub(crate) async fn snapshot(source: &Session, on: bool) {
    let sql = match (source.kind(), on) {
        (DriverKind::Postgres | DriverKind::YugabyteDb, true) => "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
        (DriverKind::MySql | DriverKind::MariaDb | DriverKind::TiDb, true) => "START TRANSACTION WITH CONSISTENT SNAPSHOT",
        (DriverKind::Postgres | DriverKind::YugabyteDb | DriverKind::MySql | DriverKind::MariaDb | DriverKind::TiDb, false) => "COMMIT",
        _ => return,
    };
    let _ = source.driver().execute(sql).await;
}

/// Writes rows into one target table, inside a transaction of its own.
pub struct Writer<'a> {
    target: &'a Session,
    copy: &'a TableCopy,
    pub written: u64,
    /// Values that could not be kept, by column and reason.
    nulled: HashMap<(String, &'static str), u64>,
}

impl<'a> Writer<'a> {
    pub async fn begin(target: &'a Session, copy: &'a TableCopy) -> Result<Writer<'a>> {
        let begin = if target.kind() == DriverKind::SqlServer { "SET XACT_ABORT ON; BEGIN TRANSACTION" } else { "BEGIN" };
        target.driver().execute(begin).await?;
        let w = Writer { target, copy, written: 0, nulled: HashMap::new() };
        if copy.identity {
            w.run(&format!("SET IDENTITY_INSERT {} ON", target.dialect().table(&copy.target))).await?;
        }
        Ok(w)
    }

    async fn run(&self, sql: &str) -> Result<()> {
        self.target.driver().execute(sql).await.map(|_| ())
    }

    /// Adds rows read from the source, converting each value.
    pub async fn insert(&mut self, rows: Vec<Vec<Value>>) -> Result<()> {
        let d = self.target.dialect();
        let columns: Vec<String> = self.copy.columns.iter().map(|c| c.target.clone()).collect();
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut converted = Vec::with_capacity(row.len());
            for (v, c) in row.into_iter().zip(&self.copy.columns) {
                converted.push(match types::convert(v, &c.generic, self.target.kind()) {
                    Ok(v) => v,
                    Err(why) if c.nullable => {
                        *self.nulled.entry((c.target.clone(), why)).or_default() += 1;
                        Value::Null
                    }
                    Err(why) => bail!("{} cannot be copied: {why}, and the column does not allow NULL", c.target),
                });
            }
            out.push(converted);
        }
        // Appending to a table that numbers its rows ALWAYS.
        let overriding = self.copy.exists && self.target.kind() == DriverKind::Postgres && !self.copy.after_rows.is_empty();
        let mut start = 0;
        while start < out.len() {
            let mut size = 0;
            let mut end = start;
            while end < out.len() && (end == start || size < MAX_STATEMENT) {
                size += out[end]
                    .iter()
                    .map(|v| match v {
                        Value::Text(t) => t.len() + 3,
                        Value::Bytes(b) => b.len() * 2 + 4,
                        _ => 12,
                    })
                    .sum::<usize>();
                end += 1;
            }
            let sql = d.insert_many(&self.copy.target, &columns, overriding, &out[start..end]);
            self.run(&sql).await.map_err(|e| short(e, self.copy))?;
            self.written += (end - start) as u64;
            start = end;
        }
        Ok(())
    }

    pub async fn commit(self) -> Result<Vec<String>> {
        if self.copy.identity {
            self.run(&format!("SET IDENTITY_INSERT {} OFF", self.target.dialect().table(&self.copy.target))).await?;
        }
        self.run(if self.target.kind() == DriverKind::SqlServer { "COMMIT TRANSACTION" } else { "COMMIT" }).await?;
        let mut notes: Vec<String> =
            self.nulled.iter().map(|((c, why), n)| format!("{n} value{} of {c} became NULL: {why}", if *n == 1 { "" } else { "s" })).collect();
        notes.sort();
        Ok(notes)
    }

    pub async fn rollback(self) {
        let sql = if self.target.kind() == DriverKind::SqlServer { "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION" } else { "ROLLBACK" };
        let _ = self.run(sql).await;
        if self.copy.identity {
            let _ = self.run(&format!("SET IDENTITY_INSERT {} OFF", self.target.dialect().table(&self.copy.target))).await;
        }
    }
}

/// An error without the thousand-row statement it may carry.
fn short(e: anyhow::Error, copy: &TableCopy) -> anyhow::Error {
    let text = format!("{e:#}");
    let text: String = text.chars().take(600).collect();
    anyhow!("could not write to {}: {text}", copy.target.qualified())
}

/// Runs a plan. `progress` hears about each batch; set `cancel` to stop,
/// which leaves finished tables and drops the unfinished one's rows.
pub async fn run(source: &Session, target: &Session, plan: &Plan, progress: &(dyn Fn(Progress) + Send + Sync), cancel: &AtomicBool) -> Result<Vec<TableResult>> {
    run_chosen(source, target, plan, None, progress, cancel).await
}

/// Rows picked beforehand, by source table, in the order of its plan's columns.
pub type Chosen = HashMap<TableRef, Vec<Vec<Value>>>;

/// [`run`], writing only `chosen` rows when given.
pub(crate) async fn run_chosen(
    source: &Session,
    target: &Session,
    plan: &Plan,
    chosen: Option<Chosen>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<Vec<TableResult>> {
    target.ensure_writable()?;
    if source.config.id == target.config.id && source.database() == target.database() && plan.tables.iter().any(|t| t.source == t.target) {
        bail!("the source and the target are the same table");
    }
    prepare(source, target).await?;
    for t in &plan.types {
        target.driver().execute(t).await.with_context(|| t.clone())?;
    }
    snapshot(source, true).await;
    let result = run_tables(source, target, plan, chosen, progress, cancel).await;
    snapshot(source, false).await;
    if target.kind() == DriverKind::Sqlite {
        let _ = target.driver().execute("PRAGMA foreign_keys = ON").await;
    }
    target.record_note(&format!("copied {} tables from {}", plan.tables.len(), source.config.display_name()));
    result
}

async fn run_tables(
    source: &Session,
    target: &Session,
    plan: &Plan,
    mut chosen: Option<Chosen>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<Vec<TableResult>> {
    let mut results: Vec<TableResult> = plan
        .tables
        .iter()
        .map(|t| TableResult { table: t.target.qualified(), skipped: t.blocked.clone(), warnings: if t.blocked.is_none() { t.notes.clone() } else { vec![] }, ..Default::default() })
        .collect();
    let live = plan.tables.iter().filter(|t| t.blocked.is_none()).count();
    let mut finished = 0;
    for (t, r) in plan.tables.iter().zip(&mut results) {
        if t.blocked.is_some() {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            r.skipped = Some("stopped before it".into());
            continue;
        }
        let at = |done| Progress { table: t.source.qualified(), done, total: t.rows, tables_done: finished, tables: live };
        progress(at(0));
        let rows = chosen.as_mut().map(|c| c.remove(&t.source).unwrap_or_default());
        if let Err(e) = copy_table(source, target, t, r, rows, &|n| progress(at(n)), cancel).await {
            r.error = Some(format!("{e:#}"));
            // A failed read ends PostgreSQL's transaction; look afresh.
            snapshot(source, false).await;
            snapshot(source, true).await;
        }
        finished += 1;
    }
    // Links last, when every row they point to is there.
    for (t, r) in plan.tables.iter().zip(&mut results) {
        if r.error.is_some() || r.skipped.is_some() {
            continue;
        }
        for sql in &t.foreign_keys {
            if let Err(e) = target.driver().execute(sql).await {
                // SQL Server refuses a second cascading path to a table.
                let bare = sql.split(" ON UPDATE ").next().unwrap_or(sql).split(" ON DELETE ").next().unwrap_or(sql);
                let plain = format!("{};", bare.trim_end_matches(';'));
                if plain != *sql && target.driver().execute(&plain).await.is_ok() {
                    r.warnings.push("a link was made without its ON DELETE / ON UPDATE action, which the target refused".into());
                } else {
                    r.warnings.push(format!("a link to another table was not made: {e:#}"));
                }
            }
        }
    }
    Ok(results)
}

async fn copy_table(
    source: &Session,
    target: &Session,
    t: &TableCopy,
    r: &mut TableResult,
    chosen: Option<Vec<Vec<Value>>>,
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<()> {
    for sql in &t.create {
        target.driver().execute(sql).await.context("could not create the table")?;
    }
    let before = if t.exists { target.count(&t.target, &[]).await? } else { 0 };
    let picked = chosen.as_ref().map(|c| c.len() as u64);
    if picked.unwrap_or(t.rows) > 0 {
        let mut pages: Vec<Vec<Vec<Value>>> = chosen.unwrap_or_default().chunks(BATCH as usize).map(<[_]>::to_vec).rev().collect();
        let mut reader = Reader::new(source, &t.source, &t.columns, &t.key);
        reader.done = picked.is_some();
        let mut writer = Writer::begin(target, t).await?;
        let copied: Result<()> = async {
            while let Some(rows) = match pages.pop() {
                Some(p) => Some(p),
                None => reader.next().await?,
            } {
                if cancel.load(Ordering::Relaxed) {
                    bail!("stopped; its rows were taken out again");
                }
                writer.insert(rows).await?;
                progress(writer.written);
            }
            Ok(())
        }
        .await;
        if let Err(e) = copied {
            writer.rollback().await;
            return Err(e);
        }
        r.copied = writer.written;
        r.warnings.extend(writer.commit().await?);
    }
    r.source_rows = match picked {
        Some(n) => n,
        // Structure only.
        None if t.rows == 0 => 0,
        None => source.count(&t.source, &[]).await?,
    };
    r.target_rows = target.count(&t.target, &[]).await?.saturating_sub(before);
    for sql in &t.after_rows {
        if let Err(e) = target.driver().execute(sql).await {
            r.warnings.push(format!("the next automatic number could not be set: {e:#}"));
        }
    }
    for sql in &t.indexes {
        if let Err(e) = target.driver().execute(sql).await {
            r.warnings.push(format!("an index was not made: {e:#}"));
        }
    }
    Ok(())
}
