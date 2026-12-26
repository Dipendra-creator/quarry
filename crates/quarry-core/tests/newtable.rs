//! A file into a table that did not exist, on every engine.

mod common;

use common::{drop_db, fresh};
use quarry_core::newtable::{Sheet, columns_for, read};
use quarry_core::{DriverKind, Value};

const ALL: [DriverKind; 5] = [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer];

const CSV: &str = "id;name;price;day;at;active;code\n1;Ana;10.50;2024-02-29;2024-02-29T10:30:00Z;true;007\n2;\"O'Neil; \"\"Jo\"\"\";-3;2024-03-01;2024-03-01T00:00:00+05:30;false;\n3;ना;0.1;;;;12\n";

#[tokio::test]
async fn csv_and_spreadsheet() {
    let dir = std::env::temp_dir().join(format!("quarry_newtable_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("Price List.csv");
    std::fs::write(&csv, CSV).unwrap();
    let sheet = read(&csv).unwrap().remove(0);
    assert_eq!((sheet.name.as_str(), sheet.columns.len(), sheet.rows.len()), ("Price List", 7, 3));
    // The same as a spreadsheet, written by Quarry's own export.
    let xlsx = dir.join("p.xlsx");
    let result = quarry_core::QueryResult {
        columns: sheet.columns.iter().map(|c| quarry_core::ResultColumn { name: c.clone(), ..Default::default() }).collect(),
        rows: sheet.rows.iter().map(|r| r.iter().enumerate().map(|(i, v)| if i == 0 { Value::Int(v.display().parse().unwrap()) } else { v.clone() }).collect()).collect(),
        ..Default::default()
    };
    quarry_core::export::to_xlsx(&result, "p", &xlsx).unwrap();
    let back = read(&xlsx).unwrap().remove(0);
    assert_eq!(back.columns, sheet.columns);
    assert_eq!((&back.rows[0][0], &back.rows[1][1], &back.rows[1][6], &back.rows[2][1]), (&Value::Int(1), &Value::from("O'Neil; \"Jo\""), &Value::Null, &Value::from("ना")));

    for kind in ALL {
        let Some(s) = fresh(kind, "nt").await else { continue };
        for (n, sheet) in [&sheet, &back].into_iter().enumerate() {
            let t = s.table_ref(None, &format!("prices{n}"));
            let columns = columns_for(sheet, kind);
            assert_eq!(s.create_table(&t, &columns, Some(sheet)).await.unwrap_or_else(|e| panic!("{kind:?}: {e:#}")), 3);
            let st = s.structure(&t).await.unwrap();
            assert_eq!(st.primary_key(), ["id"], "{kind:?}");
            let rows = s.execute(&format!("SELECT name, code, price, at FROM {} ORDER BY id", s.dialect().table(&t))).await.unwrap().rows;
            assert_eq!((rows[1][0].display(), rows[0][1].display(), rows[1][1].clone()), ("O'Neil; \"Jo\"".into(), "007".into(), Value::Null), "{kind:?}");
            assert!(rows[0][2].display().starts_with("10.5"), "{kind:?} {:?}", rows[0][2]);
            // The moment is the same, whatever zone it is shown in.
            assert!(["2024-02-29 18:30:00", "2024-03-01 00:00:00", "2024-03-01T00:00:00"].iter().any(|t| rows[1][3].display().starts_with(t)), "{kind:?} {:?}", rows[1][3]);
        }
        // Rows that don't fit leave nothing behind.
        let t = s.table_ref(None, "bad");
        let mut columns = columns_for(&sheet, kind);
        columns[1].nullable = false;
        let broken = Sheet { rows: vec![vec![Value::Int(1), Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null]], ..sheet.clone() };
        assert!(s.create_table(&t, &columns, Some(&broken)).await.is_err(), "{kind:?}");
        assert!(!s.list_items(None).await.unwrap().iter().any(|i| i.name() == "bad"), "{kind:?}: the table is gone");
        drop_db(kind, s).await;
    }
    std::fs::remove_dir_all(dir).unwrap();
}
