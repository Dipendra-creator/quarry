//! A backup as an SQL script, written by Quarry itself: for engines whose own
//! tool is missing, and for SQL Server and CockroachDB, whose own backups are
//! written on the server. It holds the tables with their rows, indexes and
//! links, and the views, functions and procedures. It does not hold triggers,
//! users or permissions.

use std::io::Write;
use std::path::Path;

use anyhow::{Context as _, Result, bail};

use crate::copy::{self, IfExists, Options, Reader};
use crate::model::DriverKind;
use crate::schema::{Item, ItemKind};
use crate::session::Session;

/// Rows in one INSERT.
const ROWS: usize = 200;

/// Writes the current database (every schema of it, on engines that have
/// them) to `path`. Returns notes on what is not in the file.
pub async fn write(s: &Session, path: &Path, progress: &(dyn Fn(String) + Send + Sync)) -> Result<Vec<String>> {
    if !s.kind().is_relational() {
        bail!("{} has no SQL to write a script in", s.kind().label());
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).with_context(|| format!("could not write {}", path.display()))?);
    let kind = s.kind();
    let mssql = kind == DriverKind::SqlServer;
    let d = s.dialect();
    let schemas: Vec<Option<String>> = if kind.has_schemas() { s.driver().list_schemas(false).await?.into_iter().map(Some).collect() } else { vec![None] };
    let mut notes = vec!["triggers, users and permissions are not in the file".to_string()];
    let line = |file: &mut std::io::BufWriter<std::fs::File>, sql: &str| -> Result<()> {
        writeln!(file, "{};", sql.trim_end().trim_end_matches(';'))?;
        if mssql {
            writeln!(file, "GO")?;
        }
        Ok(())
    };
    writeln!(file, "-- {} database {}, written by Quarry on {}", kind.label(), s.database(), chrono::Local::now().format("%Y-%m-%d %H:%M:%S"))?;
    writeln!(file, "-- Run it in an empty database.")?;
    match kind.base() {
        DriverKind::MySql | DriverKind::MariaDb => {
            s.driver().execute("SET time_zone = '+00:00'").await?;
            line(&mut file, "SET NAMES utf8mb4")?;
            line(&mut file, "SET time_zone = '+00:00'")?;
            line(&mut file, "SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_AUTO_VALUE_ON_ZERO')")?;
            line(&mut file, "SET FOREIGN_KEY_CHECKS = 0")?;
        }
        DriverKind::Sqlite => line(&mut file, "PRAGMA foreign_keys = OFF")?,
        _ => {}
    }

    let mut tables = Vec::new();
    let mut modules: Vec<Item> = Vec::new();
    for schema in &schemas {
        for i in s.driver().list_items(schema.as_deref()).await? {
            match i.kind {
                ItemKind::Table => tables.push(i.table),
                ItemKind::View | ItemKind::MaterializedView | ItemKind::Function | ItemKind::Procedure => modules.push(i),
                ItemKind::Sequence => {}
                _ => {}
            }
        }
    }
    for schema in schemas.iter().flatten().filter(|x| Some(x.as_str()) != kind.default_schema()) {
        let q = d.quote_ident(schema);
        line(&mut file, &if mssql { format!("CREATE SCHEMA {q}") } else { format!("CREATE SCHEMA IF NOT EXISTS {q}") })?;
    }
    copy::snapshot(s, true).await;
    let options = Options { target_schema: None, if_exists: IfExists::Append, rows: true };
    let plan = copy::plan_script(s, &tables, &options).await?;
    if let Some(t) = plan.tables.iter().find(|t| t.blocked.is_some()) {
        bail!("{}: {}", t.source.qualified(), t.blocked.as_deref().unwrap_or_default());
    }
    for t in &plan.tables {
        notes.extend(t.notes.iter().map(|n| format!("{}: {n}", t.source.qualified())));
    }
    for t in &plan.types {
        line(&mut file, t)?;
    }
    for (i, t) in plan.tables.iter().enumerate() {
        progress(format!("{} ({} of {})", t.source.qualified(), i + 1, plan.tables.len()));
        writeln!(file, "\n-- {}", t.source.qualified())?;
        for sql in &t.create {
            line(&mut file, sql)?;
        }
        let name = d.table(&t.target);
        if t.identity && t.rows > 0 {
            line(&mut file, &format!("SET IDENTITY_INSERT {name} ON"))?;
        }
        let columns: Vec<String> = t.columns.iter().map(|c| c.target.clone()).collect();
        let mut reader = Reader::new(s, &t.source, &t.columns, &t.key);
        while let Some(rows) = reader.next().await? {
            for chunk in rows.chunks(ROWS) {
                line(&mut file, &d.insert_many(&t.target, &columns, false, chunk))?;
            }
        }
        if t.identity && t.rows > 0 {
            line(&mut file, &format!("SET IDENTITY_INSERT {name} OFF"))?;
        }
        for sql in &t.after_rows {
            line(&mut file, sql)?;
        }
    }
    for t in &plan.tables {
        for sql in t.indexes.iter().chain(&t.foreign_keys) {
            line(&mut file, sql)?;
        }
    }
    let (made, missing) = definitions(s, &modules).await;
    notes.extend(missing.into_iter().map(|m| format!("{m} (not in the file)")));
    for (_, ddl) in made {
        writeln!(file)?;
        line(&mut file, &ddl)?;
    }
    copy::snapshot(s, false).await;
    if kind.is_mysql() {
        line(&mut file, "SET FOREIGN_KEY_CHECKS = 1")?;
    }
    writeln!(file, "\n-- End of the backup")?;
    file.flush()?;
    file.get_ref().sync_all()?;
    Ok(notes)
}

