//! Comparing two databases, and the SQL that would make the second like the
//! first. Nothing here changes either one: the script is for a person to read
//! and run.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use serde::Serialize;

use crate::alter::{ColumnDef, StructureChange};
use crate::changes::{ColumnValues, KeyKind, RowChange};
use crate::copy::{self, CopyColumn, IfExists, Options, Reader};
use crate::model::DriverKind;
use crate::schema::{ColumnInfo, ForeignKeyInfo, IndexInfo, Item, ItemKind, TableRef, TableStructure};
use crate::session::Session;
use crate::types::{self, Generic};
use crate::value::Value;

/// How a difference would be settled in the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Action {
    Add,
    Change,
    /// Would remove something, with whatever it holds.
    Remove,
}

#[derive(Clone, Debug, Serialize)]
pub struct Difference {
    pub action: Action,
    /// The table, view or function it is about.
    pub object: String,
    /// "column email is missing", "type is int here, bigint there", …
    pub what: String,
    pub sql: Vec<String>,
    /// What must run before everything else: a view is dropped first, because
    /// the columns it shows cannot change under it.
    pub before: Vec<String>,
    /// Running it can lose data: a drop, a narrower type.
    pub loses_data: bool,
    /// Why there is no SQL for it.
    pub by_hand: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StructureDiff {
    pub differences: Vec<Difference>,
    /// Tables that are the same on both sides.
    pub same: usize,
    /// What was not compared, so silence is not read as "equal".
    pub not_compared: Vec<String>,
}

fn normal_type(kind: DriverKind, t: &str) -> String {
    let t = t.trim().to_lowercase();
    // MySQL 5 says int(11) where 8 says int.
    if kind.is_mysql() && !t.starts_with("tinyint(1)") {
        for int in ["tinyint", "smallint", "mediumint", "bigint", "int"] {
            if let Some(rest) = t.strip_prefix(&format!("{int}(")) {
                return format!("{int}{}", rest.split_once(')').map_or("", |(_, r)| r));
            }
        }
    }
    t
}

fn is_sequence_default(d: &Option<String>) -> bool {
    d.as_deref().is_some_and(|d| d.starts_with("nextval("))
}

/// Same columns, whatever the index is called.
fn same_index(a: &IndexInfo, b: &IndexInfo) -> bool {
    a.unique == b.unique && a.columns.len() == b.columns.len() && a.columns.iter().zip(&b.columns).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

fn same_link(a: &ForeignKeyInfo, b: &ForeignKeyInfo) -> bool {
    let names = |x: &[String], y: &[String]| x.len() == y.len() && x.iter().zip(y).all(|(x, y)| x.eq_ignore_ascii_case(y));
    // RESTRICT and NO ACTION differ only in when they check.
    let action = |a: &str| if a.eq_ignore_ascii_case("RESTRICT") || a.is_empty() { "NO ACTION".to_string() } else { a.to_uppercase() };
    names(&a.columns, &b.columns)
        && a.ref_table.eq_ignore_ascii_case(&b.ref_table)
        && (names(&a.ref_columns, &b.ref_columns) || a.ref_columns.iter().chain(&b.ref_columns).any(String::is_empty))
        && action(&a.on_update) == action(&b.on_update)
        && action(&a.on_delete) == action(&b.on_delete)
}

/// The schema's items, without the sequences PostgreSQL makes for a column's
/// automatic numbers: those come and go with the column.
async fn items(s: &Session, schema: Option<&str>) -> Result<Vec<Item>> {
    let mut items = s.list_items(schema).await?;
    items.retain(|i| !crate::versions::is_own(&i.table));
    if s.kind().is_postgres() {
        let sql = "SELECT n.nspname::text, c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                   JOIN pg_depend d ON d.objid = c.oid AND d.classid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') WHERE c.relkind = 'S'";
        let owned: HashSet<(String, String)> = s.driver().execute(sql).await?.rows.iter().map(|r| (r[0].display(), r[1].display())).collect();
        items.retain(|i| i.kind != ItemKind::Sequence || !owned.contains(&(i.table.schema.clone().unwrap_or_default(), i.table.name.clone())));
    }
    Ok(items)
}

/// Compares the structure of `source`'s schema with `target`'s.
pub async fn structure(source: &Session, target: &Session, source_schema: Option<&str>, target_schema: Option<&str>) -> Result<StructureDiff> {
    if !source.kind().is_relational() || !target.kind().is_relational() {
        bail!("only SQL databases have a structure to compare");
    }
    let same_engine = source.kind().base() == target.kind().base();
    let (a, b) = (items(source, source_schema).await?, items(target, target_schema).await?);
    let tables = |items: &[Item]| -> Vec<TableRef> { items.iter().filter(|i| i.kind == ItemKind::Table).map(|i| i.table.clone()).collect() };
    let (ta, tb) = (tables(&a), tables(&b));
    let find = |list: &[TableRef], name: &str| list.iter().find(|t| t.name == name).or_else(|| list.iter().find(|t| t.name.eq_ignore_ascii_case(name))).cloned();
    let mut out = StructureDiff::default();
    let d = target.dialect();

    let missing: Vec<TableRef> = ta.iter().filter(|t| find(&tb, &t.name).is_none()).cloned().collect();
    if !missing.is_empty() {
        let options = Options { target_schema: target_schema.map(str::to_string), if_exists: IfExists::Skip, rows: false };
        let plan = copy::plan(source, target, &missing, &options).await?;
        for (i, t) in plan.tables.iter().enumerate() {
            let mut sql = if i == 0 { plan.types.clone() } else { vec![] };
            sql.extend(t.create.iter().chain(&t.indexes).cloned());
            out.differences.push(Difference {
                action: Action::Add,
                object: t.source.name.clone(),
                what: if t.notes.is_empty() { "table is missing".into() } else { format!("table is missing ({})", t.notes.join("; ")) },
                sql,
                loses_data: false,
                before: vec![],
                by_hand: None,
            });
        }
        for t in plan.tables.iter().filter(|t| !t.foreign_keys.is_empty()) {
            out.differences.push(Difference {
                action: Action::Add,
                object: t.source.name.clone(),
                what: "the new table's links to other tables".into(),
                sql: t.foreign_keys.clone(),
                loses_data: false,
                before: vec![],
                by_hand: None,
            });
        }
    }
    let enums = copy::pg_enums(source).await;
    for t in &ta {
        let Some(other) = find(&tb, &t.name) else { continue };
        let (sa, sb) = (source.structure(t).await?, target.structure(&other).await?);
        let before = out.differences.len();
        table(source.kind(), &sa, &enums, target, &sb, &mut out.differences);
        if out.differences.len() == before {
            out.same += 1;
        }
    }
    for t in tb.iter().filter(|t| find(&ta, &t.name).is_none()) {
        out.differences.push(Difference {
            action: Action::Remove,
            object: t.name.clone(),
            what: "table is only in the second database".into(),
            sql: vec![format!("DROP TABLE {};", d.table(t))],
            loses_data: true,
            before: vec![],
            by_hand: None,
        });
    }
    others(source, target, &a, &b, &mut out).await;
    if !same_engine {
        out.not_compared.push("default values and the text of views and functions, because the engines write them differently".into());
    }
    out.not_compared.push("triggers, permissions, comments and check constraints".into());
    Ok(out)
}

fn keyword(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::MaterializedView => "MATERIALIZED VIEW",
        ItemKind::View => "VIEW",
        ItemKind::Sequence => "SEQUENCE",
        ItemKind::Procedure => "PROCEDURE",
        _ => "FUNCTION",
    }
}

/// A column's default; MariaDB spells none as NULL.
fn default_of(c: &ColumnInfo) -> Option<String> {
    c.default.clone().filter(|d| !d.eq_ignore_ascii_case("null"))
}

/// Views, functions, procedures and sequences: by name, and by their text
/// where both sides speak the same SQL.
async fn others(source: &Session, target: &Session, a: &[Item], b: &[Item], out: &mut StructureDiff) {
    let same_engine = source.kind().base() == target.kind().base();
    let kinds = [ItemKind::Function, ItemKind::Procedure, ItemKind::View, ItemKind::MaterializedView, ItemKind::Sequence];
    let label = |k: ItemKind| k.section().trim_end_matches('s').to_lowercase();
    // A schema's name inside a definition is not a difference.
    let clean = |text: &str, schema: &Option<String>| {
        // SQL Server keeps the comments above a view with it.
        let mut t = crate::sql::strip_leading_comments(text).trim_end().trim_end_matches(';').to_string();
        if let Some(s) = schema {
            for q in [format!("\"{s}\"."), format!("[{s}]."), format!("{s}.")] {
                t = t.replace(&q, "");
            }
        }
        t.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    for kind in kinds {
        for i in a.iter().filter(|i| i.kind == kind) {
            let other = b.iter().find(|o| o.kind == kind && o.name().eq_ignore_ascii_case(i.name()));
            let same_schema = other.map_or_else(|| i.table.schema == target.schema(), |o| o.table.schema == i.table.schema);
            let ddl = if same_engine { source.ddl(i).await.ok() } else { None };
            let differs = match (other, &ddl) {
                (None, _) => true,
                (Some(o), Some(text)) => target.ddl(o).await.is_ok_and(|t| clean(&t, &o.table.schema) != clean(text, &i.table.schema)),
                (Some(_), None) => false,
            };
            if !differs {
                continue;
            }
            let mut sql: Vec<String> = ddl.filter(|_| same_schema).map(|d| format!("{};", d.trim_end().trim_end_matches(';'))).into_iter().collect();
            let replaced = matches!(kind, ItemKind::Function | ItemKind::Procedure) && target.kind().is_postgres();
            let before = match other {
                Some(o) if !replaced && !sql.is_empty() => vec![format!("DROP {} {};", keyword(kind), target.dialect().table(&o.table))],
                _ => vec![],
            };
            let by_hand = match kind {
                ItemKind::Sequence if other.is_some() => {
                    sql.clear();
                    Some("compare the two sequences' settings and change them with ALTER SEQUENCE")
                }
                _ if !sql.is_empty() => None,
                _ if same_engine => Some("it names another schema; adapt its definition by hand"),
                _ => Some("the engines' SQL differs; write it by hand"),
            };
            out.differences.push(Difference {
                action: if other.is_some() { Action::Change } else { Action::Add },
                object: i.name().to_string(),
                what: format!("{} {}", label(kind), if other.is_some() { "is defined differently" } else { "is missing" }),
                before: if sql.is_empty() { vec![] } else { before },
                by_hand: by_hand.map(str::to_string),
                sql,
                loses_data: false,
            });
        }
        for i in b.iter().filter(|i| i.kind == kind && !a.iter().any(|o| o.kind == kind && o.name().eq_ignore_ascii_case(i.name()))) {
            out.differences.push(Difference {
                action: Action::Remove,
                object: i.name().to_string(),
                what: format!("{} is only in the second database", label(kind)),
                sql: vec![format!("DROP {} {};", keyword(kind), target.dialect().table(&i.table))],
                loses_data: true,
                before: vec![],
                by_hand: None,
            });
        }
    }
}

fn table(from: DriverKind, a: &TableStructure, enums: &HashMap<String, Vec<String>>, target: &Session, b: &TableStructure, out: &mut Vec<Difference>) {
    let to = target.kind();
    let d = target.dialect();
    let same_engine = from.base() == to.base();
    let t = d.table(&b.table);
    let mut add = |action, what: String, sql: Result<Vec<String>>, loses_data| {
        let (sql, by_hand) = match sql {
            Ok(s) => (s, None),
            Err(e) => (vec![], Some(format!("{e:#}"))),
        };
        out.push(Difference { action, object: b.table.name.clone(), what, sql, before: vec![], loses_data, by_hand });
    };
    let column = |name: &str| b.columns.iter().find(|c| c.name == name).or_else(|| b.columns.iter().find(|c| c.name.eq_ignore_ascii_case(name)));
    let in_key = |c: &str| a.columns.iter().any(|x| x.name == c && x.primary_key) || a.indexes.iter().any(|i| i.columns.iter().any(|x| x == c));
    let generic = |c: &ColumnInfo| match types::parse(from, &c.data_type) {
        Generic::Other(t) => enums.get(&t).map_or(Generic::Other(t), |l| Generic::Enum(l.clone())),
        g => copy::key_type(g, a, c, to),
    };
    let auto = |c: &ColumnInfo| c.extra.as_deref().is_some_and(|e| e.contains("identity") || e.contains("auto_increment")) || is_sequence_default(&c.default);
    let wanted = |c: &ColumnInfo| if same_engine { c.data_type.clone() } else { generic(c).render(to, in_key(&c.name)).0 };
    let def = |c: &ColumnInfo, name: &str| ColumnDef {
        name: name.to_string(),
        data_type: wanted(c),
        nullable: c.nullable,
        default: if is_sequence_default(&c.default) { None } else if same_engine { default_of(c).and(copy::same_engine_default(from, c)) } else { None },
        comment: None,
    };
    let as_is = |c: &ColumnInfo| ColumnDef { name: c.name.clone(), data_type: c.data_type.clone(), nullable: c.nullable, default: default_of(c).and(copy::same_engine_default(to, c)), comment: c.comment.clone() };

    for c in &a.columns {
        let Some(o) = column(&c.name) else {
            let mut new = def(c, &c.name);
            let mut what = format!("column {} is missing", c.name);
            // Rows that are there already need a value.
            if !new.nullable && new.default.is_none() {
                new.nullable = true;
                what.push_str(" (added allowing NULL, because rows that are there have no value for it)");
            }
            add(Action::Add, what, d.structure_sql(&b.table, &[StructureChange::AddColumn { column: new }]), false);
            continue;
        };
        let (want, have) = (wanted(c), o.data_type.clone());
        let same_type = normal_type(to, &want) == normal_type(to, &have)
            || (!same_engine && {
                let (x, y) = (types::parse(to, &want), types::parse(to, &have));
                // Text of any length is text where the engine does not mind.
                x == y || (to.base() == DriverKind::MariaDb && x == Generic::Json && y == Generic::Text) || (to.base() == DriverKind::Sqlite && std::mem::discriminant(&x) == std::mem::discriminant(&y))
            });
        let mut parts = Vec::new();
        if !same_type {
            parts.push(format!("type is {want}, here {have}"));
        }
        if c.nullable != o.nullable && !(c.primary_key && o.primary_key) {
            parts.push(if c.nullable { "allows NULL, here it does not" } else { "does not allow NULL, here it does" }.to_string());
        }
        if same_engine && !auto(c) && !auto(o) && default_of(c) != default_of(o) && !c.is_generated() && !o.is_generated() {
            let show = |d: &Option<String>| d.clone().unwrap_or_else(|| "none".into());
            parts.push(format!("default is {}, here {}", show(&default_of(c)), show(&default_of(o))));
        }
        if same_engine && c.is_generated() != o.is_generated() {
            parts.push(if c.is_generated() { "is computed, here it is not" } else { "is ordinary data, here it is computed" }.to_string());
        }
        if parts.is_empty() {
            continue;
        }
        let mut new = def(c, &o.name);
        new.comment = o.comment.clone();
        if !same_engine {
            new.default = as_is(o).default;
        }
        if same_type {
            new.data_type = have;
        }
        let sql = if c.is_generated() || o.is_generated() {
            Err(anyhow::anyhow!("a computed column has to be dropped and made again"))
        } else {
            d.structure_sql(&b.table, &[StructureChange::ModifyColumn { old: as_is(o), new }])
        };
        add(Action::Change, format!("column {}: {}", c.name, parts.join("; ")), sql, !same_type || !c.nullable);
    }
    for o in b.columns.iter().filter(|o| !a.columns.iter().any(|c| c.name.eq_ignore_ascii_case(&o.name))) {
        add(
            Action::Remove,
            format!("column {} is only in the second database", o.name),
            d.structure_sql(&b.table, &[StructureChange::DropColumn { name: o.name.clone() }]),
            true,
        );
    }

    let (ka, kb) = (a.primary_key(), b.primary_key());
    if ka.len() != kb.len() || !ka.iter().all(|k| kb.iter().any(|o| o.eq_ignore_ascii_case(k))) {
        let list = |k: &[String]| if k.is_empty() { "none".to_string() } else { k.join(", ") };
        let cols = ka.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ");
        let old = b.indexes.iter().find(|i| i.primary).map(|i| d.quote_ident(&i.name));
        let sql = match to.base() {
            DriverKind::Sqlite => Err(anyhow::anyhow!("SQLite cannot change a table's primary key; make the table again")),
            DriverKind::MySql | DriverKind::MariaDb => {
                let drop = if kb.is_empty() { vec![] } else { vec!["DROP PRIMARY KEY".to_string()] };
                let new = if ka.is_empty() { vec![] } else { vec![format!("ADD PRIMARY KEY ({cols})")] };
                Ok(vec![format!("ALTER TABLE {t} {};", [drop, new].concat().join(", "))])
            }
            _ => {
                let mut sql: Vec<String> = old.into_iter().map(|n| format!("ALTER TABLE {t} DROP CONSTRAINT {n};")).collect();
                if !ka.is_empty() {
                    sql.push(format!("ALTER TABLE {t} ADD PRIMARY KEY ({cols});"));
                }
                Ok(sql)
            }
        };
        add(Action::Change, format!("primary key is {}, here {}", list(&ka), list(&kb)), sql, false);
    }

    let plain = |s: &TableStructure, i: &IndexInfo| !i.columns.is_empty() && i.columns.iter().all(|c| s.column(c).is_some());
    let (ia, ib): (Vec<_>, Vec<_>) = (a.indexes.iter().filter(|i| !i.primary).collect(), b.indexes.iter().filter(|i| !i.primary).collect());
    // Expression and partial indexes are compared by their definition.
    let special = |i: &IndexInfo| i.definition.as_deref().map(|d| d.split(" USING ").nth(1).unwrap_or(d).to_lowercase());
    let equal = |x: &IndexInfo, y: &IndexInfo| same_index(x, y) && (!same_engine || special(x) == special(y));
    for i in ia.iter().filter(|i| !ib.iter().any(|o| equal(i, o))) {
        let kind = if i.unique { "unique index" } else { "index" };
        let sql = if plain(a, i) && special(i).is_none_or(|d| !d.contains(" where ")) {
            d.structure_sql(&b.table, &[StructureChange::AddIndex { name: i.name.clone(), columns: i.columns.clone(), unique: i.unique }])
        } else {
            Err(anyhow::anyhow!("it is more than a plain list of columns: {}", i.definition.as_deref().unwrap_or(&i.name)))
        };
        add(Action::Add, format!("{kind} {} on ({}) is missing", i.name, i.columns.join(", ")), sql, false);
    }
    for i in ib.iter().filter(|i| !ia.iter().any(|o| equal(o, i))) {
        // MySQL makes an index for each link by itself.
        if to.is_mysql() && b.foreign_keys.iter().any(|f| f.name == i.name) {
            continue;
        }
        let sql = if i.name.starts_with("sqlite_autoindex") {
            Err(anyhow::anyhow!("it belongs to a UNIQUE rule of the table, which SQLite cannot drop"))
        } else {
            d.structure_sql(&b.table, &[StructureChange::DropIndex { name: i.name.clone() }])
        };
        add(Action::Remove, format!("index {} on ({}) is only in the second database", i.name, i.columns.join(", ")), sql, false);
    }

    for f in a.foreign_keys.iter().filter(|f| !b.foreign_keys.iter().any(|o| same_link(f, o))) {
        let refs = f.ref_columns.iter().filter(|c| !c.is_empty()).map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ");
        let parent = TableRef::new(if b.table.schema.is_some() { b.table.schema.as_deref() } else { None }, &f.ref_table);
        let sql = if to.base() == DriverKind::Sqlite {
            Err(anyhow::anyhow!("SQLite can only link tables when a table is made"))
        } else {
            Ok(vec![format!(
                "ALTER TABLE {t} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({refs}){};",
                d.quote_ident(&f.name),
                f.columns.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", "),
                d.table(&parent),
                copy::fk_actions(f, to)
            )])
        };
        add(Action::Add, format!("link ({}) to {} is missing", f.columns.join(", "), f.ref_table), sql, false);
    }
    for f in b.foreign_keys.iter().filter(|f| !a.foreign_keys.iter().any(|o| same_link(o, f))) {
        let sql = match to.base() {
            DriverKind::Sqlite => Err(anyhow::anyhow!("SQLite cannot drop a link; make the table again")),
            DriverKind::MySql | DriverKind::MariaDb => Ok(vec![format!("ALTER TABLE {t} DROP FOREIGN KEY {};", d.quote_ident(&f.name))]),
            _ => Ok(vec![format!("ALTER TABLE {t} DROP CONSTRAINT {};", d.quote_ident(&f.name))]),
        };
        add(Action::Remove, format!("link ({}) to {} is only in the second database", f.columns.join(", "), f.ref_table), sql, false);
    }
}

/// The script that would make the target like the source. What can lose data
/// is there too, but commented out, unless `with_losses`.
pub fn script(diff: &StructureDiff, kind: DriverKind, source: &str, target: &str, with_losses: bool) -> String {
    let mut out = format!("-- Makes \"{target}\" like \"{source}\". Made by Quarry, which has run none of it.\n-- Read it, back up \"{target}\" first, and run it there.\n");
    // Drops of links and indexes first, so the columns they use can change.
    let rank = |d: &Difference| match d.action {
        Action::Remove if d.what.starts_with("link") => 0,
        Action::Remove if d.what.starts_with("index") => 1,
        Action::Add if d.what.starts_with("table") => 2,
        Action::Add if d.what.starts_with("column") => 3,
        Action::Add if d.what.starts_with("link") || d.what.starts_with("the new table") => 6,
        _ if ["view", "materialized", "function", "procedure"].iter().any(|k| d.what.starts_with(k)) && d.action != Action::Remove => 8,
        Action::Change => 4,
        Action::Add => 5,
        Action::Remove => 7,
    };
    let mut all: Vec<&Difference> = diff.differences.iter().collect();
    all.sort_by_key(|d| rank(d));
    // SQL Server: a view must start its batch, and a variable lasts until the end of one.
    let go = if kind == DriverKind::SqlServer { "GO\n" } else { "" };
    let first: Vec<&String> = all.iter().flat_map(|d| &d.before).collect();
    if !first.is_empty() {
        out.push_str("\n-- Dropped first, and made again below\n");
        first.iter().for_each(|s| out.push_str(&format!("{s}\n{go}")));
    }
    for d in all {
        out.push_str(&format!("\n-- {}: {}\n", d.object, d.what.replace('\n', " ")));
        if let Some(why) = &d.by_hand {
            out.push_str(&format!("-- To do by hand: {why}\n"));
        }
        for s in &d.sql {
            if d.loses_data && !with_losses {
                out.push_str("-- Can lose data, so it is commented out:\n");
                s.lines().for_each(|l| out.push_str(&format!("-- {l}\n")));
            } else {
                out.push_str(s);
                out.push('\n');
                out.push_str(go);
            }
        }
    }
    out
}

/// One row that differs.
#[derive(Clone, Debug)]
pub struct ChangedRow {
    pub key: ColumnValues,
    /// Column, value in the source, value in the target.
    pub columns: Vec<(String, Value, Value)>,
}

#[derive(Clone, Debug, Default)]
pub struct DataDiff {
    pub same: u64,
    pub changed: u64,
    pub only_source: u64,
    pub only_target: u64,
    /// The first of each, up to the limit asked for.
    pub changed_rows: Vec<ChangedRow>,
    pub missing_rows: Vec<ColumnValues>,
    pub extra_keys: Vec<ColumnValues>,
    /// Columns that are on one side only, so not compared.
    pub not_compared: Vec<String>,
    pub has_key: bool,
}

impl DataDiff {
    pub fn is_equal(&self) -> bool {
        self.changed + self.only_source + self.only_target == 0
    }

