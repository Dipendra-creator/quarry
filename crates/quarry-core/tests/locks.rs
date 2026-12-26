//! Who waits for whom, with a real lock on every server there is.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::{DriverKind, Session};

async fn on(kind: DriverKind) {
    let Some(a) = fresh(kind, "locks").await else { return eprintln!("skipped: {kind:?}") };
    let label = kind.label();
    let engine = if matches!(kind, DriverKind::MySql | DriverKind::MariaDb) { " ENGINE=InnoDB" } else { "" };
    run(&a, &format!("CREATE TABLE l (id int PRIMARY KEY, n int){engine}; INSERT INTO l VALUES (1, 1);")).await;
    let mut c = a.config.clone();
    c.database = a.database();
    let connect = async || {
        let s = Session::connect(c.clone()).await.unwrap();
        s.set_read_only(false).await.unwrap();
        s
    };
    let (b, watch) = (connect().await, connect().await);
    assert!(watch.lock_waits().await.is_empty(), "{label}");
    let begin = if kind == DriverKind::SqlServer { "BEGIN TRANSACTION" } else { "BEGIN" };
    run(&a, begin).await;
    run(&a, "UPDATE l SET n = 2 WHERE id = 1").await;
    let id = async |s: &Session| {
        let sql = match kind {
            DriverKind::Postgres => "SELECT pg_backend_pid()",
            DriverKind::SqlServer => "SELECT @@SPID",
            _ => "SELECT CONNECTION_ID()",
        };
        s.execute(sql).await.unwrap().rows[0][0].display()
    };
    let (holds, waits) = (id(&a).await, id(&b).await);
    let waiting = tokio::spawn(async move { b.execute("UPDATE l SET n = 3 WHERE id = 1").await });
    let mut seen = vec![];
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        seen = watch.lock_waits().await;
        if !seen.is_empty() {
            break;
        }
    }
    assert_eq!(seen, [(waits, holds)], "{label}");
    run(&a, "COMMIT").await;
    waiting.await.unwrap().unwrap();
    // MariaDB keeps what it last said about locks for a tenth of a second.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(watch.lock_waits().await.is_empty(), "{label}");
    drop(watch);
    drop_db(kind, a).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sees_who_waits() {
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        on(kind).await;
    }
}