/// The definitions of views, functions and procedures, those that others name
/// first, and why some could not be read.
pub(crate) async fn definitions(s: &Session, items: &[Item]) -> (Vec<(Item, String)>, Vec<String>) {
    let (mut left, mut missing) = (Vec::new(), Vec::new());
    for i in items {
        match s.driver().ddl(i).await {
            Ok(ddl) => left.push((i.clone(), ddl)),
            Err(e) => missing.push(format!("{}: {e:#}", i.table.qualified())),
        }
    }
    let mut out: Vec<(Item, String)> = Vec::new();
    while !left.is_empty() {
        let names: Vec<String> = left.iter().map(|(i, _)| i.name().to_lowercase()).collect();
        let waits = |(i, ddl): &(Item, String)| {
            let (me, text) = (i.name().to_lowercase(), ddl.to_lowercase());
            names.iter().any(|n| *n != me && text.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == n))
        };
        // Two that name each other cannot be ordered; take the first.
        let at = left.iter().position(|m| !waits(m)).unwrap_or(0);
        out.push(left.remove(at));
    }
    (out, missing)
}

/// Makes the source's views, functions and procedures in the target, for a
/// whole database's move between databases of one engine. Returns those made,
/// and those left to do by hand with the reason.
pub async fn copy_modules(source: &Session, target: &Session, source_schema: Option<&str>, target_schema: Option<&str>) -> Result<(Vec<String>, Vec<String>)> {
    let items: Vec<Item> = source
        .list_items(source_schema)
        .await?
        .into_iter()
        .filter(|i| matches!(i.kind, ItemKind::View | ItemKind::MaterializedView | ItemKind::Function | ItemKind::Procedure))
        .collect();
    if source.kind().base() != target.kind().base() {
        let why = format!("{} and {} write them differently", source.kind().label(), target.kind().label());
        return Ok((vec![], items.iter().map(|i| format!("{} {}: {why}", i.kind.section().trim_end_matches('s').to_lowercase(), i.name())).collect()));
    }
    target.ensure_writable()?;
    let (from, to) = (source_schema.map(str::to_string).or(source.schema()), target_schema.map(str::to_string).or(target.schema()));
    let there: Vec<String> = target.list_items(target_schema).await?.iter().map(|i| i.name().to_lowercase()).collect();
    let (definitions, mut left) = definitions(source, &items).await;
    let mut made = Vec::new();
    for (i, ddl) in definitions {
        let name = i.name().to_string();
        if there.contains(&name.to_lowercase()) {
            left.push(format!("{name}: something with this name is already there"));
        } else if from != to {
            left.push(format!("{name}: its definition names the schema {}", from.clone().unwrap_or_default()));
        } else {
            // MySQL's name the account that made them, which may not exist there.
            let ddl = if source.kind().is_mysql() { without_definer(&ddl) } else { ddl };
            match target.driver().execute(ddl.trim_end().trim_end_matches(';')).await {
                Ok(_) => made.push(name),
                Err(e) => left.push(format!("{name}: {e:#}")),
            }
        }
    }
    Ok((made, left))
}

/// "CREATE DEFINER=`root`@`%` VIEW" → "CREATE VIEW".
fn without_definer(ddl: &str) -> String {
    let Some(at) = ddl.find("DEFINER=") else { return ddl.to_string() };
    let rest = &ddl[at..];
    let mut quoted = false;
    let end = rest.find(|c: char| {
        quoted ^= c == '`';
        c == ' ' && !quoted
    });
    match end {
        Some(end) => format!("{}{}", &ddl[..at], &rest[end + 1..]),
        None => ddl.to_string(),
    }
}
