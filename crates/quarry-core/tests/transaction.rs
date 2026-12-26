//! Manual commit and stopping queries, on every engine.

mod common;

use std::time::{Duration, Instant};

use common::{drop_db, fresh, run};
use quarry_core::changes::{KeyKind, RowChange};
use quarry_core::{DriverKind, Outcome, Session, Value};

const ALL: [DriverKind; 5] = [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer];

async fn names(s: &Session) -> Vec<String> {
    s.execute("SELECT name FROM t ORDER BY id").await.unwrap().rows.iter().map(|r| r[0].display()).collect()
}

fn rename(id: i64, name: &str) -> RowChange {
    RowChange::Update { key: vec![("id".into(), Value::Int(id))], values: vec![("name".into(), Value::Text(name.into()))] }
}

#[tokio::test]
async fn changes_wait_for_commit() {
    for kind in ALL {
        let Some(s) = fresh(kind, "tx").await else { continue };
        run(&s, "CREATE TABLE t (id int not null primary key, name varchar(20) not null)").await;
        run(&s, "INSERT INTO t VALUES (1, 'a'), (2, 'b')").await;
        let t = s.table_ref(None, "t");
        assert!(s.commit().await.is_err() && s.transaction().is_none());
        let other = Session::connect(s.config.clone()).await.unwrap();
        // Readers of these two would wait for the writer.
        let sees = !matches!(kind, DriverKind::SqlServer);

        s.set_manual_commit(true).unwrap();
        assert_eq!(names(&s).await, ["a", "b"]);
        assert!(s.transaction().is_none(), "{kind:?}: reading opens nothing");
        s.execute("UPDATE t SET name = 'x' WHERE id = 1").await.unwrap();
        s.apply_changes(&t, &[rename(2, "y")], KeyKind::PrimaryKey).await.unwrap();
        assert_eq!(s.transaction().unwrap().changes, 2, "{kind:?}");
        assert_eq!(names(&s).await, ["x", "y"], "{kind:?}");
        if sees {
            assert_eq!(names(&other).await, ["a", "b"], "{kind:?}: others do not see it yet");
        }

        // What fails takes back only itself.
        assert!(s.execute("INSERT INTO t VALUES (1, 'twice')").await.is_err());
        assert!(s.apply_changes(&t, &[rename(1, "z"), RowChange::Insert { values: vec![("id".into(), Value::Int(2)), ("name".into(), Value::Text("n".into()))] }], KeyKind::PrimaryKey).await.is_err());
        assert_eq!(names(&s).await, ["x", "y"], "{kind:?}");
        assert!(s.transaction().is_some(), "{kind:?}");

        // It must be ended before other things.
        assert!(s.set_read_only(true).await.is_err() && s.set_manual_commit(false).is_err() && s.switch_database("nope").await.is_err());
        let before = s.saved_changes().len();
        s.rollback().await.unwrap();
        assert_eq!(names(&s).await, ["a", "b"], "{kind:?}");
        assert!(s.transaction().is_none() && s.saved_changes().len() < before, "{kind:?}: nothing left to undo");

        s.apply_changes(&t, &[rename(1, "kept")], KeyKind::PrimaryKey).await.unwrap();
        s.commit().await.unwrap();
        assert_eq!(names(&other).await, ["kept", "b"], "{kind:?}");
        // Undo goes on working, as a change like any other.
        let id = s.saved_changes()[0].id;
        s.undo(id).await.unwrap();
        assert!(s.transaction().is_some());
        s.commit().await.unwrap();
        assert_eq!(names(&other).await, ["a", "b"], "{kind:?}");

        // A transaction someone types is noticed, manual commit or not.
        s.set_manual_commit(false).unwrap();
        let begin = if kind == DriverKind::SqlServer { "BEGIN TRANSACTION" } else if kind.is_mysql() { "START TRANSACTION" } else { "BEGIN" };
        run(&s, &format!("{begin}; UPDATE t SET name = 'q' WHERE id = 1;")).await;
        assert_eq!(s.transaction().unwrap().changes, 1, "{kind:?}");
        s.apply_changes(&t, &[rename(2, "w")], KeyKind::PrimaryKey).await.unwrap();
        assert!(s.transaction().is_some(), "{kind:?}: a save in the grid does not commit it");
        run(&s, "ROLLBACK").await;
        assert!(s.transaction().is_none());
        assert_eq!(names(&s).await, ["a", "b"], "{kind:?}");

        if kind.is_mysql() {
            s.set_manual_commit(true).unwrap();
            run(&s, "UPDATE t SET name = 'ddl' WHERE id = 1; CREATE TABLE u (a int)").await;
            assert!(s.transaction().is_none(), "MySQL committed it with the CREATE");
            assert_eq!(names(&other).await, ["ddl", "b"]);
        }
        drop(other);
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn a_running_query_stops() {
    for kind in ALL {
        let Some(s) = fresh(kind, "stop").await else { continue };
        run(&s, "CREATE TABLE t (id int)").await;
        let slow = match kind {
            DriverKind::Sqlite => "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000000000) SELECT count(*) FROM n",
            DriverKind::Postgres => "SELECT pg_sleep(30)",
            DriverKind::SqlServer => "WAITFOR DELAY '00:00:30'",
            _ => "SELECT count(*) FROM information_schema.columns a, information_schema.columns b, information_schema.columns c",
        };
        let runner = {
            let s = s.clone();
            let script = format!("SELECT 1; {slow}; INSERT INTO t VALUES (1)");
            tokio::spawn(async move { s.run_script(&script, None).await })
        };
        tokio::time::sleep(Duration::from_millis(700)).await;
        let start = Instant::now();
        let again = s.stop().await.unwrap();
        assert_eq!(again, kind == DriverKind::SqlServer, "{kind:?}: only there a new connection");
        let out = tokio::time::timeout(Duration::from_secs(5), runner).await.expect("it stopped").unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "{kind:?}");
        assert_eq!(out.len(), 2, "{kind:?}: what came after did not run");
        assert!(matches!(&out[1].outcome, Outcome::Error(e) if e == "Stopped."), "{kind:?}: {:?}", out[1].outcome);
        // The connection still works, and stopping nothing does no harm.
        assert_eq!(s.execute("SELECT count(*) FROM t").await.unwrap().rows[0][0].display(), "0", "{kind:?}");
        s.stop().await.unwrap();
        assert_eq!(s.execute("SELECT count(*) FROM t").await.unwrap().rows[0][0].display(), "0", "{kind:?}");
        drop_db(kind, s).await;
    }
}
