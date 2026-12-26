//! Undo of saved rows, on SQLite and on every server the live tests are given.

use quarry_core::undo::UndoState;
use quarry_core::{ConnectionConfig, DriverKind, KeyKind, RowChange, Session, TableRef, Value};

fn config(var: &str, driver: DriverKind) -> Option<ConnectionConfig> {
    let spec = std::env::var(var).ok()?;
    let p: Vec<&str> = spec.split(':').collect();
    let mut c = ConnectionConfig::new(driver);
    (c.host, c.port, c.user, c.password) = (p[0].into(), p[1].parse().ok(), p[2].into(), Some(p[3].into()));
    c.ssl_mode = quarry_core::SslMode::Disable;
    Some(c)
}

async fn run(s: &Session, sql: &str) {
    for o in s.run_script(sql, None).await {
        if let quarry_core::Outcome::Error(e) = o.outcome {
            panic!("{}: {e}", o.statement);
        }
    }
}

async fn all(s: &Session, t: &str) -> Vec<Vec<Value>> {
    let mut rows = s.execute(&format!("SELECT * FROM {t} ORDER BY id")).await.unwrap().rows;
    // NaN is not equal to itself.
    for v in rows.iter_mut().flatten() {
        if matches!(v, Value::Float(f) if f.is_nan()) {
            *v = "NaN".into();
        }
    }
    rows
}

fn key(id: i64) -> Vec<(String, Value)> {
    vec![("id".into(), Value::Int(id))]
}

/// `create` makes undo_t(id auto, name, amount, at, data, doubled generated)
/// with rows 1 Ann, 2 Bob, 3 Cid.
async fn suite(cfg: ConnectionConfig, create: &str) {
    unsafe { std::env::set_var("QUARRY_CONFIG_DIR", std::env::temp_dir().join("quarry-undo")) };
    let label = cfg.driver.label();
    let s = Session::connect(cfg).await.unwrap();
    s.set_read_only(false).await.unwrap();
    run(&s, create).await;
    let t = s.table_ref(None, "undo_t");
    let start = all(&s, "undo_t").await;
    assert_eq!(start.len(), 3, "{label}");
    // What the setup ran is listed as not undoable.
    assert!(s.saved_changes().iter().all(|c| matches!(c.state, UndoState::Impossible(_))));

    // One save: update two columns, a new key, an insert and a delete.
    s.apply_changes(
        &t,
        &[
            RowChange::Update { key: key(1), values: vec![("name".into(), "Änn's \\ new".into()), ("amount".into(), "7.25".into())] },
            RowChange::Insert { values: vec![("name".into(), "Dee".into())] },
            RowChange::Delete { key: key(3) },
        ],
        KeyKind::PrimaryKey,
    )
    .await
    .unwrap();
    let changed = all(&s, "undo_t").await;
    assert_ne!(changed, start, "{label}");
    let c = s.saved_changes()[0].clone();
    assert_eq!((c.what.as_str(), &c.state), ("1 row changed, 1 added, 1 deleted", &UndoState::Ready), "{label}");
    s.undo(c.id).await.unwrap();
    assert_eq!(all(&s, "undo_t").await, start, "{label}: every value is back");
    assert!(s.undo(c.id).await.is_err(), "only once");
    // The undo can be undone, which redoes the save.
    let redo = s.saved_changes()[0].clone();
    assert!(redo.what.starts_with("Undo of: "));
    s.undo(redo.id).await.unwrap();
    assert_eq!(all(&s, "undo_t").await, changed, "{label}: redone");
    let again = s.saved_changes()[0].id;
    s.undo(again).await.unwrap();
    assert_eq!(all(&s, "undo_t").await, start, "{label}");

    // A changed key.
    s.apply_changes(&t, &[RowChange::Update { key: key(2), values: vec![("name".into(), "B".into())] }], KeyKind::PrimaryKey).await.unwrap();
    let id = s.saved_changes()[0].id;
    // Someone else changes the same cell: refused, and nothing is touched.
    run(&s, "UPDATE undo_t SET name = 'other' WHERE id = 2").await;
    let e = s.undo(id).await.unwrap_err().to_string();
    assert!(e.contains("name of the row with id = 2 has changed since"), "{label}: {e}");
    assert_eq!(all(&s, "undo_t").await[1][1], "other".into());
    // Another column of that row is left as the other person set it.
    run(&s, "UPDATE undo_t SET name = 'B', amount = 99 WHERE id = 2").await;
    s.undo(id).await.unwrap();
    let row = all(&s, "undo_t").await[1].clone();
    assert_eq!((&row[1], row[2].display().starts_with("99")), (&start[1][1], true), "{label}");

    // A deleted row that is back already, an inserted row that is gone.
    s.apply_changes(&t, &[RowChange::Insert { values: vec![("name".into(), "E".into())] }], KeyKind::PrimaryKey).await.unwrap();
    let id = s.saved_changes()[0].id;
    run(&s, "DELETE FROM undo_t WHERE name = 'E'").await;
    assert!(s.undo(id).await.unwrap_err().to_string().contains("is gone"), "{label}");

    // Read-only mode refuses it.
    s.apply_changes(&t, &[RowChange::Delete { key: key(1) }], KeyKind::PrimaryKey).await.unwrap();
    s.set_read_only(true).await.unwrap();
    let id = s.saved_changes()[0].id;
    assert!(s.undo(id).await.is_err());
    s.set_read_only(false).await.unwrap();
    s.undo(id).await.unwrap();

    // Without a primary key it says so.
    let nopk: TableRef = s.table_ref(None, "undo_nopk");
    s.apply_changes(&nopk, &[RowChange::Update { key: vec![("a".into(), Value::Int(1))], values: vec![("a".into(), Value::Int(2))] }], KeyKind::AllColumns).await.unwrap();
    assert!(matches!(&s.saved_changes()[0].state, UndoState::Impossible(w) if w.contains("no primary key")));
    run(&s, "DROP TABLE undo_t; DROP TABLE undo_nopk").await;
}

