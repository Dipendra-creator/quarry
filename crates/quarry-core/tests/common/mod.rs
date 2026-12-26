//! Throwaway databases for the tests that need two of them.
#![allow(dead_code)]

use std::sync::Arc;

use quarry_core::{ConnectionConfig, DriverKind, Session};

pub fn config(kind: DriverKind) -> Option<ConnectionConfig> {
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
pub async fn fresh(kind: DriverKind, name: &str) -> Option<Arc<Session>> {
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

pub async fn drop_db(kind: DriverKind, s: Arc<Session>) {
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

pub async fn run(s: &Session, sql: &str) {
    for o in s.run_script(sql, None).await {
        if let quarry_core::Outcome::Error(e) = o.outcome {
            panic!("{}: {e}", o.statement);
        }
    }
}
