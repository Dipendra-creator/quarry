//! What a cell can be set to, where that is a list: a yes or no, the labels
//! of an enum, and the rows of the table that a foreign key points to.

use anyhow::Result;

use crate::model::DriverKind;
use crate::query::{BrowseRequest, Sort};
use crate::schema::{ColumnInfo, TableRef, TableStructure};
use crate::session::Session;
use crate::types::{Generic, parse};
use crate::value::Value;

/// Rows of a referenced table that are offered.
pub const MOST: u32 = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: Value,
    /// Says which row it is, for a reference.
    pub about: String,
}

/// Whether [`Session::choices`] is worth asking.
pub fn may_have(kind: DriverKind, column: &ColumnInfo) -> bool {
    column.references.is_some()
        || match parse(kind, &column.data_type) {
            Generic::Bool | Generic::Enum(_) => true,
            // An enum has a name of its own there.
            Generic::Other(t) => kind.is_postgres() && !t.ends_with(']') && !t.contains('('),
            _ => false,
        }
}

/// The column that tells people which row it is.
fn telling(s: &TableStructure, key: &str) -> Option<String> {
    let text = |c: &&ColumnInfo| {
        let t = c.data_type.to_lowercase();
        c.name != key && (t.contains("char") || t.contains("text"))
    };
    let named = ["name", "title", "label", "full_name", "username", "email", "slug", "code"];
    let by_name = named.iter().find_map(|n| s.columns.iter().find(|c| c.name.eq_ignore_ascii_case(n)));
    by_name.filter(|c| c.name != key).or_else(|| s.columns.iter().find(text)).map(|c| c.name.clone())
}

impl Session {
    /// Empty where the column takes anything.
    pub async fn choices(&self, structure: &TableStructure, column: &str) -> Result<Vec<Choice>> {
        let Some(info) = structure.column(column) else { return Ok(vec![]) };
        let plain = |v: Value| Choice { value: v, about: String::new() };
        let mut out = match self.referenced(structure, column).await? {
            Some(rows) => rows,
            None => match parse(self.kind(), &info.data_type) {
                Generic::Bool => vec![plain(Value::Bool(true)), plain(Value::Bool(false))],
                Generic::Enum(labels) if !labels.is_empty() => labels.into_iter().map(|l| plain(l.into())).collect(),
                _ if self.kind().is_postgres() => self.pg_enum(&structure.table, column).await?.into_iter().map(plain).collect(),
                _ => vec![],
            },
        };
        if info.nullable && !out.is_empty() {
            out.insert(0, plain(Value::Null));
        }
        Ok(out)
    }

    async fn referenced(&self, structure: &TableStructure, column: &str) -> Result<Option<Vec<Choice>>> {
        let found = structure.foreign_keys.iter().find_map(|f| f.columns.iter().position(|c| c == column).map(|i| (f, i)));
        let Some((fk, i)) = found else { return Ok(None) };
        let table = TableRef::new(fk.ref_schema.as_deref().or(structure.table.schema.as_deref()), &fk.ref_table);
        let key = fk.ref_columns[i].clone();
        let about = telling(&self.structure(&table).await?, &key);
        let request = BrowseRequest {
            table,
            filters: vec![],
            sort: vec![Sort { column: about.clone().unwrap_or(key.clone()), descending: false }],
            limit: MOST,
            offset: 0,
            columns: std::iter::once(key).chain(about).collect(),
        };
        let rows = self.browse(&request).await?.rows;
        Ok(Some(
            rows.into_iter()
                .map(|mut r| {
                    let about = if r.len() > 1 { r.remove(1).as_edit_text().unwrap_or_default() } else { String::new() };
                    Choice { value: r.remove(0), about }
                })
                .collect(),
        ))
    }

    /// The labels of a column's PostgreSQL enum; none for another type.
    pub(crate) async fn enum_labels(&self, table: &TableRef, column: &str) -> Result<Vec<String>> {
        Ok(self.pg_enum(table, column).await?.iter().map(Value::display).collect())
    }

    async fn pg_enum(&self, table: &TableRef, column: &str) -> Result<Vec<Value>> {
        let d = self.dialect();
        let sql = format!(
            "SELECT e.enumlabel::text FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_enum e ON e.enumtypid = a.atttypid \
             WHERE a.attrelid = {}::regclass AND a.attname = {} ORDER BY e.enumsortorder",
            d.literal(&d.table(table).into()),
            d.literal(&column.into())
        );
        Ok(self.driver().execute(&sql).await?.rows.into_iter().filter_map(|mut r| r.pop()).collect())
    }
}
