//! One query on several databases and schemas.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::DriverKind;
use quarry_core::everywhere::Run;

async fn on(kind: DriverKind) {
    let (Some(a), Some(b)) = (fresh(kind, "every_a").await, fresh(kind, "every_b").await) else { return eprintln!("skipped: {kind:?}") };
    run(&a, "CREATE TABLE t (id int, n int); INSERT INTO t VALUES (1, 10); INSERT INTO t VALUES (2, 20);").await;
    run(&b, "CREATE TABLE t (id int, n int, extra int); INSERT INTO t VALUES (3, 30, 5);").await;
    let label = kind.label();
    let mut places = vec![a.place(&a.database()), a.place(&b.database())];
    if kind.is_file_based() {
        places[1].config.file_path = b.config.file_path.clone();
    }
    let r = Run::default().ask(&places, "SELECT * FROM t ORDER BY id", Some(100)).await.unwrap();
    let text: Vec<String> = r.result.rows.iter().map(|r| r[1..].iter().map(|v| v.display()).collect::<Vec<_>>().join(" ")).collect();
    assert_eq!((r.failed.len(), text.len(), text[2].as_str()), (0, 3, "3 30 5"), "{label}");
    let r = Run::default().ask(&places, "SELECT extra FROM t", None).await.unwrap();
    assert_eq!((r.result.rows.len(), r.failed.len(), &r.failed[0].0), (1, 1, &places[0].name), "{label}");
    assert!(Run::default().ask(&places, "DELETE FROM t", None).await.is_err(), "{label}");
    if kind.is_postgres() {
        run(&a, "CREATE SCHEMA one; CREATE SCHEMA two; CREATE TABLE one.u (n int); CREATE TABLE two.u (n int); INSERT INTO one.u VALUES (1); INSERT INTO two.u VALUES (2);").await;
        let r = Run::default().ask(&[a.place_in("one"), a.place_in("two")], "SELECT n FROM u", None).await.unwrap();
        assert_eq!(r.result.rows.iter().map(|r| format!("{} {}", r[0].display(), r[1].display())).collect::<Vec<_>>(), ["one 1", "two 2"]);
        let (slow, places) = (std::sync::Arc::new(Run::default()), [a.place_in("one")]);
        let s2 = slow.clone();
        let started = std::time::Instant::now();
        let job = tokio::spawn(async move { s2.ask(&places, "SELECT pg_sleep(20)", None).await.unwrap().failed });
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        slow.stop().await;
        assert_eq!(job.await.unwrap()[0].1, "Stopped.");
        assert!(started.elapsed().as_secs() < 5);
    }
    drop_db(kind, a).await;
    drop_db(kind, b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_several() {
    for kind in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        on(kind).await;
    }
}
