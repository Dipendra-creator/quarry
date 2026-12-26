//! The risk check against real servers: what it says must be what they do.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::DriverKind;
use quarry_core::risk::{Finding, Level, assess};
use quarry_core::{Outcome, Session};

fn says(f: &[Finding], text: &str) -> bool {
    f.iter().any(|f| f.what.contains(text))
}

fn worst(f: &[Finding]) -> Option<Level> {
    f.iter().map(|f| f.level).max()
}

async fn one(s: &Session, sql: &str) -> String {
    s.execute(sql).await.unwrap_or_else(|e| panic!("{sql}: {e:#}")).rows[0][0].display()
}

#[tokio::test]
async fn postgres_does_what_the_check_says() {
    let Some(s) = fresh(DriverKind::Postgres, "risk").await else { return };
    run(&s, "CREATE TABLE p (id int primary key); INSERT INTO p SELECT generate_series(1, 10);").await;
    for sql in [
        "ALTER TABLE t ADD COLUMN x int",
        "ALTER TABLE t ADD COLUMN x int NOT NULL DEFAULT 7",
        "ALTER TABLE t ADD COLUMN x timestamptz DEFAULT now()",
        "ALTER TABLE t ADD COLUMN x uuid DEFAULT gen_random_uuid()",
        "ALTER TABLE t ADD COLUMN x double precision DEFAULT random()",
        "ALTER TABLE t ADD COLUMN x bigserial",
        "ALTER TABLE t ADD COLUMN x int GENERATED ALWAYS AS (n * 2) STORED",
        "ALTER TABLE t ALTER COLUMN n TYPE bigint",
        "ALTER TABLE t ALTER COLUMN v TYPE varchar(50)",
        "ALTER TABLE t ALTER COLUMN v TYPE text",
        "ALTER TABLE t ALTER COLUMN v TYPE varchar(10)",
        "ALTER TABLE t ALTER COLUMN d TYPE numeric(12,2)",
        "ALTER TABLE t ALTER COLUMN d TYPE numeric(12,3)",
        "ALTER TABLE t ALTER COLUMN n SET NOT NULL",
        "ALTER TABLE t ALTER COLUMN n SET DEFAULT 5",
        "ALTER TABLE t DROP COLUMN n",
        "ALTER TABLE t RENAME COLUMN n TO m",
        "ALTER TABLE t ADD CONSTRAINT c CHECK (n > 0)",
        "ALTER TABLE t ADD CONSTRAINT c CHECK (n > 0) NOT VALID",
        "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (n) REFERENCES p (id)",
        "ALTER TABLE t ADD CONSTRAINT c UNIQUE (id)",
        "CREATE INDEX i ON t (n)",
    ] {
        run(&s, "DROP TABLE IF EXISTS t; CREATE TABLE t (id int, n int, v varchar(20), d numeric(10,2)); INSERT INTO t SELECT i, i % 10 + 1, 'v' || i, i FROM generate_series(1, 200) i;").await;
        let f = assess(&s, sql).await;
        let before = one(&s, "SELECT pg_relation_filenode('t')").await;
        // Inside a transaction, so that its locks can be seen.
        run(&s, &format!("BEGIN; {sql};")).await;
        let modes = one(&s, "SELECT string_agg(mode, ',') FROM pg_locks WHERE pid = pg_backend_pid() AND relation = 't'::regclass").await;
        run(&s, "COMMIT;").await;
        let rewritten = before != one(&s, "SELECT pg_relation_filenode('t')").await;
        assert_eq!(says(&f, "whole table") && says(&f, "anew"), rewritten, "{sql}: {f:#?}");
        // Says that nobody can read: the lock must be the one that stops reads, and the other way round.
        if says(&f, "Nobody can read or write") {
            assert!(modes.contains("AccessExclusiveLock"), "{sql}: {modes}");
        }
        if says(&f, "read but not written") {
            assert!(!modes.contains("AccessExclusiveLock") && modes.contains("Share"), "{sql}: {modes}");
        }
        assert!(!says(&f, "no rule for"), "{sql}: {f:#?}");
    }
    // A NOT NULL column without a default does fail.
    let sql = "ALTER TABLE t ADD COLUMN y int NOT NULL";
    assert!(says(&assess(&s, sql).await, "It fails"));
    assert!(matches!(s.run_script(sql, None).await[0].outcome, Outcome::Error(_)));

    // The other way that it offers works.
    run(&s, "DROP TABLE t; CREATE TABLE t (id int, n int); INSERT INTO t SELECT i, i FROM generate_series(1, 150000) i; ANALYZE t;").await;
    for sql in ["CREATE INDEX i ON t (n)", "ALTER TABLE t ALTER COLUMN n SET NOT NULL"] {
        let f = assess(&s, sql).await;
        assert_eq!(worst(&f), Some(Level::Danger), "a big table: {f:#?}");
        run(&s, f[0].safer.as_deref().unwrap()).await;
    }
    drop_db(DriverKind::Postgres, s).await;
}

