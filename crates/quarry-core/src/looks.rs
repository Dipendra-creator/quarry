//! How each table was left: the widths of columns that were set by hand, and
//! the order of the rows. One file per connection, like [`crate::tabs`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::query::Sort;
use crate::schema::TableRef;
use crate::store::{config_dir, read_json};
use crate::tabs::{file_name, write_private};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableLook {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub widths: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort: Vec<Sort>,
    /// Columns that stay at the left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
}

type Looks = BTreeMap<String, TableLook>;

/// More tables than anyone arranges by hand; old names go first.
const MOST: usize = 500;

fn path(dir: &Path, connection: &str) -> PathBuf {
    dir.join("tables").join(file_name(connection))
}

fn key(database: &str, table: &TableRef) -> String {
    format!("{database}/{}", table.qualified())
}

impl TableLook {
    pub fn load(connection: &str, database: &str, table: &TableRef) -> Self {
        Self::load_in(&config_dir(), connection, database, table)
    }

    pub fn save(&self, connection: &str, database: &str, table: &TableRef) -> Result<()> {
        self.save_in(&config_dir(), connection, database, table)
    }

    pub fn forget(connection: &str) {
        let _ = std::fs::remove_file(path(&config_dir(), connection));
    }

    fn load_in(dir: &Path, connection: &str, database: &str, table: &TableRef) -> Self {
        // A file that cannot be read is not worth an error at opening a table.
        read_json::<Looks>(&path(dir, connection)).unwrap_or_default().remove(&key(database, table)).unwrap_or_default()
    }

    fn save_in(&self, dir: &Path, connection: &str, database: &str, table: &TableRef) -> Result<()> {
        let to = path(dir, connection);
        let mut all: Looks = read_json(&to).unwrap_or_default();
        let key = key(database, table);
        if *self == Self::default() {
            if all.remove(&key).is_none() {
                return Ok(());
            }
        } else {
            all.insert(key.clone(), self.clone());
        }
        while all.len() > MOST {
            let Some(first) = all.keys().find(|k| **k != key).cloned() else { break };
            all.remove(&first);
        }
        write_private(&to, &serde_json::to_string_pretty(&all)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_as_it_was() {
        let dir = std::env::temp_dir().join(format!("quarry_looks_{}", std::process::id()));
        let (a, b) = (TableRef::new(Some("public"), "orders"), TableRef::new(Some("old"), "orders"));
        let look = TableLook { widths: [("note".to_string(), 320.)].into(), sort: vec![Sort { column: "id".into(), descending: true }], pinned: vec!["id".into()], hidden: vec!["secret".into()] };
        look.save_in(&dir, "c/1", "shop", &a).unwrap();
        assert_eq!(TableLook::load_in(&dir, "c/1", "shop", &a), look);
        for (c, d, t) in [("c/1", "shop", &b), ("c/1", "other", &a), ("c2", "shop", &a)] {
            assert_eq!(TableLook::load_in(&dir, c, d, t), TableLook::default());
        }
        // Back to how it is by itself: nothing is kept.
        TableLook::default().save_in(&dir, "c/1", "shop", &a).unwrap();
        assert_eq!(std::fs::read_to_string(path(&dir, "c/1")).unwrap(), "{}");
        std::fs::write(path(&dir, "c/1"), "not json").unwrap();
        assert_eq!(TableLook::load_in(&dir, "c/1", "shop", &a), TableLook::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
