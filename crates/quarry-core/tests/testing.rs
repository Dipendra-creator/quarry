//! "Just for testing" with real Docker. Runs only for the engines that are named:
//!
//!   QUARRY_TEST_DOCKER=postgres,mysql cargo test -p quarry-core --test testing
//!
//! SQL Server also needs QUARRY_TEST_ACCEPT_MSSQL_LICENSE=yes, from someone who
//! accepts Microsoft's terms.

use std::process::Command;

use quarry_core::testing::{self, Plan, Progress, State};
use quarry_core::{DriverKind, Outcome, Session, Value};

fn wanted() -> Vec<DriverKind> {
    std::env::var("QUARRY_TEST_DOCKER").unwrap_or_default().split(',').filter_map(DriverKind::parse).collect()
}

fn own_settings() {
    let dir = std::env::temp_dir().join(format!("quarry-docker-{}", std::process::id()));
    unsafe { std::env::set_var("QUARRY_CONFIG_DIR", dir) };
}

async fn look(kind: DriverKind, s: &Session) {
    let items = s.list_items(None).await.unwrap();
    if kind == DriverKind::Redis {
        assert!(items.iter().any(|i| i.name() == "customer:1"), "{items:?}");
    } else {
        for t in ["customers", "products", "orders"] {
            assert!(items.iter().any(|i| i.name() == t), "{kind:?}: no {t} in {items:?}");
        }
        assert_eq!(s.count(&s.table_ref(None, "orders"), &[]).await.unwrap(), 60);
    }
    if kind.is_relational() {
        let fks = s.structure(&s.table_ref(None, "orders")).await.unwrap().foreign_keys;
        assert_eq!(fks.len(), 2, "{kind:?}: {fks:?}");
        assert_eq!(s.structure(&s.table_ref(None, "customers")).await.unwrap().foreign_keys.len(), 1);
    }
    assert!(s.read_only());
    let answers = s.run_script(&testing::script(kind), None).await;
    assert_eq!(answers.len(), 4);
    for (a, e) in answers.iter().zip(testing::examples(kind)) {
        match &a.outcome {
            Outcome::Result(r) => {
                println!("{} | {} | {} rows, first {:?}", kind.label(), e.question, r.rows.len(), r.rows[0]);
                assert!(!r.rows.is_empty(), "{}", a.source);
            }
            Outcome::Error(e) => panic!("{kind:?}: {}\n{e}", a.source),
        }
    }
    if kind.is_sql() {
        let Outcome::Result(quiet) = &answers[0].outcome else { unreachable!() };
        let names: Vec<&Value> = quiet.rows.iter().map(|r| &r[0]).collect();
        assert!(names.contains(&&Value::Text("Dev Malhotra".into())) && names.contains(&&Value::Text("Kavya Rao".into())), "{names:?}");
        let Outcome::Result(best) = &answers[1].outcome else { unreachable!() };
        assert_eq!(best.rows.len(), 3, "one for each category");
        let Outcome::Result(months) = &answers[2].outcome else { unreachable!() };
        assert!(months.rows[0][2] == Value::Null && months.rows[1][2] != Value::Null, "{:?}", months.rows);
    }
}