    pub fn truncated(&self) -> bool {
        self.changed > self.changed_rows.len() as u64 || self.only_source > self.missing_rows.len() as u64 || self.only_target > self.extra_keys.len() as u64
    }

    /// Statements that make the target's rows like the source's. Deletes are
    /// commented out unless `with_losses`.
    pub fn sql(&self, target: &Session, table: &TableStructure, with_losses: bool) -> String {
        let d = target.dialect();
        let mut out = String::new();
        for s in d.insert_exact(table, &self.missing_rows) {
            out.push_str(&s);
            out.push('\n');
        }
        for r in &self.changed_rows {
            let change = RowChange::Update { key: r.key.clone(), values: r.columns.iter().map(|(c, v, _)| (c.clone(), v.clone())).collect() };
            out.push_str(&d.change_sql(&table.table, &change, KeyKind::PrimaryKey));
            out.push('\n');
        }
        for k in &self.extra_keys {
            let s = d.change_sql(&table.table, &RowChange::Delete { key: k.clone() }, KeyKind::PrimaryKey);
            out.push_str(&if with_losses { format!("{s}\n") } else { format!("-- {s}\n") });
        }
        if self.truncated() {
            out.push_str(&format!(
                "-- Only the first {} rows of each kind are here. Run this, then compare again.\n",
                self.changed_rows.len().max(self.missing_rows.len()).max(self.extra_keys.len())
            ));
        }
        out
    }
}

/// Rows looked up in one query.
const LOOKUP: usize = 100;

/// Compares the rows of one table with its counterpart, matching them by the
/// primary key. Without one, whole rows are matched, in memory.
pub async fn rows(source: &Session, a: &TableRef, target: &Session, b: &TableRef, limit: usize) -> Result<DataDiff> {
    let (sa, sb) = (source.structure(a).await?, target.structure(b).await?);
    let mut out = DataDiff::default();
    let mut cols: Vec<CopyColumn> = Vec::new();
    for c in &sa.columns {
        match sb.columns.iter().find(|o| o.name.eq_ignore_ascii_case(&c.name)) {
            Some(o) => cols.push(CopyColumn { name: c.name.clone(), target: o.name.clone(), generic: shared(source.kind(), &c.data_type, target.kind(), &o.data_type), nullable: o.nullable }),
            None => out.not_compared.push(c.name.clone()),
        }
    }
    out.not_compared.extend(sb.columns.iter().filter(|o| !sa.columns.iter().any(|c| c.name.eq_ignore_ascii_case(&o.name))).map(|c| c.name.clone()));
    if cols.is_empty() {
        bail!("the two tables have no column in common");
    }
    let key: Vec<String> = sa.primary_key();
    out.has_key = !key.is_empty() && key.iter().all(|k| cols.iter().any(|c| &c.name == k));
    // The other way round, for reading the target.
    let back: Vec<CopyColumn> = cols.iter().map(|c| CopyColumn { name: c.target.clone(), target: c.name.clone(), ..c.clone() }).collect();
    let canon = |row: &[Value]| -> Vec<Option<String>> { row.iter().zip(&cols).map(|(v, c)| types::canonical(v, &c.generic)).collect() };
    let convert = |v: &Value, g: &Generic, to: DriverKind| types::convert(v.clone(), g, to).unwrap_or(Value::Null);

    if !out.has_key {
        const MOST: u64 = 200_000;
        for (s, t) in [(source, a), (target, b)] {
            if s.count(t, &[]).await? > MOST {
                bail!("{} has no primary key and more than {MOST} rows, too many to compare whole", t.qualified());
            }
        }
        let mut seen: HashMap<Vec<Option<String>>, i64> = HashMap::new();
        let mut reader = Reader::new(source, a, &cols, &[]);
        while let Some(rows) = reader.next().await? {
            for r in rows {
                *seen.entry(canon(&r)).or_default() += 1;
            }
        }
        let mut reader = Reader::new(target, b, &back, &[]);
        while let Some(rows) = reader.next().await? {
            for r in rows {
                match seen.get_mut(&canon(&r)) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        out.same += 1;
                    }
                    _ => out.only_target += 1,
                }
            }
        }
        out.only_source = seen.values().sum::<i64>() as u64;
        return Ok(out);
    }

    let at: Vec<usize> = key.iter().filter_map(|k| cols.iter().position(|c| &c.name == k)).collect();
    let key_text = |c: &[Option<String>]| -> Vec<Option<String>> { at.iter().map(|i| c[*i].clone()).collect() };
    // Every source row against the target's row with its key.
    let mut reader = Reader::new(source, a, &cols, &key);
    while let Some(page) = reader.next().await? {
        for chunk in page.chunks(LOOKUP) {
            let keys: Vec<ColumnValues> =
                chunk.iter().map(|r| at.iter().map(|&i| (cols[i].target.clone(), convert(&r[i], &cols[i].generic, target.kind()))).collect()).collect();
            let found = lookup(target, b, &back, &keys).await?;
            let mut there: HashMap<Vec<Option<String>>, Vec<Value>> = found.into_iter().map(|r| (key_text(&canon(&r)), r)).collect();
            for (r, k) in chunk.iter().zip(keys) {
                let mine = canon(r);
                let Some(other) = there.remove(&key_text(&mine)) else {
                    out.only_source += 1;
                    if out.missing_rows.len() < limit {
                        out.missing_rows.push(r.iter().zip(&cols).map(|(v, c)| (c.target.clone(), convert(v, &c.generic, target.kind()))).collect());
                    }
                    continue;
                };
                let theirs = canon(&other);
                let differ: Vec<usize> = (0..cols.len()).filter(|&i| mine[i] != theirs[i]).collect();
                if differ.is_empty() {
                    out.same += 1;
                    continue;
                }
                out.changed += 1;
                if out.changed_rows.len() < limit {
                    let columns = differ.into_iter().map(|i| (cols[i].target.clone(), convert(&r[i], &cols[i].generic, target.kind()), other[i].clone())).collect();
                    out.changed_rows.push(ChangedRow { key: k, columns });
                }
            }
        }
    }
    // The target's rows whose key the source does not have.
    let key_cols: Vec<CopyColumn> = at.iter().map(|&i| back[i].clone()).collect();
    let key_back: Vec<CopyColumn> = at.iter().map(|&i| cols[i].clone()).collect();
    let target_key: Vec<String> = key_cols.iter().map(|c| c.name.clone()).collect();
    let mut reader = Reader::new(target, b, &key_cols, &target_key);
    let canon_key = |row: &[Value]| -> Vec<Option<String>> { row.iter().zip(&key_cols).map(|(v, c)| types::canonical(v, &c.generic)).collect() };
    while let Some(page) = reader.next().await? {
        for chunk in page.chunks(LOOKUP) {
            let keys: Vec<ColumnValues> = chunk.iter().map(|r| r.iter().zip(&key_back).map(|(v, c)| (c.name.clone(), convert(v, &c.generic, source.kind()))).collect()).collect();
            let found: HashSet<Vec<Option<String>>> = lookup(source, a, &key_back, &keys).await?.iter().map(|r| canon_key(r)).collect();
            for r in chunk.iter().filter(|r| !found.contains(&canon_key(r))) {
                out.only_target += 1;
                if out.extra_keys.len() < limit {
                    out.extra_keys.push(key_cols.iter().map(|c| c.name.clone()).zip(r.iter().cloned()).collect());
                }
            }
        }
    }
    Ok(out)
}

