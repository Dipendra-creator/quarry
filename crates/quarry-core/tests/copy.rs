//! Copying and comparing tables between every pair of SQL engines the live
//! tests are given (SQLite always).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use quarry_core::copy::{self, IfExists, Options};
use quarry_core::{ConnectionConfig, DriverKind, Session, TableRef, compare};

fn config(kind: DriverKind) -> Option<ConnectionConfig> {
    let var = match kind {
        DriverKind::Postgres => "QUARRY_TEST_PG",
        DriverKind::MySql => "QUARRY_TEST_MYSQL",
        DriverKind::MariaDb => "QUARRY_TEST_MARIADB",
        DriverKind::SqlServer => "QUARRY_TEST_MSSQL",
        _ => return Some(ConnectionConfig::new(DriverKind::Sqlite)),
    };
    let spec = std::env::var(var).ok()?;
    let p: Vec<&str> = spec.split(':').collect();
    let mut c = ConnectionConfig::new(kind);
    (c.host, c.port, c.user, c.password) = (p[0].into(), p[1].parse().ok(), p[2].into(), Some(p[3].into()));
    c.ssl_mode = quarry_core::SslMode::Disable;
    Some(c)
}

/// An empty database of its own.
async fn fresh(kind: DriverKind, name: &str) -> Option<Arc<Session>> {
    unsafe { std::env::set_var("QUARRY_CONFIG_DIR", std::env::temp_dir().join("quarry-copy")) };
    let mut c = config(kind)?;
    let name = format!("qc_{}_{name}", std::process::id());
    if kind == DriverKind::Sqlite {
        let path = std::env::temp_dir().join(format!("{name}.db"));
        let _ = std::fs::remove_file(&path);
        std::fs::File::create(&path).unwrap();
        c.file_path = path.to_string_lossy().into();
    } else {
        let s = Session::connect(c.clone()).await.unwrap();
        s.set_read_only(false).await.unwrap();
        s.execute(&format!("CREATE DATABASE {name}")).await.unwrap();
        c.database = name;
    }
    let s = Session::connect(c).await.unwrap();
    s.set_read_only(false).await.unwrap();
    Some(s)
}

async fn drop_db(kind: DriverKind, s: Arc<Session>) {
    let name = s.database();
    drop(s);
    if kind == DriverKind::Sqlite {
        return;
    }
    let c = Session::connect(config(kind).unwrap()).await.unwrap();
    c.set_read_only(false).await.unwrap();
    let sql = if kind == DriverKind::Postgres { format!("DROP DATABASE {name} WITH (FORCE)") } else { format!("DROP DATABASE {name}") };
    let _ = c.execute(&sql).await;
}

async fn run(s: &Session, sql: &str) {
    for o in s.run_script(sql, None).await {
        if let quarry_core::Outcome::Error(e) = o.outcome {
            panic!("{}: {e}", o.statement);
        }
    }
}