async fn whole_life(kind: DriverKind) {
    if !wanted().contains(&kind) {
        return;
    }
    own_settings();
    let licensed = kind != DriverKind::SqlServer || std::env::var("QUARRY_TEST_ACCEPT_MSSQL_LICENSE").is_ok_and(|v| v == "yes");
    let steps = std::sync::Mutex::new(vec![]);
    let plan = testing::plan(kind).await.unwrap();
    let Plan::Make { port, .. } = plan else { panic!("{plan:?}") };
    let begun = std::time::Instant::now();
    let config = testing::open(kind, &plan, licensed, &|p| steps.lock().unwrap().push(p)).await.unwrap();
    println!("{} ready in {:.0?} on {port}", kind.label(), begun.elapsed());
    assert_eq!(steps.lock().unwrap().last(), Some(&Progress::Filling));
    assert_eq!((config.user.as_str(), config.password.as_deref()), ("root", Some("root")));
    look(kind, &Session::connect(config.clone()).await.unwrap()).await;
    // A wrong password does not get in.
    assert!(Session::connect(quarry_core::ConnectionConfig { password: Some("wrong".into()), ..config.clone() }).await.is_err());

    // Published on this computer only.
    let id = testing::connection_id(kind);
    let ports = Command::new("docker").args(["port", &id]).output().unwrap();
    let ports = String::from_utf8_lossy(&ports.stdout).into_owned();
    assert!(ports.trim().ends_with(&format!("-> 127.0.0.1:{port}")) && ports.trim().lines().count() == 1, "{ports}");

    assert_eq!(testing::plan(kind).await.unwrap(), Plan::Open { port });
    let there = testing::overview().await;
    assert!(there.docker.is_ok() && there.downloaded.contains(&kind));
    assert!(there.found.iter().any(|f| f.kind == kind && f.state == State::Running && f.port == port));

    testing::stop(kind).await.unwrap();
    let again = testing::plan(kind).await.unwrap();
    assert_eq!(again, Plan::Start { port });
    let begun = std::time::Instant::now();
    let config = testing::open(kind, &again, false, &|_| {}).await.unwrap();
    println!("{} started again in {:.0?}", kind.label(), begun.elapsed());
    look(kind, &Session::connect(config).await.unwrap()).await;

    testing::remove(kind).await.unwrap();
    assert!(!testing::overview().await.found.iter().any(|f| f.kind == kind));
}

macro_rules! engines {
    ($($name:ident $kind:ident),*) => { $(
        #[tokio::test]
        async fn $name() {
            whole_life(DriverKind::$kind).await;
        }
    )* };
}

engines!(
    postgres Postgres, mysql MySql, mariadb MariaDb, sql_server SqlServer, clickhouse ClickHouse,
    cockroachdb CockroachDb, yugabytedb YugabyteDb, tidb TiDb, redis Redis, mongodb MongoDb
);

/// A taken port is found before anything is made, a stopped one that lost its
/// port is made again, and containers of others are left alone.
#[tokio::test]
async fn ports_and_strangers() {
    if !wanted().contains(&DriverKind::Redis) || !std::env::var("QUARRY_TEST_DOCKER").unwrap().contains("ports") {
        return;
    }
    own_settings();
    let kind = DriverKind::Redis;
    let docker = |args: &[&str]| String::from_utf8_lossy(&Command::new("docker").args(args).output().unwrap().stdout).trim().to_string();
    // Somebody else's Redis on the usual port, with the very name Quarry would use.
    let stranger = docker(&["run", "-d", "--name", &testing::connection_id(kind), "-p", "127.0.0.1:6379:6379", "redis:8-alpine"]);
    let next = std::net::TcpListener::bind("127.0.0.1:6380").unwrap();
    let plan = testing::plan(kind).await.unwrap();
    let Plan::Make { port: 6381, taken: Some(t) } = &plan else { panic!("{plan:?}") };
    assert_eq!((t.port, t.by, t.again), (6379, None, false));
    testing::open(kind, &plan, false, &|_| {}).await.unwrap();
    testing::stop(kind).await.unwrap();
    // Its port goes to someone else meanwhile.
    let thief = std::net::TcpListener::bind("127.0.0.1:6381").unwrap();
    let plan = testing::plan(kind).await.unwrap();
    let Plan::Make { port: 6382, taken: Some(t) } = &plan else { panic!("{plan:?}") };
    assert_eq!((t.port, t.again), (6381, true));
    testing::open(kind, &plan, false, &|_| {}).await.unwrap();
    assert_eq!(testing::overview().await.found.iter().filter(|f| f.kind == kind).count(), 1);
    testing::remove(kind).await.unwrap();
    assert_eq!(docker(&["inspect", "-f", "{{.State.Running}}", &stranger]), "true", "the stranger's is left alone");
    docker(&["rm", "-f", "-v", &stranger]);
    drop((next, thief));
}

/// What Quarry says where Docker cannot be used, such as with Windows containers:
/// `QUARRY_TEST_DOCKER=reason`.
#[tokio::test]
async fn a_reason_when_docker_cannot_be_used() {
    if std::env::var("QUARRY_TEST_DOCKER").as_deref() != Ok("reason") {
        return;
    }
    own_settings();
    let why = testing::overview().await.docker.expect_err("Docker works here");
    println!("{why}");
    assert!(!why.starts_with("Docker says"), "in words of our own");
}
