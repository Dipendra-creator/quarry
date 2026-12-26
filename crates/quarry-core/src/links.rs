//! The foreign keys of a whole schema in one question: which tables point to
//! which. For writing joins, and for finding the rows that belong to a row.

use anyhow::Result;

use crate::model::DriverKind;
use crate::query::{Filter, FilterOp};
use crate::schema::TableRef;
use crate::session::Session;
use crate::value::Value;

/// `table.columns` point to `ref_table.ref_columns`.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub name: String,
    pub table: TableRef,
    pub columns: Vec<String>,
    pub ref_table: TableRef,
    pub ref_columns: Vec<String>,
}

/// Rows of another table that point to a row.
#[derive(Clone, Debug)]
pub struct Linked {
    pub link: Link,
    /// Finds them.
    pub filters: Vec<Filter>,
}

/// More are not counted.
pub const COUNT_TO: u64 = 1000;

impl Session {
    /// The links from and to the tables of a schema.
    pub async fn links(&self, schema: Option<&str>) -> Result<Vec<Link>> {
        let schema = schema.map(str::to_string).or_else(|| self.schema());
        let named = |default: &str| self.dialect().string_literal(schema.as_deref().unwrap_or(default));
        // Name, schema, table, column, schema and table and column pointed to.
        let sql = match self.kind().base() {
            DriverKind::Postgres => format!(
                "SELECT con.conname::text, n.nspname::text, c.relname::text, a.attname::text, nf.nspname::text, cf.relname::text, af.attname::text \
                 FROM pg_constraint con \
                 JOIN pg_class c ON c.oid = con.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_class cf ON cf.oid = con.confrelid JOIN pg_namespace nf ON nf.oid = cf.relnamespace \
                 CROSS JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY k(a, b, o) \
                 JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.a \
                 JOIN pg_attribute af ON af.attrelid = con.confrelid AND af.attnum = k.b \
                 WHERE con.contype = 'f' AND con.conparentid = 0 AND {0} IN (n.nspname, nf.nspname) ORDER BY 2, 3, 1, k.o",
                named("public")
            ),
            DriverKind::MySql | DriverKind::MariaDb => "SELECT CONSTRAINT_NAME, NULL, TABLE_NAME, COLUMN_NAME, NULLIF(REFERENCED_TABLE_SCHEMA, DATABASE()), REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                 FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA = DATABASE() AND REFERENCED_TABLE_NAME IS NOT NULL ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION"
                .into(),
            DriverKind::SqlServer => format!(
                "SELECT fk.name, SCHEMA_NAME(t.schema_id), t.name, c.name, SCHEMA_NAME(rt.schema_id), rt.name, rc.name \
                 FROM sys.foreign_keys fk JOIN sys.foreign_key_columns k ON k.constraint_object_id = fk.object_id \
                 JOIN sys.tables t ON t.object_id = fk.parent_object_id JOIN sys.tables rt ON rt.object_id = fk.referenced_object_id \
                 JOIN sys.columns c ON c.object_id = k.parent_object_id AND c.column_id = k.parent_column_id \
                 JOIN sys.columns rc ON rc.object_id = k.referenced_object_id AND rc.column_id = k.referenced_column_id \
                 WHERE {0} IN (SCHEMA_NAME(t.schema_id), SCHEMA_NAME(rt.schema_id)) ORDER BY 2, 3, 1, k.constraint_column_id",
                named("dbo")
            ),
            // Without a column it points to the primary key.
            DriverKind::Sqlite => "SELECT 'fk' || f.id, NULL, m.name, f.\"from\", NULL, f.\"table\", \
                 COALESCE(f.\"to\", (SELECT p.name FROM pragma_table_info(f.\"table\") p WHERE p.pk = f.seq + 1)) \
                 FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f WHERE m.type = 'table' ORDER BY m.name, f.id, f.seq"
                .into(),
            _ => return Ok(vec![]),
        };
        let r = self.driver().execute(&sql).await?;
        let mut out: Vec<Link> = vec![];
        for row in r.rows {
            let text = |i: usize| row.get(i).and_then(|v| v.as_edit_text()).filter(|t| !t.is_empty());
            let (Some(name), Some(t), Some(c), Some(rt), Some(rc)) = (text(0), text(2), text(3), text(5), text(6)) else { continue };
            let table = TableRef { schema: text(1), name: t };
            match out.last_mut() {
                Some(l) if l.name == name && l.table == table => {
                    l.columns.push(c);
                    l.ref_columns.push(rc);
                }
                _ => out.push(Link { name, table, columns: vec![c], ref_table: TableRef { schema: text(4), name: rt }, ref_columns: vec![rc] }),
            }
        }
        Ok(out)
    }

    /// The tables whose rows can point to a row of `table`, and how to find
    /// those that do.
    pub async fn linked(&self, table: &TableRef, columns: &[String], row: &[Value]) -> Result<Vec<Linked>> {
        let same = |t: &TableRef| t.name == table.name && (t.schema == table.schema || t.schema.is_none() || table.schema.is_none());
        let value = |c: &String| columns.iter().position(|x| x == c).and_then(|i| row.get(i)).filter(|v| !v.is_null());
        let links = self.links(table.schema.as_deref()).await?.into_iter().filter(|l| same(&l.ref_table));
        Ok(links
            .filter_map(|link| {
                let filters = link.columns.iter().zip(&link.ref_columns).map(|(c, r)| Some(Filter { column: c.clone(), op: FilterOp::Eq, value: value(r)?.display(), enabled: true }));
                Some(Linked { filters: filters.collect::<Option<_>>()?, link })
            })
            .collect())
    }

    /// How many rows `filters` find, counted up to [`COUNT_TO`] and one more.
    pub async fn count_some(&self, table: &TableRef, filters: &[Filter]) -> Result<u64> {
        let d = self.dialect();
        let (t, filter) = (d.table(table), d.where_clause(filters, &[]));
        let most = COUNT_TO + 1;
        let sql = match self.kind().base() {
            DriverKind::SqlServer => format!("SELECT COUNT(*) FROM (SELECT TOP ({most}) 1 AS n FROM {t}{filter}) x"),
            _ => format!("SELECT COUNT(*) FROM (SELECT 1 AS n FROM {t}{filter} LIMIT {most}) x"),
        };
        let r = self.driver().execute(&sql).await?;
        Ok(r.rows.first().and_then(|r| r.first()).and_then(|v| v.display().parse().ok()).unwrap_or(0))
    }
}
