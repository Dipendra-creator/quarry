//! Change history: what other programs change is kept, and rows come back exactly.

mod common;

use common::{config, drop_db, fresh, run};
use quarry_core::versions::{Demo, Health, Op, Settings, State, differing};
use quarry_core::{DriverKind, Session, TableRef, Value};

const BOTH: [DriverKind; 2] = [DriverKind::Sqlite, DriverKind::Postgres];

async fn all(s: &Session, t: &str) -> Vec<Vec<Value>> {
    s.driver().execute(&format!("SELECT * FROM {t} ORDER BY 1")).await.unwrap().rows
}

fn id(n: i64) -> Vec<(String, Value)> {
    vec![("id".into(), Value::Int(n))]
}

fn keep(n: u32) -> Settings {
    Settings { keep: Some(n), left_out: vec![] }
}

/// A second connection to the same database, as another program has it.
async fn other(s: &Session) -> std::sync::Arc<Session> {
    let mut c = s.config.clone();
    c.database = s.database();
    if s.kind() == DriverKind::Sqlite {
        c = s.config.clone();
    }
    let o = Session::connect(c).await.unwrap();
    o.set_read_only(false).await.unwrap();
    o
}

fn row(state: &State) -> Vec<(String, Option<String>)> {
    match state {
        State::Row(r) => r.clone(),
        s => panic!("{s:?}"),
    }
}

fn cell(state: &State, column: &str) -> Option<String> {
    row(state).into_iter().find(|(c, _)| c == column).unwrap().1
}

