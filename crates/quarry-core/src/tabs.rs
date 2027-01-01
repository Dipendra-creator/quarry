//! The tabs that were open on a connection, so that they come back with it.
//! One file per connection, readable by its owner only: a tab can hold SQL
//! that was never saved anywhere else.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::query::Filter;
use crate::schema::Item;
use crate::store::{config_dir, read_json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpenTab {
    Sql {
        title: String,
        sql: String,
        /// Of a query in the Queries list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved_id: Option<String>,
        /// The file it is kept in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<PathBuf>,
        /// It has text that the file does not have yet.
        #[serde(default)]
        edited: bool,
    },
    /// A table, or with `documents` a collection or key shown as JSON.
    Rows {
        item: Item,
        #[serde(default)]
        filters: Vec<Filter>,
        #[serde(default)]
        documents: bool,
    },
}

/// Group metadata shares the old tab object, so older sessions still load.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    #[serde(flatten)]
    pub content: OpenTab,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenTabs {
    /// Tables belong to it; another database has its own.
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
}

/// An id is a UUID; a hand-written one must not lead out of the folder.
pub(crate) fn file_name(connection: &str) -> String {
    let name: String = connection.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    format!("{name}.json")
}

/// Writes a file that only its owner can read, all of it or nothing.
pub(crate) fn write_private(to: &Path, text: &str) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = to.with_extension("json.tmp");
    let _ = std::fs::remove_file(&part);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(&part)?, text.as_bytes())?;
    std::fs::rename(&part, to)?;
    Ok(())
}

fn path(dir: &Path, connection: &str) -> PathBuf {
    dir.join("tabs").join(file_name(connection))
}

impl OpenTabs {
    pub fn load(connection: &str) -> Self {
        Self::load_in(&config_dir(), connection)
    }

    pub fn save(&self, connection: &str) -> Result<()> {
        self.save_in(&config_dir(), connection)
    }

    pub fn forget(connection: &str) {
        let _ = std::fs::remove_file(path(&config_dir(), connection));
    }

    fn load_in(dir: &Path, connection: &str) -> Self {
        // A file that cannot be read is not worth an error at connecting.
        read_json(&path(dir, connection)).unwrap_or_default()
    }

    fn save_in(&self, dir: &Path, connection: &str) -> Result<()> {
        let to = path(dir, connection);
        if self.tabs.is_empty() {
            let _ = std::fs::remove_file(&to);
            return Ok(());
        }
        write_private(&to, &serde_json::to_string_pretty(self)?)
    }

    /// The tabs to open again on `database`. SQL fits any database, a table
    /// only its own.
    pub fn on(mut self, database: &str) -> Self {
        if self.database != database {
            // Two identical SQL tabs may be in the same group. Track their positions.
            let sql = |t: &SavedTab| matches!(t.content, OpenTab::Sql { .. });
            self.active = if self.tabs.get(self.active).is_some_and(sql) {
                self.tabs[..self.active].iter().filter(|t| sql(t)).count()
            } else {
                0
            };
            self.tabs.retain(sql);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ItemKind, TableRef};

    #[test]
    fn ungrouped_sessions_keep_the_original_format() {
        let json = serde_json::json!({"kind":"sql","title":"Report","sql":"SELECT 1","edited":false});
        let t: SavedTab = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(t.group, None);
        assert_eq!(serde_json::to_value(t).unwrap(), json);
    }

    #[test]
    fn come_back() {
        let dir = std::env::temp_dir().join(format!("quarry_tabs_{}", std::process::id()));
        let sql = |s: &str| OpenTab::Sql { title: "SQL Query".into(), sql: s.into(), saved_id: None, file: None, edited: false };
        let table = OpenTab::Rows {
            item: Item { table: TableRef { schema: Some("public".into()), name: "users".into() }, kind: ItemKind::Table, comment: None },
            filters: vec![],
            documents: false,
        };
        let group = |content| SavedTab { content, group: Some("Report".to_string()) };
        let open = OpenTabs { database: "shop".into(), active: 2, tabs: vec![group(table), group(sql("select 'é'")), group(sql("select 'é'"))] };
        open.save_in(&dir, "../a b").unwrap();
        assert_eq!(OpenTabs::load_in(&dir, "../a b"), open);
        assert!(dir.join("tabs/___a_b.json").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("tabs/___a_b.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(open.clone().on("shop"), open);
        let other = open.clone().on("other");
        assert_eq!((other.tabs.len(), other.active), (2, 1));
        OpenTabs::default().save_in(&dir, "../a b").unwrap();
        assert_eq!(OpenTabs::load_in(&dir, "../a b"), OpenTabs::default());
        std::fs::write(dir.join("tabs/x.json"), "{ not json").unwrap();
        assert_eq!(OpenTabs::load_in(&dir, "x"), OpenTabs::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