/// What both columns hold, as closely as both can keep it.
fn shared(a: DriverKind, ta: &str, b: DriverKind, tb: &str) -> Generic {
    use Generic::*;
    let (x, y) = (types::parse(a, ta), types::parse(b, tb));
    match (x, y) {
        // The one with fewer digits decides.
        (Time(p), Time(q)) => Time(p.min(q)),
        (DateTime(p), DateTime(q)) => DateTime(p.min(q)),
        (DateTimeTz(p) | DateTime(p), DateTimeTz(q)) | (DateTimeTz(p), DateTime(q)) => DateTimeTz(p.min(q)),
        (Float32, _) | (_, Float32) => Float32,
        (Bool, _) | (_, Bool) => Bool,
        (Json, _) | (_, Json) => Json,
        (Uuid, _) | (_, Uuid) => Uuid,
        (Char(n), _) | (_, Char(n)) => Char(n),
        (Bytes(n), _) | (_, Bytes(n)) => Bytes(n),
        (Decimal(p), _) | (_, Decimal(p)) => Decimal(p),
        (x @ (Date | Time(_) | DateTime(_) | DateTimeTz(_)), _) => x,
        (_, y @ (Date | Time(_) | DateTime(_) | DateTimeTz(_))) => y,
        (x, _) => x,
    }
}

async fn lookup(s: &Session, table: &TableRef, columns: &[CopyColumn], keys: &[ColumnValues]) -> Result<Vec<Vec<Value>>> {
    let d = s.dialect();
    let any = keys.iter().map(|k| format!("({})", d.where_key(k))).collect::<Vec<_>>().join(" OR ");
    let select = columns.iter().map(|c| copy::select_expr(d, c)).collect::<Vec<_>>().join(", ");
    Ok(s.driver().execute(&format!("SELECT {select} FROM {} WHERE {any}", d.table(table))).await?.rows)
}