#[tokio::test]
async fn keeps_what_other_programs_change_and_restores_it() {
    for kind in BOTH {
        let Some(s) = fresh(kind, "ver").await else { continue };
        let sql = if kind == DriverKind::Postgres {
            "CREATE TYPE mood AS ENUM ('ok', 'sad'); \
             CREATE TABLE t (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text, amount numeric(12,4), at timestamptz, data bytea, tags text[], j json, jb jsonb, f float8, m mood, \"Odd \"\"name\" text, doubled numeric GENERATED ALWAYS AS (amount * 2) STORED); \
             INSERT INTO t (name, amount, at, data, tags, j, jb, f, m, \"Odd \"\"name\") VALUES \
             ('Ann''s \\ é', 1.5000, '2024-02-03 04:05:06.123456+02', '\\x00ff10', '{a,\"b c\",NULL}', '{\"b\":  1, \"a\": 2}', '{\"k\": [1, null, 0.10]}', 0.1, 'ok', 'x'), \
             (NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'NaN', NULL, NULL), ('Cid', 3, 'infinity', '', '{}', 'null', 'null', 1e200, 'sad', '')"
        } else {
            "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, amount NUMERIC, at TEXT, data BLOB, f REAL, big INTEGER, \"Odd \"\"name\" ANY, doubled GENERATED ALWAYS AS (amount * 2) VIRTUAL); \
             INSERT INTO t (name, amount, at, data, f, big, \"Odd \"\"name\") VALUES ('Ann''s \\ é', 1.5, '2024-02-03', x'00ff10', 0.1, 9007199254740993, '5'), \
             (NULL, NULL, NULL, NULL, 9e999, NULL, 5), ('line' || char(10) || 'two', 3, '', x'', 2.0, -1, 5.5)"
        };
        run(&s, sql).await;
        let t = s.table_ref(None, "t");
        assert_eq!(s.kept(&t).await.unwrap(), None, "{kind:?}");
        let before = s.list_items(None).await.unwrap().len();
        s.turn_on(&t, &keep(50)).await.unwrap();
        let k = s.kept(&t).await.unwrap().unwrap();
        assert_eq!((k.health.clone(), k.versions, k.settings.clone()), (Health::On, 0, keep(50)), "{kind:?}");
        let start = all(&s, "t").await;

        // Another program changes, changes again, deletes and adds.
        let o = other(&s).await;
        for sql in [
            "UPDATE t SET name = 'B', amount = 99, f = 7, data = NULL WHERE id = 1",
            "UPDATE t SET name = 'B' WHERE id = 1", // no difference, no version
            "UPDATE t SET name = 'C' WHERE id = 1",
            "DELETE FROM t WHERE id = 3",
            "UPDATE t SET f = 1, name = 'two' WHERE id = 2",
        ] {
            o.driver().execute(sql).await.unwrap();
        }
        // Quarry only reads for this.
        s.set_read_only(true).await.unwrap();
        let key = s.version_key(&t, &id(1)).await.unwrap().unwrap();
        let v = s.row_versions(&t, &key).await.unwrap();
        assert_eq!(v.iter().map(|v| cell(&v.state, "name")).collect::<Vec<_>>(), [Some("C".into()), Some("B".into()), Some("Ann's \\ é".into())], "{kind:?}");
        assert_eq!(differing(&row(&v[1].state), &row(&v[0].state)), ["name"], "{kind:?}");
        assert_eq!((v[0].by.as_ref().unwrap().op, v[0].restore, v[2].by.is_none()), (Op::Changed, None, true));
        if kind == DriverKind::Postgres {
            let who = &v[0].by.as_ref().unwrap().who;
            assert_eq!((who.user.as_deref(), who.app.as_deref()), (Some(s.config.user.as_str()), Some("Quarry")));
        }
        assert!(s.restore_version(&t, v[2].restore.unwrap(), None).await.is_err(), "not in read-only mode");
        s.set_read_only(false).await.unwrap();

        // Back to the first version, exactly, and what was there is a version too.
        let seen = v[0].by.as_ref().unwrap().id;
        let r = s.restore_version(&t, v[2].restore.unwrap(), Some(seen)).await.unwrap();
        assert_eq!((r.changed, r.added, r.notes.len()), (1, 0, 0), "{kind:?}");
        assert_eq!(all(&s, "t").await[0], start[0], "{kind:?}");
        assert!(s.restore_version(&t, v[1].restore.unwrap(), Some(seen)).await.unwrap_err().to_string().contains("again just now"));
        assert_eq!(s.row_versions(&t, &key).await.unwrap().len(), 4);
        // The deleted row comes back with its own number.
        let gone = s.table_changes(&t, None, Some(Op::Deleted), 10).await.unwrap();
        assert_eq!((gone.len(), gone[0].after.clone(), s.key_text(&["id".into()], &gone[0].change.key)), (1, State::Gone, "id = 3".into()));
        let r = s.restore_version(&t, gone[0].change.id, None).await.unwrap();
        assert_eq!((r.added, r.text().as_str()), (1, "1 row brought back."));
        let v = s.row_versions(&t, &gone[0].change.key).await.unwrap();
        assert_eq!(v[1].state, State::Gone, "{kind:?}: {v:?}");
        let two = s.table_changes(&t, None, None, 100).await.unwrap().into_iter().find(|e| s.key_text(&["id".into()], &e.change.key) == "id = 2").unwrap();
        assert_eq!(cell(&two.after, "name"), Some("two".into()));
        s.restore_version(&t, two.change.id, None).await.unwrap();
        // NaN is not equal to itself, so compare what is shown.
        let shown = |rows: Vec<Vec<Value>>| rows.into_iter().map(|r| r.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(shown(all(&s, "t").await), shown(start), "{kind:?}: every value is as it was");

        // Forgetting one row leaves the others.
        let n = s.kept(&t).await.unwrap().unwrap().versions;
        let f = s.forget_row(&t, &key).await.unwrap() as u64;
        assert_eq!((f, s.kept(&t).await.unwrap().unwrap().versions), (3, n - 3), "{kind:?}");

        // Off and on again keeps what there was; off with delete leaves nothing.
        s.turn_off(&t, false).await.unwrap();
        o.driver().execute("UPDATE t SET name = 'unseen' WHERE id = 1").await.unwrap();
        let k = s.kept(&t).await.unwrap().unwrap();
        assert_eq!((k.health, k.versions), (Health::Stopped, n - 3), "{kind:?}");
        s.turn_on(&t, &Settings { keep: None, left_out: vec!["name".into()] }).await.unwrap();
        let k = s.kept(&t).await.unwrap().unwrap();
        assert_eq!((k.health, k.settings.keep, k.settings.left_out), (Health::On, None, vec!["name".to_string()]), "{kind:?}");
        s.turn_off(&t, true).await.unwrap();
        assert_eq!(s.kept(&t).await.unwrap(), None);
        assert_eq!((s.list_items(None).await.unwrap().len(), s.triggers(None).await.unwrap().len()), (before, 0), "{kind:?}: nothing is left behind");
        if kind == DriverKind::Postgres {
            assert!(!s.list_schemas().await.unwrap().contains(&"quarry_history".to_string()));
        }
        drop(o);
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn limits_left_out_columns_and_new_keys() {
    for kind in BOTH {
        let Some(s) = fresh(kind, "vlim").await else { continue };
        run(&s, "CREATE TABLE t (a int NOT NULL, b varchar(20) NOT NULL, n int, secret text, PRIMARY KEY (b, a)); INSERT INTO t VALUES (1, 'x', 0, 's0'), (2, 'it''s', 0, 's0')").await;
        run(&s, "CREATE TABLE nokey (n int)").await;
        let t = s.table_ref(None, "t");
        assert!(s.turn_on(&s.table_ref(None, "nokey"), &keep(5)).await.unwrap_err().to_string().contains("no primary key"));
        assert!(s.turn_on(&t, &Settings { keep: Some(5), left_out: vec!["a".into()] }).await.is_err());
        s.turn_on(&t, &Settings { keep: Some(3), left_out: vec!["secret".into()] }).await.unwrap();
        for n in 1..=9 {
            run(&s, &format!("UPDATE t SET n = {n} WHERE a = 1")).await;
        }
        // A change to a column that is left out is no version.
        run(&s, "UPDATE t SET secret = 'other' WHERE a = 1").await;
        let keys = s.structure(&t).await.unwrap().primary_key();
        let at = |a: i64, b: &str| vec![("a".to_string(), Value::Int(a)), ("b".to_string(), Value::from(b))];
        let key = s.version_key(&t, &at(1, "x")).await.unwrap().unwrap();
        let n = |v: &[quarry_core::versions::Version]| v.iter().map(|v| cell(&v.state, "n").unwrap()).collect::<Vec<_>>();
        let v = s.row_versions(&t, &key).await.unwrap();
        assert_eq!(n(&v), ["9", "8", "7", "6"], "{kind:?}: now, and three before it");
        assert!(row(&v[1].state).iter().all(|(c, _)| c != "secret"), "{kind:?}");
        let dump = s.driver().execute(&format!("SELECT * FROM {}", if kind == DriverKind::Postgres { "quarry_history.changes" } else { "_quarry_history_changes" })).await.unwrap();
        assert!(!format!("{:?}", dump.rows).contains("s0"), "{kind:?}: private values are nowhere");

        // Other limits: more, all, fewer.
        s.turn_on(&t, &Settings { keep: None, left_out: vec!["secret".into()] }).await.unwrap();
        for n in 10..=19 {
            run(&s, &format!("UPDATE t SET n = {n} WHERE a = 1")).await;
        }
        assert_eq!(s.row_versions(&t, &key).await.unwrap().len(), 14, "{kind:?}");
        s.turn_on(&t, &Settings { keep: Some(2), left_out: vec!["secret".into()] }).await.unwrap();
        assert_eq!(n(&s.row_versions(&t, &key).await.unwrap()), ["19", "18", "17"], "{kind:?}");

        // A new key: the history goes on under it, and the way back works.
        s.turn_on(&t, &Settings { keep: Some(50), left_out: vec!["secret".into()] }).await.unwrap();
        run(&s, "UPDATE t SET b = 'it''s', n = 20 WHERE a = 1; UPDATE t SET n = 21 WHERE a = 1").await;
        let moved = s.version_key(&t, &at(1, "it's")).await.unwrap().unwrap();
        assert_ne!(moved, key);
        assert_eq!(s.key_text(&keys, &moved).contains("b = it's"), true, "{}", s.key_text(&keys, &moved));
        // Another row takes the old key; its history is its own.
        run(&s, "INSERT INTO t VALUES (1, 'x', 100, NULL)").await;
        let v = s.row_versions(&t, &moved).await.unwrap();
        assert_eq!(n(&v), ["21", "20", "19", "18", "17"], "{kind:?}");
        run(&s, "DELETE FROM t WHERE b = 'x'").await;
        s.restore_version(&t, v[2].restore.unwrap(), None).await.unwrap();
        assert_eq!(s.count(&t, &[]).await.unwrap(), 2);
        let back = s.driver().execute("SELECT b, n, secret FROM t WHERE a = 1").await.unwrap().rows;
        assert_eq!(back[0].iter().map(|v| v.display()).collect::<Vec<_>>(), ["x", "19", "other"], "{kind:?}: the column left out stays");

        // A deleted row comes back without it, and Quarry says so.
        run(&s, "DELETE FROM t WHERE a = 2").await;
        let gone = s.table_changes(&t, None, Some(Op::Deleted), 1).await.unwrap().remove(0).change;
        let r = s.restore_version(&t, gone.id, None).await.unwrap();
        assert!(r.text().contains("secret was not kept"), "{}", r.text());
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn one_wrong_statement_is_taken_back() {
    for kind in BOTH {
        let Some(s) = fresh(kind, "vset").await else { continue };
        run(&s, "CREATE TABLE t (id int NOT NULL PRIMARY KEY, n int)").await;
        run(&s, &format!("INSERT INTO t VALUES {}", (1..=300).map(|i| format!("({i}, {i})")).collect::<Vec<_>>().join(", "))).await;
        run(&s, "CREATE TABLE c (id int NOT NULL PRIMARY KEY, t_id int REFERENCES t (id) ON DELETE CASCADE)").await;
        run(&s, "INSERT INTO c VALUES (1, 7), (2, 7)").await;
        let (t, c) = (s.table_ref(None, "t"), s.table_ref(None, "c"));
        s.turn_on(&t, &keep(50)).await.unwrap();
        s.turn_on(&c, &keep(50)).await.unwrap();
        // The forgotten WHERE.
        run(&s, "UPDATE t SET n = 0").await;
        run(&s, "UPDATE t SET n = 5 WHERE id = 3").await;
        let first = s.table_changes(&t, None, None, 2).await.unwrap().remove(1).change;
        assert_eq!(s.set_size(&t, &first).await.unwrap(), 300, "{kind:?}");
        let r = s.restore_set(&t, first.id).await.unwrap();
        assert_eq!((r.changed, r.skipped), (299, 1), "{kind:?}: {}", r.text());
        let rows = all(&s, "t").await;
        assert!(rows.iter().enumerate().all(|(i, r)| r[1] == Value::Int(if i == 2 { 5 } else { i as i64 + 1 })), "{kind:?}");

        // Rows that a deletion took along are kept too; the child waits for its parent.
        run(&s, "DELETE FROM t WHERE id = 7").await;
        assert_eq!(s.count(&c, &[]).await.unwrap(), 0);
        let child = s.table_changes(&c, None, Some(Op::Deleted), 1).await.unwrap().remove(0).change;
        let e = format!("{:#}", s.restore_set(&c, child.id).await.unwrap_err());
        assert!(e.contains("Bring that one back first"), "{kind:?}: {e}");
        let parent = s.table_changes(&t, None, Some(Op::Deleted), 1).await.unwrap().remove(0).change;
        assert_eq!(s.restore_version(&t, parent.id, None).await.unwrap().added, 1);
        assert_eq!(s.restore_set(&c, child.id).await.unwrap().added, 2, "{kind:?}");
        // Turning one off leaves the other.
        s.turn_off(&t, true).await.unwrap();
        assert_eq!(s.kept(&t).await.unwrap(), None);
        assert_eq!(s.kept(&c).await.unwrap().unwrap().health, Health::On, "{kind:?}");
        drop_db(kind, s).await;
    }
}

#[tokio::test]
async fn says_when_it_no_longer_works() {
    for kind in BOTH {
        let Some(s) = fresh(kind, "vbad").await else { continue };
        run(&s, "CREATE TABLE t (id int NOT NULL PRIMARY KEY, phone text); INSERT INTO t VALUES (1, '123')").await;
        let t = s.table_ref(None, "t");
        s.turn_on(&t, &keep(50)).await.unwrap();
        run(&s, "UPDATE t SET phone = '456'; ALTER TABLE t RENAME COLUMN phone TO mobile; ALTER TABLE t ADD COLUMN extra text").await;
        let health = s.kept(&t).await.unwrap().unwrap().health;
        assert_eq!(matches!(health, Health::Broken(_)), kind == DriverKind::Sqlite, "{health:?}");
        s.turn_on(&t, &keep(50)).await.unwrap();
        run(&s, "UPDATE t SET mobile = '789', extra = 'e'").await;
        let key = s.version_key(&t, &id(1)).await.unwrap().unwrap();
        let v = s.row_versions(&t, &key).await.unwrap();
        assert_eq!((cell(&v[1].state, "mobile"), cell(&v[2].state, "phone")), (Some("456".into()), Some("123".into())), "{kind:?}");
        // The value under the old name is not lost without a word.
        let r = s.restore_version(&t, v[2].restore.unwrap(), None).await.unwrap();
        assert!(r.text().contains("phone had a value then"), "{kind:?}: {}", r.text());

        // The table is renamed: history goes with it. Then it is made anew.
        run(&s, "ALTER TABLE t RENAME TO people").await;
        let p = s.table_ref(None, "people");
        run(&s, "UPDATE people SET mobile = '1'").await;
        assert_eq!(s.kept(&p).await.unwrap().unwrap().health, Health::On, "{kind:?}");
        s.turn_on(&p, &keep(50)).await.unwrap();
        run(&s, "CREATE TABLE new (id int NOT NULL PRIMARY KEY, mobile text, extra text); INSERT INTO new SELECT * FROM people; DROP TABLE people; ALTER TABLE new RENAME TO people").await;
        let k = s.kept(&p).await.unwrap().unwrap();
        assert!(matches!(&k.health, Health::Broken(w) if w.contains("made anew")), "{kind:?}: {:?}", k.health);
        s.turn_on(&p, &keep(50)).await.unwrap();
        let k2 = s.kept(&p).await.unwrap().unwrap();
        assert_eq!((k2.id, k2.versions, k2.health), (k.id, k.versions, Health::On), "{kind:?}: what was kept is still there");
        drop_db(kind, s).await;
    }
}

/// A backup of a database with history restores, and brings the old versions along.
/// It has no triggers, so history says that it is off until it is turned on again.
#[tokio::test]
async fn a_backup_restores_with_its_history() {
    for kind in BOTH {
        let Some(s) = fresh(kind, "vdump").await else { continue };
        let b = fresh(kind, "vdumpb").await.unwrap();
        run(&s, "CREATE TABLE t (id int NOT NULL PRIMARY KEY, name text); INSERT INTO t VALUES (1, 'one')").await;
        let t = s.table_ref(None, "t");
        s.turn_on(&t, &keep(50)).await.unwrap();
        run(&s, "UPDATE t SET name = 'two'").await;
        let path = std::env::temp_dir().join(format!("quarry-vdump-{}-{}.sql", std::process::id(), kind.badge()));
        quarry_core::dump::write(&s, &path, &|_| {}).await.unwrap();
        run(&b, &std::fs::read_to_string(&path).unwrap()).await;
        let _ = std::fs::remove_file(&path);
        let k = b.kept(&t).await.unwrap().unwrap();
        assert_ne!(k.health, Health::On, "{kind:?}");
        b.turn_on(&t, &keep(50)).await.unwrap();
        run(&b, "UPDATE t SET name = 'three'").await;
        let key = b.version_key(&t, &id(1)).await.unwrap().unwrap();
        let v = b.row_versions(&t, &key).await.unwrap();
        assert_eq!(v.iter().map(|v| cell(&v.state, "name").unwrap()).collect::<Vec<_>>(), ["three", "two", "one"], "{kind:?}");
        drop_db(kind, s).await;
        drop_db(kind, b).await;
    }
}

/// What only PostgreSQL has: other users, transactions, TRUNCATE.
#[tokio::test]
async fn postgres_other_users_and_failures() {
    let Some(s) = fresh(DriverKind::Postgres, "vpg").await else { return };
    let role = format!("q_shop_{}", std::process::id());
    run(&s, &format!("CREATE TABLE t (id int PRIMARY KEY, n int); INSERT INTO t VALUES (1, 1), (2, 2); CREATE ROLE {role} LOGIN PASSWORD 'pw'; GRANT SELECT, INSERT, UPDATE, DELETE, TRUNCATE ON t TO {role}")).await;
    let t = s.table_ref(None, "t");
    s.turn_on(&t, &keep(50)).await.unwrap();
    let mut c = config(DriverKind::Postgres).unwrap();
    (c.user, c.password, c.database) = (role.clone(), Some("pw".into()), s.database());
    let o = Session::connect(c).await.unwrap();
    o.set_read_only(false).await.unwrap();
    // It needs no rights on the history, and has none.
    o.driver().execute_batch(&["SET LOCAL quarry.app_user = 'priya'".into(), "UPDATE t SET n = 10".into(), "DELETE FROM t WHERE id = 2".into()]).await.unwrap();
    assert!(o.driver().execute("SELECT * FROM quarry_history.changes").await.is_err());
    assert!(o.kept(&t).await.unwrap_err().to_string().contains("may not read it"));
    let e = s.table_changes(&t, None, None, 10).await.unwrap();
    assert_eq!(e.len(), 3);
    let set = &e[0].change.set;
    assert!(e.iter().all(|e| e.change.who.user.as_deref() == Some(&role) && e.change.who.app_user.as_deref() == Some("priya") && e.change.set == *set));
    // The whole transaction back: the row it changed first and then deleted has its first value.
    let r = s.restore_set(&t, e[0].change.id).await.unwrap();
    assert_eq!((r.changed, r.added), (1, 1));
    assert_eq!(all(&s, "t").await, [[Value::from("1"), "1".into()], ["2".into(), "2".into()]].map(|r| r.to_vec()).to_vec().iter().map(|r| r.iter().map(|v| Value::Int(v.display().parse().unwrap())).collect::<Vec<_>>()).collect::<Vec<_>>());
    // What is rolled back leaves no version.
    let n = s.kept(&t).await.unwrap().unwrap().versions;
    o.driver().execute("BEGIN").await.unwrap();
    o.driver().execute("UPDATE t SET n = 77").await.unwrap();
    o.driver().execute("ROLLBACK").await.unwrap();
    assert_eq!(s.kept(&t).await.unwrap().unwrap().versions, n);
    // TRUNCATE is noted, and that its rows were not kept is clear.
    let key = s.version_key(&t, &id(1)).await.unwrap().unwrap();
    o.driver().execute("TRUNCATE t").await.unwrap();
    let v = s.row_versions(&t, &key).await.unwrap();
    assert_eq!((v[0].state.clone(), v[0].by.as_ref().unwrap().op, v[1].state.clone(), v[1].restore), (State::Gone, Op::Emptied, State::Unknown, None));
    // A broken history does not stop the program that changes rows.
    run(&s, "INSERT INTO t VALUES (1, 1); ALTER TABLE quarry_history.changes RENAME TO moved").await;
    assert_eq!(o.driver().execute("UPDATE t SET n = 5").await.unwrap().rows_affected, Some(1));
    run(&s, "ALTER TABLE quarry_history.moved RENAME TO changes").await;
    // A table that is in use is not waited for for long.
    o.driver().execute("BEGIN").await.unwrap();
    o.driver().execute("UPDATE t SET n = 6").await.unwrap();
    assert!(s.turn_on(&t, &keep(5)).await.unwrap_err().to_string().contains("in use by a transaction"));
    o.driver().execute("COMMIT").await.unwrap();
    assert_eq!(s.kept(&t).await.unwrap().unwrap().settings, keep(50));
    // Someone switches the trigger off.
    run(&s, "ALTER TABLE t DISABLE TRIGGER quarry_history").await;
    assert!(matches!(s.kept(&t).await.unwrap().unwrap().health, Health::Broken(_)));
    s.turn_on(&t, &keep(50)).await.unwrap();
    assert_eq!(s.kept(&t).await.unwrap().unwrap().health, Health::On);
    // Only the owner can turn it on.
    let e = o.turn_on(&s.table_ref(None, "t"), &keep(5)).await.unwrap_err().to_string();
    assert!(e.contains("may not"), "{e}");
    run(&s, &format!("DROP OWNED BY {role}")).await;
    drop(o);
    drop_db(DriverKind::Postgres, s).await;
}

/// INSERT OR REPLACE is the gap that SQLite leaves; it must not look like anything else.
#[tokio::test]
async fn sqlite_replace_is_shown_as_unknown() {
    let s = fresh(DriverKind::Sqlite, "vrep").await.unwrap();
    run(&s, "CREATE TABLE t (id INTEGER PRIMARY KEY, n int); INSERT INTO t VALUES (1, 1)").await;
    let t: TableRef = s.table_ref(None, "t");
    s.turn_on(&t, &keep(50)).await.unwrap();
    run(&s, "UPDATE t SET n = 2; INSERT OR REPLACE INTO t VALUES (1, 3)").await;
    let key = s.version_key(&t, &id(1)).await.unwrap().unwrap();
    let v = s.row_versions(&t, &key).await.unwrap();
    assert_eq!((v[1].state.clone(), cell(&v[2].state, "n")), (State::Unknown, Some("1".into())));
}

/// SQLite does not number its statements. Many of them fit in a millisecond, and
/// each must still be put back by itself.
#[tokio::test]
async fn sqlite_quick_statements_stay_apart() {
    let s = fresh(DriverKind::Sqlite, "vquick").await.unwrap();
    run(&s, "CREATE TABLE t (id INTEGER PRIMARY KEY, n int); INSERT INTO t WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 40) SELECT i, i FROM c").await;
    let t: TableRef = s.table_ref(None, "t");
    s.turn_on(&t, &keep(2)).await.unwrap();
    let one: Vec<String> = (0..30)
        .flat_map(|i| {
            [
                format!("UPDATE t SET n = n + 1 WHERE id = {}", i % 3 + 1),
                format!("DELETE FROM t WHERE id = {}", i + 4),
                "UPDATE t SET n = -n WHERE id > 30".into(),
                format!("INSERT INTO t VALUES (-{i}, 0)"),
            ]
        })
        .collect();
    s.driver().execute_batch(&one).await.unwrap();
    // The last statement but one changed the rows 34 to 40, and nothing else was with it.
    let events = s.table_changes(&t, None, None, 500).await.unwrap();
    let last = events.iter().find(|e| e.change.op == Op::Changed && e.change.key.contains("40")).unwrap().change.clone();
    assert_eq!(events.iter().filter(|e| e.change.set == last.set).count(), 7);
    assert_eq!(s.set_size(&t, &last).await.unwrap(), 7);
    let r = s.restore_set(&t, last.id).await.unwrap();
    assert_eq!((r.changed, r.added, r.skipped), (7, 0, 0));
    let rows = all(&s, "t").await;
    assert_eq!(rows.iter().filter(|r| r[1].display().starts_with('-')).count(), 7, "{rows:?}");
}

#[tokio::test]
async fn the_demo_works() {
    unsafe { std::env::set_var("QUARRY_CONFIG_DIR", std::env::temp_dir().join("quarry-copy")) };
    let d = Demo::open().await.unwrap();
    d.other.driver().execute("UPDATE products SET price = 300 WHERE id = 1").await.unwrap();
    d.other.driver().execute("DELETE FROM products WHERE id = 2").await.unwrap();
    let e = d.quarry.table_changes(&d.table, None, None, 10).await.unwrap();
    assert_eq!(e.iter().map(|e| e.change.op).collect::<Vec<_>>(), [Op::Deleted, Op::Changed]);
    d.quarry.restore_version(&d.table, e[0].change.id, None).await.unwrap();
    assert_eq!(all(&d.quarry, "products").await.len(), 3);
    // It leaves nothing behind, also on Windows, where an open file cannot be deleted.
    let file = std::path::PathBuf::from(&d.quarry.config.file_path);
    assert!(file.exists());
    drop(d);
    for _ in 0..80 {
        if !file.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{} is still there", file.display());
}
