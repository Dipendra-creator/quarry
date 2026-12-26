//! The workbench: a SQLite file of Quarry's own where results of any
//! connection, and data files, become tables that can be joined.

use std::path::Path;

use anyhow::{Context as _, Result};

use crate::model::{ConnectionConfig, DriverKind};
use crate::newtable::{Sheet, columns_for, table_name};
use crate::query::QueryResult;
use crate::schema::TableRef;
use crate::session::Session;

pub const ID: &str = "workbench";
/// Rows that one table takes at most; more would fill the memory.
pub const MOST: usize = 500_000;
/// Where each table came from, for the user to look up too.
const SOURCES: &str = "workbench_sources";

pub fn config() -> ConnectionConfig {
    let mut c = ConnectionConfig::new(DriverKind::Sqlite);
    c.id = ID.into();
    c.name = "Workbench".into();
    c.file_path = crate::store::config_dir().join("workbench.db").to_string_lossy().into();
    c
}

/// A result as a table to be made. Two columns can have the same name in a
/// result, but not in a table.
pub fn sheet(name: &str, r: QueryResult) -> Sheet {
    let mut columns: Vec<String> = vec![];
    for (i, c) in r.columns.iter().enumerate() {
        let base = if c.name.trim().is_empty() || c.name == "?column?" { format!("column_{}", i + 1) } else { c.name.clone() };
        let taken = |n: &str| columns.iter().any(|o| o.eq_ignore_ascii_case(n));
        let name = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}_{n}"))).find(|n| !taken(n)).unwrap_or(base);
        columns.push(name);
    }
    Sheet { name: name.into(), columns, rows: r.rows }
}

/// Puts a table into the workbench. One that came from the same place under
/// the same name is replaced; one from elsewhere stays, and this one gets
/// another name. Returns the name.
pub async fn add(config: &ConnectionConfig, sheet: &Sheet, from: &str) -> Result<String> {
    if !Path::new(&config.file_path).exists() {
        if let Some(dir) = Path::new(&config.file_path).parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::File::create(&config.file_path).context("the workbench file cannot be made")?;
    }
    // A connection of its own: the one in a window may be read only.
    let s = Session::connect(config.clone()).await?;
    s.set_read_only(false).await?;
    let d = s.dialect();
    let run = async |sql: String| s.driver().execute(&sql).await;
    run(format!("CREATE TABLE IF NOT EXISTS {SOURCES} (table_name TEXT PRIMARY KEY, came_from TEXT NOT NULL, read_at TEXT NOT NULL, row_count INTEGER NOT NULL)")).await?;
    let there: Vec<(String, String)> = run(format!("SELECT m.name, COALESCE(s.came_from, '') FROM sqlite_master m LEFT JOIN {SOURCES} s ON s.table_name = m.name WHERE m.type IN ('table', 'view')"))
        .await?
        .rows
        .iter()
        .map(|r| (r[0].display(), r[1].display()))
        .collect();
    let base = table_name(&sheet.name);
    let free = |n: &String| there.iter().find(|t| t.0.eq_ignore_ascii_case(n)).is_none_or(|t| t.1 == from);
    let name = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}_{n}"))).find(free).unwrap_or(base);
    // The old one goes only when the new one is complete.
    let new = TableRef::new(None, &format!("{name}__new"));
    run(format!("DROP TABLE IF EXISTS {}", d.table(&new))).await?;
    s.create_table(&new, &columns_for(sheet, DriverKind::Sqlite), Some(sheet)).await?;
    let t = TableRef::new(None, &name);
    s.batch(&[
        format!("DROP TABLE IF EXISTS {}", d.table(&t)),
        format!("ALTER TABLE {} RENAME TO {}", d.table(&new), d.quote_ident(&name)),
        format!(
            "INSERT OR REPLACE INTO {SOURCES} VALUES ({}, {}, {}, {})",
            d.string_literal(&name),
            d.string_literal(from),
            d.string_literal(&chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
            sheet.rows.len()
        ),
    ])
    .await?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::ResultColumn;
    use crate::value::Value;

    fn result(columns: &[&str], rows: Vec<Vec<Value>>) -> QueryResult {
        QueryResult { columns: columns.iter().map(|c| ResultColumn { name: c.to_string(), ..Default::default() }).collect(), rows, ..Default::default() }
    }

    #[tokio::test]
    async fn joins_what_came_from_different_places() {
        let mut c = config();
        c.id = "wb-test".into();
        c.file_path = std::env::temp_dir().join(format!("quarry-wb-{}.db", uuid::Uuid::new_v4())).to_string_lossy().into();
        let orders = |total: i64| sheet("Orders 2026", result(&["id", "customer", "id"], vec![vec![Value::Int(1), "7".into(), Value::Int(9)], vec![Value::Int(2), "8".into(), Value::Int(total)]]));
        let people = sheet("people", result(&["id", "name"], vec![vec![Value::Int(7), "Ann".into()], vec![Value::Int(8), "Bob".into()]]));
        assert_eq!(add(&c, &orders(5), "Shop: orders").await.unwrap(), "orders_2026");
        assert_eq!(add(&c, &people, "people.csv").await.unwrap(), "people");
        // The same place again replaces it, another place does not.
        assert_eq!(add(&c, &orders(6), "Shop: orders").await.unwrap(), "orders_2026");
        assert_eq!(add(&c, &orders(7), "Other: orders").await.unwrap(), "orders_2026_2");
        let s = Session::connect(c.clone()).await.unwrap();
        let r = s.execute("SELECT p.name, o.id_2 FROM orders_2026 o JOIN people p ON p.id = o.customer ORDER BY o.id").await.unwrap();
        assert_eq!(r.rows, [vec![Value::from("Ann"), Value::Int(9)], vec!["Bob".into(), Value::Int(6)]]);
        let from = s.execute("SELECT table_name, came_from, row_count FROM workbench_sources ORDER BY 1").await.unwrap().rows;
        assert_eq!((from.len(), from[1][1].display(), from[1][2].display()), (3, "Other: orders".into(), "2".into()));
        assert_eq!(s.list_items(None).await.unwrap().len(), 4, "nothing half done is left");
        drop(s);
        // Windows may hold on to it a moment longer.
        let _ = std::fs::remove_file(&c.file_path);
    }
}
