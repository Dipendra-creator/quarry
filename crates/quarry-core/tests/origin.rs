//! Editing the rows of a query's result, on every engine there is.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::origin::{Origins, origins};
use quarry_core::{DriverKind, KeyKind, Session, Value};

async fn of(s: &Session, sql: &str) -> Result<(Origins, Vec<Vec<Value>>), String> {
    let r = s.execute(sql).await.unwrap();
    Ok((origins(s, sql, &r.columns).await?, r.rows))
}

async fn on(kind: DriverKind) {
    let Some(s) = fresh(kind, "origin").await else { return eprintln!("skipped: {kind:?}") };
    run(
        &s,
        "CREATE TABLE customers (id int PRIMARY KEY, name varchar(40));
         CREATE TABLE orders (id int PRIMARY KEY, customer_id int, total int);
         CREATE TABLE loose (n int);
         CREATE VIEW big AS SELECT id, total FROM orders WHERE total > 10;
         INSERT INTO customers VALUES (1, 'Ann'), (2, 'Bob');
         INSERT INTO orders VALUES (10, 1, 5), (11, 2, 50), (12, 3, 70);
         INSERT INTO loose VALUES (1);",
    )
    .await;
    let label = kind.label();
    let (o, rows) = of(&s, "SELECT o.id, c.id AS cid, c.name, o.total, o.total * 2 AS twice FROM orders o LEFT JOIN customers c ON c.id = o.customer_id ORDER BY o.id").await.unwrap();
    assert_eq!((0..5).map(|c| o.can_edit(c)).collect::<Vec<_>>(), [true, true, true, true, false], "{label}");
    assert!(o.why[4].as_ref().unwrap().contains("computed") && o.why[0].is_none(), "{label}");
    for (table, change) in o.changes(&rows[1], &[(2, "Bea".into()), (3, "51".into())]).unwrap() {
        s.apply_changes(&table, &[change], KeyKind::PrimaryKey).await.unwrap();
    }
    assert!(o.changes(&rows[2], &[(2, "Nobody".into())]).is_err(), "{label}: order 12 has no customer");
    let after = s.execute("SELECT c.name, o.total FROM orders o JOIN customers c ON c.id = o.customer_id ORDER BY o.id").await.unwrap().rows;
    assert_eq!(after.iter().map(|r| format!("{} {}", r[0].display(), r[1].display())).collect::<Vec<_>>(), ["Ann 5", "Bea 51"], "{label}");

    let (o, rows) = of(&s, "SELECT * FROM orders WHERE total > 60").await.unwrap();
    let (table, change) = o.delete(&rows[0]).unwrap();
    s.apply_changes(&table, &[change], KeyKind::PrimaryKey).await.unwrap();
    assert_eq!(s.execute("SELECT count(*) FROM orders").await.unwrap().rows[0][0].display(), "2", "{label}");

    for (sql, says) in [
        ("SELECT total FROM orders", "has to return its primary key"),
        ("SELECT * FROM loose", "no primary key"),
        ("SELECT * FROM big", "no primary key"),
        ("SELECT max(id) AS id, customer_id FROM orders GROUP BY customer_id", "Only the rows of a plain SELECT"),
    ] {
        let e = of(&s, sql).await.unwrap_err();
        assert!(e.contains(says), "{label}: {sql}: {e}");
    }
    if kind == DriverKind::Postgres {
        run(&s, "CREATE TEMP TABLE orders (id int PRIMARY KEY, total int); INSERT INTO orders VALUES (10, 1);").await;
        assert!(of(&s, "SELECT * FROM orders").await.unwrap_err().contains("not a table of the current schema"));
        assert!(of(&s, "SELECT * FROM public.orders").await.is_ok());
    }
    if kind == DriverKind::SqlServer {
        // A schema chosen in the sidebar is not where SQL Server looks.
        run(&s, "CREATE SCHEMA other;\nGO\nCREATE TABLE other.orders (id int PRIMARY KEY, total int); INSERT INTO other.orders VALUES (10, 1);").await;
        s.use_schema("other").await.unwrap();
        assert_eq!(of(&s, "SELECT * FROM orders").await.unwrap().0.sources[0].table.schema.as_deref(), Some("dbo"));
        assert_eq!(of(&s, "SELECT * FROM other.orders").await.unwrap().0.sources[0].table.schema.as_deref(), Some("other"));
    }
    if matches!(kind, DriverKind::MySql | DriverKind::MariaDb) {
        // A table of another database with the name of one here.
        let other = fresh(kind, "origin2").await.unwrap();
        run(&other, "CREATE TABLE orders (id int PRIMARY KEY, total int); INSERT INTO orders VALUES (10, 1);").await;
        let before = s.standing().await.unwrap();
        assert_ne!(before, other.standing().await.unwrap());
        if let Ok((o, rows)) = of(&s, &format!("SELECT * FROM {}.orders", other.database())).await {
            let (table, change) = o.changes(&rows[0], &[(1, "99".into())]).unwrap().remove(0);
            s.apply_changes(&table, &[change], KeyKind::PrimaryKey).await.unwrap();
            assert_eq!(other.execute("SELECT total FROM orders").await.unwrap().rows[0][0].display(), "99", "{label}");
            assert_ne!(s.execute("SELECT total FROM orders WHERE id = 10").await.unwrap().rows[0][0].display(), "99", "{label}");
        } else {
            panic!("{label}: a table of another database");
        }
        run(&s, &format!("USE {}", other.database())).await;
        assert_ne!(s.standing().await.unwrap(), before, "{label}");
        run(&s, &format!("USE {before}")).await;
        drop_db(kind, other).await;
    }
    drop_db(kind, s).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_results() {
    on(DriverKind::Sqlite).await;
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        on(kind).await;
    }
}