#[tokio::test]
async fn rows_are_counted_on_every_engine() {
    for kind in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "riskrows").await else { continue };
        run(&s, "CREATE TABLE t (id int, n int)").await;
        for chunk in (1..=300).collect::<Vec<i32>>().chunks(100) {
            run(&s, &format!("INSERT INTO t VALUES {}", chunk.iter().map(|i| format!("({i}, {})", i % 3)).collect::<Vec<_>>().join(", "))).await;
        }
        let check = |sql: &'static str| {
            let s = s.clone();
            async move { assess(&s, sql).await }
        };
        let f = check("UPDATE t SET n = 5 WHERE id <= 10").await;
        assert!(says(&f, "Changes 10 rows") && says(&f, "300 rows") && worst(&f) == Some(Level::Info), "{kind:?}: {f:#?}");
        let f = check("DELETE FROM t WHERE id > 20").await;
        assert!(says(&f, "more than half") && worst(&f) == Some(Level::Danger), "{kind:?}: {f:#?}");
        let f = check("delete from t").await;
        assert!(says(&f, "every row") && worst(&f) == Some(Level::Danger), "{kind:?}: {f:#?}");
        let f = check("DELETE FROM t WHERE id = -1").await;
        assert!(says(&f, "Matches no row"), "{kind:?}: {f:#?}");
        let f = check("DROP TABLE t").await;
        assert!(says(&f, "300 rows") && worst(&f) == Some(Level::Danger), "{kind:?}: {f:#?}");
        assert!(check("SELECT 1; INSERT INTO t VALUES (1, 1)").await.is_empty(), "{kind:?}");
        // Looking changes nothing.
        assert_eq!(one(&s, "SELECT COUNT(*) FROM t").await, "300");
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn mysql_and_mariadb_agree_on_what_is_quick() {
    for kind in [DriverKind::MySql, DriverKind::MariaDb] {
        let Some(s) = fresh(kind, "riskddl").await else { continue };
        run(&s, "CREATE TABLE p (id int primary key)").await;
        for change in [
            "ADD COLUMN x int",
            "ADD COLUMN x int NOT NULL DEFAULT 7",
            "ADD COLUMN x int FIRST",
            "ADD COLUMN x int AS (n * 2) STORED",
            "DROP COLUMN n",
            "MODIFY COLUMN n bigint",
            "ALTER COLUMN n SET DEFAULT 4",
            "ADD INDEX i (n)",
            "ADD FULLTEXT INDEX i (v)",
            "ADD CONSTRAINT c FOREIGN KEY (n) REFERENCES p (id)",
            "ADD COLUMN x int AUTO_INCREMENT PRIMARY KEY",
        ] {
            run(&s, "DROP TABLE IF EXISTS t; CREATE TABLE t (id int, n int, v varchar(20)); INSERT INTO t VALUES (1, null, 'a'), (2, null, 'b');").await;
            let sql = format!("ALTER TABLE t {change}");
            let f = assess(&s, &sql).await;
            assert!(!says(&f, "no rule for") && !says(&f, "cannot read this kind"), "{kind:?} {sql}: {f:#?}");
            // The server refuses an algorithm or a lock that it cannot keep to.
            let quick = says(&f, "done at once");
            let locks = says(&f, "read but not written");
            let with = if quick { "ALGORITHM=INSTANT" } else { "LOCK=NONE" };
            let accepted = !matches!(s.run_script(&format!("{sql}, {with}"), None).await[0].outcome, Outcome::Error(_));
            assert_eq!(accepted, !locks, "{kind:?} {sql}, {with}: {f:#?}");
        }
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn an_open_transaction_is_noticed() {
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "riskwait").await else { continue };
        run(&s, "CREATE TABLE t (id int, n int)").await;
        run(&s, "INSERT INTO t VALUES (1, 1)").await;
        let sql = "ALTER TABLE t ADD COLUMN x int";
        assert!(!says(&assess(&s, sql).await, "transaction"), "{kind:?}: nobody uses it yet");
        let other = Session::connect(s.config.clone()).await.unwrap();
        other.set_read_only(false).await.unwrap();
        run(&other, if kind == DriverKind::SqlServer { "BEGIN TRANSACTION" } else { "BEGIN" }).await;
        run(&other, "UPDATE t SET n = 2").await;
        // InnoDB keeps its list of transactions for a tenth of a second.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let f = assess(&s, sql).await;
        assert!(says(&f, "Another transaction") && f.iter().any(|f| f.safer.as_ref().is_some_and(|s| s.to_lowercase().contains("timeout"))), "{kind:?}: {f:#?}");
        run(&other, "ROLLBACK").await;
        drop(other);
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn a_big_table_is_counted_apart() {
    let Some(s) = fresh(DriverKind::Postgres, "riskbig").await else { return };
    run(&s, "CREATE TABLE t (id int, n int); INSERT INTO t SELECT i, i FROM generate_series(1, 300000) i; ANALYZE t;").await;
    let f = assess(&s, "UPDATE t SET n = 0 WHERE id > 5").await;
    assert!(says(&f, "more than 100,000 rows") && worst(&f) == Some(Level::Danger), "{f:#?}");
    // One that would take minutes is given up, and the connection is still good.
    let at = std::time::Instant::now();
    let f = assess(&s, "DELETE FROM t WHERE id = -1 AND pg_sleep(1) IS NULL OR id < 0 AND pg_sleep(1) IS NULL OR (SELECT pg_sleep(20)) IS NULL").await;
    assert!(says(&f, "could not count") && at.elapsed().as_secs() < 9, "{f:#?}");
    assert_eq!(one(&s, "SELECT COUNT(*) FROM t").await, "300000");
    drop_db(DriverKind::Postgres, s).await;
}
