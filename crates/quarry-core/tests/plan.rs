//! Plans come out as steps on every engine, estimated and measured.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::DriverKind;

const ALL: [DriverKind; 5] = [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer];

#[tokio::test]
async fn plans_of_a_join() {
    for kind in ALL {
        let Some(s) = fresh(kind, "plan").await else { continue };
        run(&s, "CREATE TABLE people (id int not null primary key, name varchar(40)); CREATE TABLE calls (id int not null primary key, person int, minutes int)").await;
        for part in 0..10 {
            let rows = |n: i32, f: &dyn Fn(i32) -> String| (0..n).map(|i| f(part * n + i)).collect::<Vec<_>>().join(", ");
            run(&s, &format!("INSERT INTO people VALUES {}", rows(50, &|i| format!("({i}, 'p{i}')")))).await;
            run(&s, &format!("INSERT INTO calls VALUES {}", rows(900, &|i| format!("({i}, {}, {})", i % 500, i % 1500)))).await;
        }
        if kind == DriverKind::Postgres {
            run(&s, "ANALYZE").await;
        }
        let sql = "SELECT p.name, SUM(c.minutes) FROM calls c JOIN people p ON p.id = c.person WHERE c.minutes = 7 GROUP BY p.name ORDER BY 2;";
        for measure in [false, true] {
            let p = s.plan(sql, measure).await.unwrap_or_else(|e| panic!("{kind:?}: {e:#}"));
            let list = p.list();
            let on = |t: &str| list.iter().any(|(_, s)| s.on.contains(t) || s.on == t[..1] || s.on.ends_with(&format!(" {}", &t[..1])));
            assert!(on("people") && on("calls"), "{kind:?}: {}", p.text());
            assert_eq!(p.measured, measure && kind != DriverKind::Sqlite, "{kind:?}");
            if p.measured {
                assert!(list.iter().any(|(_, s)| s.rows.is_some_and(|r| r > 0.)), "{kind:?}: {}", p.text());
            }
            if !matches!(kind, DriverKind::Sqlite | DriverKind::MariaDb) {
                let all: f64 = list.iter().filter_map(|(_, s)| s.share).sum();
                assert!((all - 1.).abs() < 0.01, "{kind:?}: {all}\n{}", p.text());
                assert!(list.iter().any(|(d, _)| *d > 1), "{kind:?}: a tree");
            }
            if p.measured && kind != DriverKind::SqlServer {
                assert!(list.iter().any(|(_, s)| s.hint.as_ref().is_some_and(|h| h.contains("Reads 9,000 rows to keep 6"))), "{}", p.text());
            }
            assert!(list.iter().filter(|(_, s)| !s.says.is_empty()).count() * 2 >= list.len(), "{kind:?}: {:#?}", p);
        }
        // What changes data is not run to measure it.
        assert!(s.plan("DELETE FROM calls", true).await.is_err());
        assert!(!s.plan("DELETE FROM calls WHERE id = 3", false).await.unwrap().steps.is_empty(), "{kind:?}");
        assert_eq!(s.execute("SELECT id FROM calls WHERE id < 10").await.unwrap().rows.len(), 10, "{kind:?}");
        drop_db(kind, s).await;
    }
}