const NOPK: &str = "DROP TABLE IF EXISTS undo_nopk; CREATE TABLE undo_nopk (a int); INSERT INTO undo_nopk VALUES (1);";

#[tokio::test]
async fn sqlite() {
    let mut c = ConnectionConfig::new(DriverKind::Sqlite);
    c.file_path = std::env::temp_dir().join(format!("undo-{}.db", std::process::id())).to_string_lossy().into();
    let _ = std::fs::File::create(&c.file_path);
    suite(c, &format!("{NOPK} CREATE TABLE undo_t (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, amount NUMERIC, at TEXT DEFAULT CURRENT_TIMESTAMP, data BLOB, doubled GENERATED ALWAYS AS (amount * 2) VIRTUAL);
        INSERT INTO undo_t (name, amount, at, data) VALUES ('Ann', 1.5, '2024-02-03', x'00ff10'), ('Bob', NULL, NULL, NULL), ('Cid', 3, '2024-01-01 10:11:12.123', x'');")).await;
}

#[tokio::test]
async fn postgres() {
    let Some(c) = config("QUARRY_TEST_PG", DriverKind::Postgres) else { return };
    suite(c, &format!("{NOPK} DROP TABLE IF EXISTS undo_t; CREATE TABLE undo_t (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text, amount numeric(10,4), at timestamptz DEFAULT now(), data bytea, tags text[], j jsonb, f float4, doubled numeric GENERATED ALWAYS AS (amount * 2) STORED);
        INSERT INTO undo_t (name, amount, at, data, tags, j, f) VALUES ('Ann', 1.5, '2024-02-03 04:05:06.123456+02', '\\x00ff10', '{{a,\"b c\"}}', '{{\"k\": [1, null]}}', 0.1), ('Bob', NULL, NULL, NULL, NULL, NULL, 'NaN'), ('Cid', 3, now(), '\\x', '{{}}', 'null', 1e30);")).await;
}

const MY: &str = "DROP TABLE IF EXISTS undo_t; CREATE TABLE undo_t (id int AUTO_INCREMENT PRIMARY KEY, name varchar(50), amount decimal(10,4), at datetime(6) DEFAULT CURRENT_TIMESTAMP(6) ON UPDATE CURRENT_TIMESTAMP(6), data blob, b bit(9), f double, doubled decimal(12,4) GENERATED ALWAYS AS (amount * 2) STORED);
        INSERT INTO undo_t (name, amount, at, data, b, f) VALUES ('Ann', 1.5, '2024-02-03 04:05:06.123456', x'00ff10', b'100000001', 0.1), ('Bob', NULL, NULL, NULL, NULL, NULL), ('Cid', 3, now(6), '', b'1', 1e200);";

#[tokio::test]
async fn mysql() {
    let Some(mut c) = config("QUARRY_TEST_MYSQL", DriverKind::MySql) else { return };
    c.startup_commands = "CREATE DATABASE IF NOT EXISTS q_undo; USE q_undo".into();
    suite(c, &format!("{NOPK} {MY}")).await;
}

#[tokio::test]
async fn mariadb() {
    let Some(mut c) = config("QUARRY_TEST_MARIADB", DriverKind::MariaDb) else { return };
    c.startup_commands = "CREATE DATABASE IF NOT EXISTS q_undo; USE q_undo".into();
    suite(c, &format!("{NOPK} {MY}")).await;
}

#[tokio::test]
async fn sql_server() {
    let Some(c) = config("QUARRY_TEST_MSSQL", DriverKind::SqlServer) else { return };
    suite(c, &format!("{NOPK} DROP TABLE IF EXISTS undo_t; CREATE TABLE undo_t (id int IDENTITY PRIMARY KEY, name nvarchar(50), amount decimal(10,4), at datetime2 DEFAULT sysdatetime(), data varbinary(max), old datetime, small smalldatetime, zoned datetimeoffset, g uniqueidentifier, t time(3), m money, f float, doubled AS (amount * 2));
        INSERT INTO undo_t (name, amount, at, data, old, small, zoned, g, t, m, f) VALUES (N'Ann', 1.5, '2024-02-03 04:05:06.1234567', 0x00ff10, '2024-01-01 10:11:12.123', '2024-01-01 10:11', '2024-01-01 10:11:12.1234567 +05:30', '6F9619FF-8B86-D011-B42D-00C04FC964FF', '10:11:12.123', 12.3456, 0.1), (N'Bob', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL), (N'Cid', 3, sysdatetime(), 0x, getdate(), getdate(), sysdatetimeoffset(), newid(), '23:59:59.999', -1, 1e200);")).await;
}
