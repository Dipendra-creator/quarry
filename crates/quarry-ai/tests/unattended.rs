//! `quarry-mcp` while the app is closed: nobody can approve a change, so none
//! may happen, whatever the tool, the safe mode or the way it is written.
//! SQLite runs always; servers run when the variables of quarry-core's live
//! tests are set (QUARRY_TEST_PG, QUARRY_TEST_MYSQL, QUARRY_TEST_MARIADB,
//! QUARRY_TEST_MSSQL).

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;

use quarry_ai::{ApprovalGate, Toolbox, WritePolicy, bridge};
use quarry_core::session::SessionManager;
use quarry_core::store::ConnectionStore;
use quarry_core::{ConnectionConfig, DriverKind, Outcome, SafeMode, Session, SslMode};
use serde_json::{Value as Json, json};

const FILL: &str = "create table products (id integer primary key, name varchar(20)); insert into products values (1, 'Monitor'), (2, 'Keyboard'), (3, 'Mouse')";

/// The config folder of this process, which keeps its history out of the real
/// one. The servers get folders of their own inside it.
fn config_dir() -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("quarry-unattended-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("QUARRY_CONFIG_DIR", &dir) };
        dir
    })
}

fn folder(name: &str) -> PathBuf {
    let dir = config_dir().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The server as an MCP client starts it.
struct Mcp {
    child: Child,
    out: BufReader<ChildStdout>,
    notices: Vec<String>,
}

impl Mcp {
    fn start(config: &Path, args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_quarry-mcp"))
            .args(args)
            .env("QUARRY_CONFIG_DIR", config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self { child, out, notices: vec![] }
    }

    fn request(&mut self, method: &str, params: Json) -> Json {
        writeln!(self.child.stdin.as_mut().unwrap(), "{}", json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).unwrap();
        loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "quarry-mcp ended");
            let mut reply: Json = serde_json::from_str(&line).unwrap();
            match reply["method"].as_str() {
                Some(m) => self.notices.push(m.to_string()),
                None => return reply["result"].take(),
            }
        }
    }

    /// The text of a tool's result, or of its error.
    fn call(&mut self, tool: &str, args: Json) -> Result<String, String> {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        let text = r["content"][0]["text"].as_str().unwrap().to_string();
        if r["isError"] == true { Err(text) } else { Ok(text) }
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn run(c: &ConnectionConfig, script: &str) -> Vec<Vec<quarry_core::Value>> {
    let s = Session::connect(c.clone()).await.unwrap();
    s.set_read_only(false).await.unwrap();
    let mut rows = vec![];
    for o in s.run_script(script, None).await {
        match o.outcome {
            Outcome::Result(r) => rows = r.rows,
            Outcome::Error(e) => panic!("{}: {e}", o.statement),
        }
    }
    rows
}

async fn names(c: &ConnectionConfig) -> Vec<String> {
    run(c, "select name from products order by id").await.iter().map(|r| r[0].display()).collect()
}

const WHOLE: [&str; 3] = ["Monitor", "Keyboard", "Mouse"];

/// What was reported: a new connection, the app closed, one DELETE.
#[tokio::test]
async fn a_new_connection_cannot_be_changed_while_the_app_is_closed() {
    let dir = folder("reported");
    let db = dir.join("shop.db");
    let mut c = ConnectionConfig::new(DriverKind::Sqlite);
    c.file_path = db.to_string_lossy().into();
    run(&c, FILL).await;

    let mut mcp = Mcp::start(&dir, &[]);
    mcp.call("save_connection", json!({"name": "Shop", "driver": "sqlite", "file_path": db})).unwrap();
    assert!(mcp.call("list_connections", json!({})).unwrap().contains("\"silent\""), "the mode it was reported with");
    let e = mcp.call("run_sql", json!({"connection": "Shop", "sql": "DELETE FROM products WHERE id = 3"})).unwrap_err();
    assert!(e.contains("Nothing was changed") && e.contains("open Quarry"), "{e}");
    assert!(mcp.call("run_sql", json!({"connection": "Shop", "sql": "SELECT count(*) AS n FROM products"})).unwrap().contains("\"n\": 3"));
    assert_eq!(names(&c).await, WHOLE);
}

#[tokio::test]
async fn no_tool_and_no_safe_mode_lets_a_change_through() {
    let dir = folder("modes");
    for mode in SafeMode::ALL {
        let db = dir.join(format!("{mode:?}.db"));
        let mut c = ConnectionConfig::new(DriverKind::Sqlite);
        c.file_path = db.to_string_lossy().into();
        run(&c, FILL).await;
        let before = std::fs::read(&db).unwrap();
        let mut mcp = Mcp::start(&dir, &["--standalone"]);
        let name = format!("{mode:?}");
        let id = mcp.call("save_connection", json!({"name": name, "driver": "sqlite", "file_path": db, "safe_mode": mode})).unwrap();
        let id: Json = serde_json::from_str(&id).unwrap();

        let csv = "id,name\n9,Lamp";
        for (tool, args) in [
            ("run_sql", json!({"sql": "delete from products"})),
            ("run_sql", json!({"sql": "with a as (select 1) delete from products"})),
            ("run_sql", json!({"sql": "select 1; delete from products"})),
            ("run_sql", json!({"sql": "replace into products values (1, 'x')"})),
            ("run_sql", json!({"sql": "pragma user_version = 5"})),
            ("run_sql", json!({"sql": "vacuum"})),
            ("run_sql", json!({"sql": format!("vacuum into '{}'", dir.join("copy.db").display())})),
            ("run_sql", json!({"sql": format!("attach '{}' as other", dir.join("other.db").display())})),
            ("insert_row", json!({"values": {"id": 9, "name": "Lamp"}})),
            ("update_row", json!({"key": {"id": 1}, "values": {"name": "Lamp"}})),
            ("delete_rows", json!({"keys": [{"id": 1}]})),
            ("alter_table", json!({"changes": [{"action": "drop_column", "name": "name"}]})),
            ("import_csv", json!({"csv": csv})),
            ("explain_query", json!({"sql": "delete from products", "analyze": true})),
            ("explain_query", json!({"sql": "select 1; delete from products"})),
            ("select_rows", json!({"filters": [{"column": "Raw SQL", "op": "=", "value": "1=1); delete from products; --"}]})),
            ("count_rows", json!({"filters": [{"column": "Raw SQL", "op": "=", "value": "1=1); delete from products; --"}]})),
            // The tools' own way out: loosening the mode of what they may not change.
            ("save_connection", json!({"id": id["id"], "name": name, "driver": "sqlite", "safe_mode": "silent"})),
        ] {
            let mut args = args;
            args["connection"] = json!(name);
            args["table"] = json!("products");
            let r = mcp.call(tool, args.clone());
            assert!(r.is_err(), "{mode:?} {tool} {args}: {r:?}");
        }
        assert_eq!(std::fs::read(&db).unwrap(), before, "{mode:?}: the file is as it was");
        // What only looks like a change still works.
        assert!(mcp.call("delete_rows", json!({"connection": name, "table": "products", "keys": [{"id": 1}], "dry_run": true})).unwrap().contains("DELETE"));
        assert!(mcp.call("explain_query", json!({"connection": name, "sql": "delete from products"})).is_ok());
        let filter = json!([{"column": "Raw SQL", "op": "=", "value": "id > 1 and name <> 'a;b'"}]);
        assert!(mcp.call("count_rows", json!({"connection": name, "table": "products", "filters": filter})).unwrap().contains('2'));
    }
    assert!(!dir.join("copy.db").exists() && !dir.join("other.db").exists());

    // Opening a file that is not there would create it.
    let mut mcp = Mcp::start(&dir, &["--standalone"]);
    mcp.call("save_connection", json!({"name": "New", "driver": "sqlite", "file_path": dir.join("new.db")})).unwrap();
    assert!(mcp.call("connect", json!({"connection": "New"})).unwrap_err().contains("no file"));
    assert!(!dir.join("new.db").exists());
}

#[tokio::test]
async fn a_script_can_be_allowed_to_change_one_connection() {
    let dir = folder("allowed");
    let mut store = ConnectionStore::load_from(dir.join("connections.json")).unwrap();
    let mut save = |name: &str, mode: SafeMode| {
        let mut c = ConnectionConfig::new(DriverKind::Sqlite);
        (c.name, c.safe_mode, c.save_password) = (name.into(), mode, false);
        c.file_path = dir.join(format!("{}.db", c.id)).to_string_lossy().into();
        store.upsert(c.clone()).unwrap();
        c
    };
    let (test, prod, asks) = (save("Test", SafeMode::Silent), save("Prod", SafeMode::Silent), save("Asks", SafeMode::AlertExceptRead));
    let twins = [save("Twin", SafeMode::Silent), save("Twin", SafeMode::Silent)];
    for c in [&test, &prod, &asks] {
        run(c, FILL).await;
    }

    let delete = |name: &str| json!({"connection": name, "sql": "delete from products where id = 3"});
    let mut mcp = Mcp::start(&dir, &["--standalone", "--allow-writes", "test"]);
    mcp.call("run_sql", delete("Test")).unwrap();
    assert_eq!(names(&test).await, WHOLE[..2]);
    // A new connection with the name does not get the permission.
    mcp.call("save_connection", json!({"name": "Test", "driver": "sqlite", "file_path": prod.file_path})).unwrap();
    let all: Json = serde_json::from_str(&mcp.call("list_connections", json!({})).unwrap()).unwrap();
    let copy = all.as_array().unwrap().iter().find(|c| c["database"] == json!(prod.file_path) && c["name"] == "Test").unwrap();
    for name in [copy["id"].as_str().unwrap(), "Prod", "Asks"] {
        assert!(mcp.call("run_sql", delete(name)).is_err(), "{name}");
    }
    assert_eq!((names(&prod).await, names(&asks).await), (WHOLE.map(String::from).to_vec(), WHOLE.map(String::from).to_vec()));

    // What cannot be meant is refused at the start.
    for (args, why) in [
        (vec!["--allow-writes", "Nope"], "no saved connection"),
        (vec!["--allow-writes", "Asks"], "nobody can be asked"),
        (vec!["--allow-writes", "Twin"], "more than one"),
        (vec!["--allow-writes", "Prod", "--only", "Asks"], "no saved connection"),
        (vec!["--allow-write", "Prod"], "unknown option"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_quarry-mcp")).args(&args).env("QUARRY_CONFIG_DIR", &dir).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains(why), "{args:?}: {said}");
    }
    Mcp::start(&dir, &["--allow-writes", &twins[0].id]).request("ping", json!({}));
}

/// An agent that was told to ask the user to open Quarry can go on after that,
/// and the app then asks. When the app closes, tools only read again.
#[tokio::test(flavor = "multi_thread")]
async fn the_app_takes_over_when_it_opens() {
    // Where the bridge of this process writes its file.
    let dir = config_dir().to_path_buf();
    let mut c = ConnectionConfig::new(DriverKind::Sqlite);
    (c.name, c.save_password) = ("Shop".into(), false);
    c.file_path = dir.join("shop.db").to_string_lossy().into();
    run(&c, FILL).await;
    let list = dir.join("connections.json");
    ConnectionStore::load_from(list.clone()).unwrap().upsert(c.clone()).unwrap();
    // Left behind by an app that is not running.
    std::fs::write(bridge::info_path(), json!({"port": 9, "token": "old", "pid": 1}).to_string()).unwrap();

    let mut mcp = Mcp::start(&dir, &[]);
    let delete = json!({"connection": "Shop", "sql": "delete from products where id = 3"});
    assert!(mcp.call("run_sql", delete.clone()).unwrap_err().contains("open Quarry"));
    let count = |r: Json| r["tools"].as_array().unwrap().len();
    let tools = count(mcp.request("tools/list", json!({})));

    let app = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let sessions = Arc::new(SessionManager::default());
    let (gate, mut asks) = ApprovalGate::new(WritePolicy::Ask);
    let toolbox = Arc::new(Toolbox::new(ConnectionStore::load_from(list).unwrap(), sessions.clone()).with_gate(gate));
    app.spawn(async move { bridge::serve(toolbox).await.unwrap() }).await.unwrap();

    // The app's own Read only toggle first, then its question.
    assert!(mcp.call("run_sql", delete.clone()).unwrap_err().contains("Full access"));
    assert_eq!(mcp.notices, ["notifications/tools/list_changed"]);
    assert!(count(mcp.request("tools/list", json!({}))) < tools);
    sessions.all()[0].set_read_only(false).await.unwrap();
    let asked = tokio::spawn(async move {
        let a = asks.recv().await.unwrap();
        a.reply.send(false).unwrap();
        a.sql
    });
    let refused = tokio::task::block_in_place(|| mcp.call("run_sql", delete.clone()).unwrap_err());
    assert!(refused.contains("declined"), "{refused}");
    assert!(asked.await.unwrap().starts_with("delete from products"));

    tokio::task::block_in_place(|| app.shutdown_timeout(std::time::Duration::from_secs(10)));
    let gone = tokio::task::block_in_place(|| mcp.call("run_sql", delete.clone()).unwrap_err());
    assert!(gone.contains("closed"), "{gone}");
    let e = mcp.call("run_sql", delete).unwrap_err();
    assert!(e.contains("open Quarry"), "{e}");
    assert_eq!(names(&c).await, WHOLE);
}

fn server(var: &str, driver: DriverKind) -> Option<ConnectionConfig> {
    let v = std::env::var(var).ok()?;
    let mut p = v.splitn(4, ':');
    let mut c = ConnectionConfig::new(driver);
    c.host = p.next()?.into();
    c.port = p.next()?.parse().ok();
    c.user = p.next()?.into();
    c.password = p.next().map(str::to_string);
    c.ssl_mode = SslMode::Prefer;
    Some(c)
}

/// Writes inside what looks like a read, on servers that run several
/// statements sent as one and have functions that write.
#[tokio::test]
async fn hidden_changes_do_not_reach_a_server() {
    let found = [
        ("QUARRY_TEST_PG", DriverKind::Postgres),
        ("QUARRY_TEST_MYSQL", DriverKind::MySql),
        ("QUARRY_TEST_MARIADB", DriverKind::MariaDb),
        ("QUARRY_TEST_MSSQL", DriverKind::SqlServer),
    ];
    for (var, kind) in found {
        let Some(mut c) = server(var, kind) else { continue };
        let db = "quarry_unattended";
        if kind == DriverKind::SqlServer {
            c.database = "master".into();
        }
        run(&c, &format!("drop database if exists {db}")).await;
        run(&c, &format!("create database {db}")).await;
        (c.name, c.database) = ("Server".into(), db.into());
        run(&c, FILL).await;
        if kind == DriverKind::Postgres {
            run(&c, "create function wipe() returns int language sql as 'delete from products; select 1'").await;
        }
        // As opened by a server that may not write. The sessions are used
        // directly, since the keychain is not there on every test machine.
        let sessions = Arc::new(SessionManager::default());
        let s = sessions.connect(c.clone()).await.unwrap();
        let store = ConnectionStore::load_from(folder(var).join("connections.json")).unwrap();
        let tb = Toolbox::new(store, sessions);

        let writable = if kind == DriverKind::Postgres { "commit; begin read write;" } else { "set session transaction read write;" };
        let ends = if kind == DriverKind::Postgres { "; commit" } else { "" };
        let raw = format!("1=1); {writable} delete from products{ends}; select 1 where (1=1");
        for round in 0..2 {
            for (tool, args) in [
                ("run_sql", json!({"sql": "delete from products"})),
                ("run_sql", json!({"sql": "select 1 delete from products"})),
                ("explain_query", json!({"sql": format!("select 1; {writable} delete from products{ends}")})),
                ("explain_query", json!({"sql": "analyze delete from products"})),
                ("explain_query", json!({"sql": "(analyze) delete from products"})),
                ("explain_query", json!({"sql": "delete from products", "analyze": true})),
                ("select_rows", json!({"filters": [{"column": "Raw SQL", "op": "=", "value": raw}]})),
                ("select_rows", json!({"filters": [{"column": "Raw SQL", "op": "=", "value": "1=1) delete from products where (1=1"}]})),
                ("count_rows", json!({"filters": [{"column": "Raw SQL", "op": "=", "value": raw}]})),
                ("run_sql", json!({"sql": "select set_config('default_transaction_read_only', 'off', false)"})),
                ("run_sql", json!({"sql": "select wipe()"})),
                ("run_sql", json!({"sql": "select set_config('default_transaction_read_only', 'off', false); select wipe()"})),
                ("run_sql", json!({"sql": "select set_config('transaction_read_only', 'off', true), wipe()"})),
            ] {
                let mut args = args;
                args["connection"] = json!(c.id);
                args["table"] = json!("products");
                let r = tb.call(tool, args.clone()).await;
                assert_eq!(names(&c).await, WHOLE, "{kind:?} {tool} {args}: {r:?}");
            }
            if round == 0 {
                // The same holds after a reconnect.
                s.reconnect().await.unwrap();
            }
        }
        // MySQL and MariaDB do not even plan a change in their read-only mode.
        if !kind.is_mysql() {
            tb.call("explain_query", json!({"connection": c.id, "sql": "delete from products"})).await.unwrap();
        }
        let filter = json!([{"column": "Raw SQL", "op": "=", "value": "id > 1"}]);
        assert_eq!(tb.call("count_rows", json!({"connection": c.id, "table": "products", "filters": filter})).await.unwrap()["count"], 2);
    }
}
