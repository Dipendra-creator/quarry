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
    if !s.kind().is_sql() {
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
    // A view may read another one, so those named by others go first.
    let mut left: Vec<(String, String)> = Vec::new();
    for i in &modules {
        match s.driver().ddl(i).await {
            Ok(ddl) => left.push((i.name().to_lowercase(), ddl)),
            Err(e) => notes.push(format!("{} is not in the file: {e:#}", i.table.qualified())),
        }
    }
    while !left.is_empty() {
        let names: Vec<String> = left.iter().map(|(n, _)| n.clone()).collect();
        let waits = |(name, ddl): &(String, String)| {
            let text = ddl.to_lowercase();
            names.iter().any(|n| n != name && text.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == n))
        };
        let at = left.iter().position(|m| !waits(m)).unwrap_or(0);
        let (_, ddl) = left.remove(at);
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
