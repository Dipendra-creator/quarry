//! The database doctor on ailing databases of every engine.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::doctor::{Report, examine};
use quarry_core::risk::Level;
use quarry_core::DriverKind;

fn found<'a>(r: &'a Report, title: &str) -> Option<&'a quarry_core::doctor::Problem> {
    r.problems.iter().find(|p| p.title == title)
}

#[tokio::test]
async fn structure_problems_and_fixes_that_work() {
    for kind in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "doctor").await else { continue };
        run(&s, "CREATE TABLE people (id int not null primary key, mail varchar(50))").await;
        run(&s, "CREATE TABLE orders (id int not null primary key, person_id int, day varchar(10), FOREIGN KEY (person_id) REFERENCES people (id))").await;
        run(&s, "CREATE TABLE notes (body varchar(50))").await;
        run(&s, "CREATE INDEX day_a ON orders (day)").await;
        run(&s, "CREATE INDEX day_b ON orders (day)").await;
        run(&s, "CREATE INDEX day_id ON orders (day, id)").await;
        let r = examine(&s, s.schema().as_deref()).await.unwrap();
        assert_eq!(r.tables, 3, "{kind:?}");
        let p = found(&r, "Tables without a primary key").unwrap_or_else(|| panic!("{kind:?}: {r:#?}"));
        assert!(p.about.len() == 1 && p.about[0].ends_with("notes"), "{kind:?}: {p:#?}");
        assert!(found(&r, "Indexes that are there twice").is_some_and(|p| p.about.len() == 1), "{kind:?}: {:#?}", r.problems);
        // MySQL and MariaDB make an index for each link by themselves.
        let mysql = matches!(kind, DriverKind::MySql | DriverKind::MariaDb);
        assert_eq!(found(&r, "Links between tables without an index").is_some(), !mysql, "{kind:?}: {:#?}", r.problems);
        // Nothing may fail but what the server does not offer.
        let odd: Vec<_> = r.skipped.iter().filter(|s| !s.contains("does not keep count") && !s.contains("counted none")).collect();
        assert!(odd.is_empty(), "{kind:?}: {odd:#?}");

        // Every fix runs, and leaves nothing of the kind.
        for p in &r.problems {
            if let Some(f) = p.fix.as_ref().filter(|_| p.title.contains("ndex")) {
                run(&s, f).await;
            }
        }
        let r = examine(&s, s.schema().as_deref()).await.unwrap();
        assert!(found(&r, "Indexes that are there twice").is_none() && found(&r, "Links between tables without an index").is_none(), "{kind:?}: {:#?}", r.problems);
        let text = r.markdown("Test", "Today");
        assert!(text.contains("# Report on Test") && text.contains("notes"));
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn postgres_ailments() {
    let Some(s) = fresh(DriverKind::Postgres, "doctorpg").await else { return };
    run(
        &s,
        "CREATE TABLE t (id serial primary key, n int); INSERT INTO t (n) SELECT i FROM generate_series(1, 60000) i; \
         SELECT setval('t_id_seq', 2000000000); UPDATE t SET n = n + 1; CREATE INDEX never ON t (n, id); SELECT pg_stat_force_next_flush();",
    )
    .await;
    // Read whole, again and again.
    for _ in 0..60 {
        s.execute("SELECT count(*) FROM t WHERE n = 5 OR n = -id").await.unwrap();
    }
    s.execute("SELECT pg_stat_force_next_flush()").await.unwrap();
    let r = examine(&s, Some("public")).await.unwrap();
    let n = found(&r, "Row numbers are running out").unwrap_or_else(|| panic!("{r:#?}"));
    assert!(n.level == Level::Danger && n.about[0].contains("93%"), "{n:#?}");
    assert!(found(&r, "Indexes that no query has used").is_some_and(|p| p.about[0].contains("never")), "{r:#?}");
    assert!(found(&r, "Tables full of dead rows").is_some(), "{r:#?}");
    assert_eq!(r.problems[0].level, Level::Danger, "the worst comes first");
    drop_db(DriverKind::Postgres, s).await;
}

#[tokio::test]
async fn sqlite_ailments() {
    let s = fresh(DriverKind::Sqlite, "doctorlite").await.unwrap();
    run(&s, "PRAGMA foreign_keys = OFF; CREATE TABLE a (id integer primary key); CREATE TABLE b (id integer primary key, a_id int references a (id)); INSERT INTO b VALUES (1, 99);").await;
    let r = examine(&s, None).await.unwrap();
    assert!(found(&r, "Rows that point to nothing").is_some_and(|p| p.about[0].ends_with(": 1 row")), "{r:#?}");
    assert!(r.fine.iter().any(|f| f.contains("not damaged")), "{r:#?}");
}

#[tokio::test]
async fn slow_queries_where_the_server_counts_them() {
    for kind in [DriverKind::MySql, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "doctorslow").await else { continue };
        run(&s, "CREATE TABLE t (id int not null primary key)").await;
        run(&s, "INSERT INTO t VALUES (1), (2)").await;
        for _ in 0..3 {
            s.execute("SELECT id FROM t WHERE id > 0").await.unwrap();
        }
        let r = examine(&s, s.schema().as_deref()).await.unwrap();
        assert!(!r.slow.iter().any(|q| q.sql.to_lowercase().contains("information_schema.")), "{kind:?}: {:#?}", r.slow);
        assert!(r.slow.iter().any(|q| q.calls >= 3 && q.total_ms >= q.mean_ms && q.mean_ms > 0.), "{kind:?}: {:#?} {:#?}", r.slow, r.skipped);
        drop_db(kind, s).await;
    }
}