fn schema_for(kind: DriverKind) -> &'static str {
    match kind {
        DriverKind::Postgres => {
            "CREATE TYPE mood AS ENUM ('sad', 'it''s ok');
             CREATE TABLE teams (id smallint PRIMARY KEY, name varchar(40) NOT NULL UNIQUE);
             CREATE TABLE people (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, team_id smallint REFERENCES teams(id) ON DELETE CASCADE, boss_id bigint REFERENCES people(id),
                name text NOT NULL, big text, active boolean NOT NULL DEFAULT true, price numeric(12,4) DEFAULT 1.5, wide numeric, r real, f double precision, raw bytea,
                born date, woke time, made timestamp(3) DEFAULT now(), seen timestamptz, uid uuid DEFAULT gen_random_uuid(), doc jsonb, m mood, tags text[], twice numeric GENERATED ALWAYS AS (price * 2) STORED);
             CREATE INDEX people_name ON people (team_id, active);
             CREATE TABLE \"Odd Name\" (\"select\" int, \"b c\" varchar(10));"
        }
        DriverKind::MySql | DriverKind::MariaDb => {
            "CREATE TABLE teams (id smallint PRIMARY KEY, name varchar(40) NOT NULL UNIQUE);
             CREATE TABLE people (id bigint unsigned AUTO_INCREMENT PRIMARY KEY, team_id smallint, boss_id bigint unsigned,
                name varchar(200) NOT NULL, big longtext, active tinyint(1) NOT NULL DEFAULT 1, price decimal(12,4) DEFAULT 1.5, wide decimal(38,10), r float, f double, raw blob,
                born date, woke time, made datetime(3) DEFAULT CURRENT_TIMESTAMP(3), seen timestamp(6) NULL, uid char(36), doc json, m enum('sad', 'it''s ok') DEFAULT 'sad', tags varchar(50) DEFAULT 'a''b\\\\c',
                twice decimal(14,4) GENERATED ALWAYS AS (price * 2) STORED, note varchar(20) DEFAULT '7',
                FOREIGN KEY (team_id) REFERENCES teams(id) ON DELETE CASCADE, FOREIGN KEY (boss_id) REFERENCES people(id));
             CREATE INDEX people_name ON people (team_id, active);
             CREATE TABLE `Odd Name` (`select` int, `b c` varchar(10));"
        }
        DriverKind::SqlServer => {
            "CREATE TABLE teams (id smallint PRIMARY KEY, name nvarchar(40) NOT NULL UNIQUE);
             CREATE TABLE people (id bigint IDENTITY(1,1) PRIMARY KEY, team_id smallint REFERENCES teams(id) ON DELETE CASCADE, boss_id bigint REFERENCES people(id),
                name nvarchar(200) NOT NULL, big nvarchar(max), active bit NOT NULL DEFAULT 1, price decimal(12,4) DEFAULT 1.5, wide decimal(38,10), r real, f float, raw varbinary(max),
                born date, woke time, made datetime DEFAULT getdate(), seen datetimeoffset, uid uniqueidentifier DEFAULT newid(), doc nvarchar(max), m nvarchar(20) DEFAULT N'sad', tags nvarchar(50), twice AS (price * 2));
             CREATE INDEX people_name ON people (team_id, active);
             CREATE TABLE [Odd Name] ([select] int, [b c] nvarchar(10));"
        }
        _ => {
            "CREATE TABLE teams (id INTEGER PRIMARY KEY, name VARCHAR(40) NOT NULL UNIQUE);
             CREATE TABLE people (id INTEGER PRIMARY KEY AUTOINCREMENT, team_id INTEGER REFERENCES teams(id) ON DELETE CASCADE, boss_id INTEGER REFERENCES people(id),
                name TEXT NOT NULL, big TEXT, active BOOLEAN NOT NULL DEFAULT 1, price NUMERIC DEFAULT 1.5, wide TEXT, r REAL, f DOUBLE, raw BLOB,
                born DATE, woke TIME, made DATETIME DEFAULT CURRENT_TIMESTAMP, seen TEXT, uid TEXT, doc JSON, m TEXT DEFAULT 'sad', tags, twice GENERATED ALWAYS AS (price * 2) STORED);
             CREATE INDEX people_name ON people (team_id, active);
             CREATE TABLE \"Odd Name\" (\"select\" int, \"b c\" varchar(10));"
        }
    }
}

async fn fill(s: &Session) {
    let kind = s.kind();
    let d = s.dialect();
    let (n, raw, tags) = match kind {
        DriverKind::SqlServer => ("N", "0x00FF10", "'x'"),
        DriverKind::Postgres => ("", "'\\x00ff10'", "'{a,\"b c\"}'"),
        _ => ("", "X'00FF10'", "'x'"),
    };
    let zone = if kind.is_mysql() { "2024-02-03 04:05:06.123456" } else { "2024-02-03 04:05:06.123456+05:30" };
    let b = |on: bool| match kind {
        DriverKind::Postgres => on.to_string(),
        _ => i32::from(on).to_string(),
    };
    run(s, "INSERT INTO teams (id, name) VALUES (1, 'Red'), (2, 'Blue')").await;
    let mut rows = Vec::new();
    for i in 1..=1203 {
        rows.push(format!(
            "({}, {}, {n}'नमस्ते \\\\ o''neil {i}', {}, {}, {}.25, {}, 0.1, {}, {raw}, '19{:02}-03-04', '10:11:12', '2024-02-03 04:05:06.{:03}', '{zone}', '6f9619ff-8b86-d011-b42d-00c04fc9{:04x}', {n}'{{\"b\": [1, null, \"é\"], \"a\": {i}}}', {n}'it''s ok', {tags})",
            i % 2 + 1,
            if i > 1 { (i / 2).to_string() } else { "NULL".into() },
            if i == 5 { d.string_literal(&"long ".repeat(3000)) } else { "NULL".into() },
            b(i % 3 == 0),
            i,
            if i == 7 { "NULL".to_string() } else { format!("'{i}.0123456789'") },
            if i == 9 { "1e100".to_string() } else { format!("{i}.5") },
            i % 100,
            // datetime keeps 1/300 of a second.
            (i % 100) * 10,
            i
        ));
    }
    let columns = "team_id, boss_id, name, big, active, price, wide, r, f, raw, born, woke, made, seen, uid, doc, m, tags";
    for chunk in rows.chunks(400) {
        run(s, &format!("INSERT INTO people ({columns}) VALUES {}", chunk.join(",\n"))).await;
    }
    run(s, &format!("INSERT INTO people (name, active) VALUES ('only name', {})", b(true))).await;
    let odd = s.table_ref(None, "Odd Name");
    run(s, &format!("INSERT INTO {} VALUES (1, 'a'), (1, 'a'), (NULL, NULL)", d.table(&odd))).await;
}

