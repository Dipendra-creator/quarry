//! Triggers, and renaming tables: things that each engine spells its own way.

use anyhow::{Result, bail};

use crate::model::DriverKind;
use crate::schema::{Item, ItemKind, TableRef};
use crate::session::Session;
use crate::value::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Trigger {
    pub name: String,
    pub table: TableRef,
    pub sql: String,
    /// Switched off on the server.
    pub off: bool,
}

impl Session {
    /// The triggers of a schema's tables. Engines without any give none.
    pub async fn triggers(&self, schema: Option<&str>) -> Result<Vec<Trigger>> {
        let schema = schema.map(str::to_string).or_else(|| self.schema());
        let d = self.dialect();
        let of = |s: Option<String>| d.string_literal(&s.unwrap_or_default());
        let sql = match self.kind() {
            // The others that speak its protocol have none, or no way to read them.
            DriverKind::Postgres => format!(
                "SELECT t.tgname::text, c.relname::text, pg_get_triggerdef(t.oid, true) || E';\\n\\n' || \
                 COALESCE((SELECT pg_get_functiondef(p.oid) FROM pg_proc p WHERE p.oid = t.tgfoid AND p.prolang <> 12), ''), \
                 CASE WHEN t.tgenabled = 'D' THEN 1 ELSE 0 END \
                 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE NOT t.tgisinternal AND n.nspname = {} ORDER BY 1, 2",
                of(schema.clone().or(Some("public".into())))
            ),
            DriverKind::MySql | DriverKind::MariaDb => "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE, \
                 CONCAT('CREATE TRIGGER `', TRIGGER_NAME, '` ', ACTION_TIMING, ' ', EVENT_MANIPULATION, ' ON `', EVENT_OBJECT_TABLE, '` FOR EACH ROW\n', ACTION_STATEMENT), 0 \
                 FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE() ORDER BY 1"
                .to_string(),
            DriverKind::Sqlite => "SELECT name, tbl_name, sql, 0 FROM sqlite_master WHERE type = 'trigger' ORDER BY name".into(),
            DriverKind::SqlServer => format!(
                "SELECT tr.name, o.name, OBJECT_DEFINITION(tr.object_id), CAST(tr.is_disabled AS int) FROM sys.triggers tr \
                 JOIN sys.objects o ON o.object_id = tr.parent_id WHERE o.schema_id = SCHEMA_ID({}) AND tr.is_ms_shipped = 0 ORDER BY tr.name",
                of(schema.clone().or(Some("dbo".into())))
            ),
            _ => return Ok(vec![]),
        };
        let text = |v: &Value| v.as_edit_text().unwrap_or_default();
        let schema = schema.filter(|_| self.kind().has_schemas());
        Ok(self
            .driver()
            .execute(&sql)
            .await?
            .rows
            .iter()
            .map(|r| Trigger { name: text(&r[0]), table: TableRef::new(schema.as_deref(), &text(&r[1])), sql: format!("{};", text(&r[2]).trim().trim_end_matches(';')), off: text(&r[3]) == "1" })
            .collect())
    }

    pub fn drop_trigger_sql(&self, t: &Trigger) -> String {
        let d = self.dialect();
        let name = d.quote_ident(&t.name);
        match (self.kind().base(), &t.table.schema) {
            (DriverKind::Postgres, _) => format!("DROP TRIGGER {name} ON {}", d.table(&t.table)),
            (DriverKind::SqlServer, Some(s)) => format!("DROP TRIGGER {}.{name}", d.quote_ident(s)),
            _ => format!("DROP TRIGGER {name}"),
        }
    }

    /// What renames `item`, in the schema where it is.
    pub fn rename_sql(&self, item: &Item, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() || name == item.name() {
            bail!("type a new name");
        }
        let d = self.dialect();
        let (old, new) = (d.table(&item.table), d.quote_ident(name));
        let view = item.kind == ItemKind::View;
        Ok(match (self.kind().base(), item.kind) {
            (DriverKind::Postgres, ItemKind::Table) => format!("ALTER TABLE {old} RENAME TO {new}"),
            (DriverKind::Postgres, ItemKind::View) => format!("ALTER VIEW {old} RENAME TO {new}"),
            (DriverKind::Postgres, ItemKind::MaterializedView) => format!("ALTER MATERIALIZED VIEW {old} RENAME TO {new}"),
            (DriverKind::MySql | DriverKind::MariaDb, ItemKind::Table | ItemKind::View) => format!("RENAME TABLE {old} TO {new}"),
            (DriverKind::Sqlite, ItemKind::Table) => format!("ALTER TABLE {old} RENAME TO {new}"),
            // A renamed view would keep its old name in its own text.
            (DriverKind::SqlServer, ItemKind::Table) if !view => format!("EXEC sp_rename {}, {}", d.string_literal(&old), d.string_literal(name)),
            _ => bail!("{} cannot rename this", self.kind().label()),
        })
    }
}
