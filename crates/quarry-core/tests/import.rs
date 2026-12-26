//! What Quarry exports as JSON comes back the same, on every engine.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::DriverKind;
use quarry_core::export::{ExportFormat, export};

#[tokio::test]
async fn json_there_and_back() {
    for kind in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "json").await else { continue };
        let (flag, text) = match kind {
            DriverKind::SqlServer => ("bit", "nvarchar(50)"),
            _ => ("boolean", "varchar(50)"),
        };
        for t in ["a", "b"] {
            run(&s, &format!("CREATE TABLE {t} (id int not null primary key, name {text}, price decimal(8,2), day date, ok {flag})")).await;
        }
        let word = s.dialect().string_literal("O'Hara \\ नमस्ते 🙂\nnext");
        run(&s, &format!("INSERT INTO a VALUES (1, {word}, 12.50, '2026-02-03', {}), (2, '', NULL, NULL, NULL)", if kind == DriverKind::SqlServer { "1" } else { "true" })).await;
        let all = |t: &'static str| {
            let s = s.clone();
            async move { s.execute(&format!("SELECT * FROM {t} ORDER BY id")).await.unwrap() }
        };
        let a = all("a").await;
        let json = export(&a, ExportFormat::Json, s.dialect(), &s.table_ref(None, "a"));
        assert_eq!(s.import_json(&s.table_ref(None, "b"), &json).await.unwrap(), 2, "{kind:?}");
        assert_eq!(all("b").await.rows, a.rows, "{kind:?}");

        // A line that fails takes the whole file back.
        let bad = "{\"id\": 3, \"name\": \"x\"}\n{\"id\": 1, \"name\": \"twice\"}";
        assert!(s.import_json(&s.table_ref(None, "b"), bad).await.is_err(), "{kind:?}");
        assert!(s.import_json(&s.table_ref(None, "b"), "[{\"id\": 4, \"nope\": 1}]").await.is_err(), "{kind:?}");
        assert_eq!(all("b").await.rows.len(), 2, "{kind:?}");
        drop_db(kind, s).await;
    }
}