async fn pair(source: &Session, to: DriverKind, tag: &str) {
    let Some(target) = fresh(to, tag).await else { return };
    let label = format!("{} to {}", source.kind().label(), to.label());
    let tables: Vec<TableRef> = ["people", "Odd Name", "teams"].iter().map(|n| source.table_ref(None, n)).collect();
    let options = Options { target_schema: None, if_exists: IfExists::Skip, rows: true };
    let plan = copy::plan(source, &target, &tables, &options).await.unwrap();
    assert_eq!(plan.tables[0].source.name, "Odd Name", "{label}");
    assert_eq!(plan.tables[1].source.name, "teams", "{label}: parents first");
    let result = copy::run(source, &target, &plan, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    for r in &result {
        assert!(r.complete(), "{label}: {r:?}\n{}", plan.sql());
        assert!(!r.warnings.iter().any(|w| w.contains("not made")), "{label}: {:?}\n{}", r.warnings, plan.sql());
    }
    let people = result.iter().find(|r| r.table.ends_with("people")).unwrap();
    assert_eq!((people.copied, people.target_rows), (1204, 1204), "{label}");

    // Every value arrived.
    for t in &tables {
        let there = target.table_ref(None, &t.name);
        let diff = compare::rows(source, t, &target, &there, 5).await.unwrap();
        assert!(diff.is_equal(), "{label} {}: {:#?}", t.name, diff);
        let n = if t.name == "people" { 1204 } else if t.name == "teams" { 2 } else { 3 };
        assert_eq!(diff.same, n, "{label} {}", t.name);
    }
    // The next automatic number follows the copied ones.
    run(&target, if to == DriverKind::Postgres { "INSERT INTO people (name, active) VALUES ('new', true)" } else { "INSERT INTO people (name, active) VALUES ('new', 1)" }).await;
    let max = target.execute("SELECT MAX(id) FROM people").await.unwrap().rows[0][0].display();
    assert_eq!(max, "1205", "{label}");
    // Links work there.
    assert!(target.execute("INSERT INTO people (name, active, team_id) VALUES ('x', NULL, 99)").await.is_err());

    // The copy's structure matches, apart from the computed column.
    let diff = compare::structure(source, &target, None, None).await.unwrap();
    let left: Vec<String> = diff.differences.iter().filter(|d| !d.what.contains("twice")).map(|d| format!("{}: {}", d.object, d.what)).collect();
    assert!(left.is_empty(), "{label}: {left:#?}");

    // Again: skipped by default; appending repeats the key and changes nothing.
    let plan = copy::plan(source, &target, &tables[..1], &options).await.unwrap();
    assert!(plan.tables[0].blocked.is_some());
    let append = Options { if_exists: IfExists::Append, ..options };
    let plan = copy::plan(source, &target, &tables, &append).await.unwrap();
    let r = copy::run(source, &target, &plan, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    let get = |n: &str| r.iter().find(|r| r.table.ends_with(n)).unwrap();
    assert!(get("teams").error.is_some() && get("people").error.is_some(), "{label}: {r:#?}");
    assert!(get("Odd Name").complete(), "{label}: no key, so rows are added: {r:#?}");
    assert_eq!(target.count(&target.table_ref(None, "people"), &[]).await.unwrap(), 1205, "{label}: a failed table leaves nothing");
    // Into an emptied table, appending works.
    run(&target, "UPDATE people SET boss_id = NULL; DELETE FROM people; DELETE FROM teams").await;
    let plan = copy::plan(source, &target, &tables, &append).await.unwrap();
    let r = copy::run(source, &target, &plan, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    assert!(r.iter().all(|r| r.complete()), "{label}: {r:#?}");
    drop_db(to, target).await;
}

async fn from(kind: DriverKind) {
    let Some(source) = fresh(kind, "src").await else { return };
    run(&source, schema_for(kind)).await;
    fill(&source).await;
    source.set_read_only(true).await.unwrap();
    for (i, to) in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer].into_iter().enumerate() {
        pair(&source, to, &format!("{}_{i}", kind.badge().to_lowercase())).await;
    }
    drop_db(kind, source).await;
}

#[tokio::test]
async fn from_sqlite() {
    from(DriverKind::Sqlite).await;
}

#[tokio::test]
async fn from_postgres() {
    from(DriverKind::Postgres).await;
}

#[tokio::test]
async fn from_mysql() {
    from(DriverKind::MySql).await;
}

#[tokio::test]
async fn from_mariadb() {
    from(DriverKind::MariaDb).await;
}

#[tokio::test]
async fn from_sql_server() {
    from(DriverKind::SqlServer).await;
}
