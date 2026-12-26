//! The summary of a column, on every engine there is.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::{DriverKind, Filter, FilterOp};

async fn on(kind: DriverKind) {
    let Some(s) = fresh(kind, "profile").await else { return eprintln!("skipped: {kind:?}") };
    let (long, json, flag) = match kind {
        DriverKind::Postgres => ("text", "json", "boolean"),
        DriverKind::SqlServer => ("nvarchar(max)", "xml", "bit"),
        DriverKind::Sqlite => ("text", "text", "boolean"),
        _ => ("longtext", "json", "boolean"),
    };
    run(
        &s,
        &format!(
            "CREATE TABLE p (id int PRIMARY KEY, city varchar(20), price decimal(10,2), day date, note {long}, doc {json}, ok {flag});
             INSERT INTO p VALUES (1, 'Pune', 2.50, '2026-01-05', 'x', NULL, NULL);
             INSERT INTO p VALUES (2, 'Pune', 3.50, '2026-03-05', 'x', NULL, NULL);
             INSERT INTO p VALUES (3, 'Delhi', 9.00, '2026-02-05', '', NULL, NULL);
             INSERT INTO p VALUES (4, NULL, NULL, NULL, NULL, NULL, NULL);"
        ),
    )
    .await;
    let label = kind.label();
    let t = s.table_ref(None, "p");
    let columns = s.structure(&t).await.unwrap().columns;
    let of = async |name: &str, filters: &[Filter]| s.column_summary(&t, columns.iter().find(|c| c.name == name).unwrap(), filters).await.unwrap();
    let city = of("city", &[]).await;
    assert_eq!((city.rows, city.nulls, city.distinct), (4, 1, 2), "{label}");
    assert_eq!(city.top.iter().map(|(v, n)| format!("{} {n}", v.display())).collect::<Vec<_>>(), ["Pune 2", "Delhi 1"], "{label}");
    let price = of("price", &[]).await;
    assert_eq!((price.least.unwrap().display(), price.greatest.unwrap().display(), price.average.unwrap()), ("2.50".replace(".50", if kind == DriverKind::Sqlite { ".5" } else { ".50" }), if kind == DriverKind::Sqlite { "9".into() } else { "9.00".to_string() }, 5.), "{label}");
    assert_eq!(of("day", &[]).await.greatest.unwrap().display(), "2026-03-05", "{label}");
    assert_eq!((of("note", &[]).await.empty, of("note", &[]).await.distinct), (1, 2), "{label}");
    assert!(of("id", &[]).await.unique(), "{label}");
    // Types that cannot be compared or put in order by themselves.
    for c in ["doc", "ok"] {
        assert_eq!((of(c, &[]).await.nulls, of(c, &[]).await.distinct), (4, 0), "{label}: {c}");
    }
    let only = [Filter { column: "id".into(), op: FilterOp::LtEq, value: "2".into(), enabled: true }];
    assert_eq!((of("city", &only).await.rows, of("city", &only).await.distinct), (2, 1), "{label}");
    drop_db(kind, s).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sums_up_columns() {
    on(DriverKind::Sqlite).await;
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        on(kind).await;
    }
}
