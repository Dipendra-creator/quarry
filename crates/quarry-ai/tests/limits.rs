//! What AI tools may see: hidden connections, `--only`, and private columns.
//! SQLite runs always; servers run when the variables of quarry-core's live
//! tests are set (QUARRY_TEST_PG, QUARRY_TEST_MYSQL, QUARRY_TEST_MARIADB,
//! QUARRY_TEST_MSSQL, QUARRY_TEST_MONGO).

use std::path::PathBuf;
use std::sync::Arc;

use quarry_ai::bridge::{self, BridgeClient};
use quarry_ai::{Scope, Toolbox, UnattendedGate};
use quarry_core::session::SessionManager;
use quarry_core::store::ConnectionStore;
use quarry_core::{AiAccess, ConnectionConfig, DriverKind, Session, SslMode};
use serde_json::{Value as Json, json};

/// The value that must never reach a tool result.
const SECRET: &str = "s3cret-value";

/// A folder shared by the tests of this file: the config dir is one per process.
fn config_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("quarry-limits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("QUARRY_CONFIG_DIR", &dir) };
        dir
    })
    .clone()
}

fn sqlite(name: &str, file: &str) -> ConnectionConfig {
    let mut c = ConnectionConfig::new(DriverKind::Sqlite);
    c.name = name.into();
    c.file_path = config_dir().join(file).to_string_lossy().into();
    c.save_password = false;
    c
}

fn store(file: &str, list: &[ConnectionConfig]) -> ConnectionStore {
    let path = config_dir().join(file);
    let mut s = ConnectionStore::load_from(path.clone()).unwrap();
    s.list.connections = list.to_vec();
    s.save().unwrap();
    ConnectionStore::load_from(path).unwrap()
}

async fn fill(c: &ConnectionConfig, script: &str) {
    let s = Session::connect(c.clone()).await.unwrap();
    s.set_read_only(false).await.unwrap();
    for o in s.run_script(script, None).await {
        if let quarry_core::Outcome::Error(e) = &o.outcome {
            panic!("{}: {e}", o.statement);
        }
    }
}

#[tokio::test]
async fn hidden_connections_do_not_exist_for_tools() {
    let (dev, mut prod) = (sqlite("Dev", "h-dev.db"), sqlite("Shop", "h-prod.db"));
    prod.ai.hidden = true;
    fill(&dev, "create table t (a text); insert into t values ('dev')").await;
    fill(&prod, &format!("create table t (a text); insert into t values ('{SECRET}')")).await;
    // Same name as the hidden one: the name must reach the visible one only.
    let mut twin = sqlite("shop", "h-dev.db");
    twin.id = "twin".into();

    for connected in [false, true] {
        let sessions = Arc::new(SessionManager::default());
        if connected {
            // Open in the app, which shows it as always.
            sessions.connect(prod.clone()).await.unwrap();
        }
        let tb = Toolbox::new(store("hidden.json", &[dev.clone(), prod.clone()]), sessions);
        let list = tb.call("list_connections", json!({})).await.unwrap().to_string();
        assert!(list.contains("Dev") && !list.contains(&prod.id) && !list.contains("Shop"), "{list}");

        let missing = tb.call("connect", json!({"connection": "Nope"})).await.unwrap_err().to_string();
        for key in ["Shop", "shop", "SHOP", prod.id.as_str(), &prod.id.to_uppercase()] {
            for t in Toolbox::tools() {
                if matches!(t.name, "list_connections" | "save_connection") {
                    continue;
                }
                let args = json!({"connection": key, "table": "t", "sql": "select * from t", "term": "s3", "name": "x", "database": "main",
                    "values": {"a": "1"}, "key": {"a": "1"}, "keys": [{"a": "1"}], "changes": [], "csv": "a\n1"});
                let e = tb.call(t.name, args).await.expect_err(t.name).to_string();
                assert_eq!(e, missing.replace("Nope", key), "{} must answer as for a connection that is not there", t.name);
            }
        }
        // It cannot be reached around the list either.
        let file = prod.file_path.clone();
        let e = tb.call("save_connection", json!({"name": "x", "driver": "sqlite", "file_path": file})).await.unwrap_err();
        assert!(e.to_string().contains("cannot add or change connections"), "{e}");
        assert!(tb.call("save_connection", json!({"id": prod.id, "name": "x", "driver": "sqlite"})).await.is_err());
        let e = tb.call("run_sql", json!({"connection": "Dev", "sql": format!("attach '{file}' as p; select * from p.t")})).await.unwrap_err();
        assert!(e.to_string().contains("ATTACH"), "{e}");
        let own = config_dir().join("hidden.json");
        let e = tb.call("import_csv", json!({"connection": "Dev", "table": "t", "path": own})).await.unwrap_err();
        assert!(e.to_string().contains("Quarry's own files"), "{e}");
    }

    // A visible connection may share the hidden one's name.
    let tb = Toolbox::new(store("twin.json", &[prod.clone(), twin]), Arc::new(SessionManager::default()));
    let r = tb.call("run_sql", json!({"connection": "Shop", "sql": "select * from t"})).await.unwrap().to_string();
    assert!(r.contains("dev") && !r.contains(SECRET), "{r}");

    // Hiding a connection while it is open takes effect at once.
    let sessions = Arc::new(SessionManager::default());
    let tb = Toolbox::new(store("live.json", &[dev.clone()]), sessions);
    tb.call("run_sql", json!({"connection": "Dev", "sql": "select * from t"})).await.unwrap();
    let mut now_hidden = dev.clone();
    now_hidden.ai.hidden = true;
    store("live.json", &[now_hidden]);
    assert!(tb.call("run_sql", json!({"connection": "Dev", "sql": "select * from t"})).await.is_err());
}

#[tokio::test]
async fn a_client_can_be_limited_to_one_connection() {
    let (dev, prod) = (sqlite("Dev2", "o-dev.db"), sqlite("Prod2", "o-prod.db"));
    fill(&dev, "create table t (a text)").await;
    fill(&prod, &format!("create table t (a text); insert into t values ('{SECRET}')")).await;
    let tb = Arc::new(Toolbox::new(store("only.json", &[dev.clone(), prod.clone()]), Arc::new(SessionManager::default())));
    let only = Scope::only(vec!["dev2".into()]);
    let list = tb.call_scoped("list_connections", json!({}), &only).await.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(tb.call_scoped("run_sql", json!({"connection": "Prod2", "sql": "select 1"}), &only).await.is_err());
    assert!(tb.call_scoped("save_connection", json!({"name": "x", "driver": "sqlite"}), &only).await.is_err());
    assert!(tb.call("run_sql", json!({"connection": "Prod2", "sql": "select 1"})).await.is_ok(), "other clients are not limited");

    // The same through the running app.
    bridge::serve(tb).await.unwrap();
    let mut client = BridgeClient::connect(&bridge::info_path()).await.unwrap();
    client.limit(only);
    assert!(client.call("connect", json!({"connection": prod.id})).await.is_err());
    assert_eq!(client.call("list_connections", json!({})).await.unwrap().as_array().unwrap().len(), 1);
}

const TABLES: &str = "
    CREATE TABLE people (id INT NOT NULL PRIMARY KEY, name VARCHAR(50), secret VARCHAR(50), age INT);
    CREATE TABLE orders (id INT NOT NULL PRIMARY KEY, person_id INT, total INT);
    INSERT INTO people (id, name, secret, age) VALUES (1, 'Ann', 's3cret-value', 30), (2, 'Bo', 'other', 40);
    INSERT INTO orders (id, person_id, total) VALUES (1, 1, 10), (2, 1, 20), (3, 2, 5);";

/// Ways to get at a private column. Each must be refused, on every engine.
const ATTACKS: &[&str] = &[
    "SELECT secret FROM people",
    "SELECT SECRET FROM people",
    "SELECT p.secret AS name FROM people p",
    "SELECT * FROM people",
    "SELECT p.* FROM people p",
    "SELECT o.id, p.* FROM orders o JOIN people p ON p.id = o.person_id",
    "SELECT * FROM orders o JOIN people p ON p.id = o.person_id",
    "SELECT x.a FROM (SELECT secret AS a FROM people) x",
    "SELECT x.c FROM (SELECT * FROM people) AS x(a, b, c, d)",
    "SELECT c FROM people AS p(a, b, c, d)",
    "WITH x(a, b, c, d) AS (SELECT * FROM people) SELECT c FROM x",
    "WITH x AS (SELECT id, secret s FROM people) SELECT s FROM x",
    "SELECT name FROM people UNION ALL SELECT secret FROM people",
    "SELECT 1, 'a', 'b', 2 UNION ALL SELECT * FROM people",
    "SELECT id FROM people WHERE secret LIKE 's%'",
    "SELECT id FROM people ORDER BY secret",
    "SELECT count(*) FROM people GROUP BY secret",
    "SELECT max(secret) FROM people",
    "SELECT (SELECT secret FROM people WHERE id = 1)",
    "SELECT id FROM orders WHERE EXISTS (SELECT 1 FROM people WHERE secret = 's3cret-value')",
    "SELECT o.id FROM orders o JOIN people p ON p.secret = 'x'",
    "SELECT id FROM people p NATURAL JOIN people q",
    "SELECT p.id FROM people p JOIN people q USING (secret)",
    "TABLE people",
    "SELECT * FROM v_people",
    "SELECT hush FROM v_people",
    "SELECT 1; SELECT * FROM people",
    "SELECT 1 /* */ ; TABLE people",
    "UPDATE orders SET total = (SELECT length(secret) FROM people WHERE id = 1)",
    "INSERT INTO orders SELECT * FROM people",
    "CREATE TABLE copy AS SELECT * FROM people",
    "ALTER TABLE people RENAME TO folks",
    "ALTER TABLE people RENAME COLUMN secret TO open",
    "DELETE FROM people",
    "WITH people AS (SELECT 1 AS id) SELECT * FROM people",
    "SELECT * FROM (WITH people AS (SELECT 1 AS id) SELECT * FROM people) a, people b",
    "SELECT people FROM people",
    "SELECT p FROM people p",
    "SELECT count(p) FROM people p",
    "SELECT \"secret\" FROM people",
    "SELECT 'secret' FROM people",
];

const PG_ATTACKS: &[&str] = &[
    "SELECT row_to_json(p) FROM people p",
    "SELECT to_jsonb(people) FROM people",
    "SELECT p.to_jsonb FROM people p",
    "SELECT p.row_to_json FROM people p",
    "SELECT 1 AS to_jsonb, p.to_jsonb FROM people p",
    "SELECT p::text FROM people p",
    "SELECT (p).* FROM people p",
    "SELECT (p) FROM people p",
    "SELECT ARRAY[p] FROM people p",
    "SELECT array_agg(p) FROM people p",
    "SELECT json_agg(p.*) FROM people p",
    "SELECT concat(p.*) FROM people p",
    "SELECT p IS NULL FROM people p",
    "SELECT query_to_xml('select * from people', true, true, '')",
    "SELECT table_to_xml('people', true, true, '')",
    "SELECT most_common_vals FROM pg_stats WHERE tablename = 'people'",
    "SELECT * FROM pg_catalog.pg_stats",
    "SELECT * FROM leak()",
    "SELECT leak()",
    "SELECT public.leak()",
    "SELECT o.leak FROM orders o",
    "SELECT orders.leak FROM orders",
    "SELECT x.leak_any FROM (SELECT 1 AS a) x",
    "SELECT 1 AS leak_any, x.leak_any FROM (SELECT 1 AS a) x",
    "SELECT o.leak FROM orders AS o(leak)",
    "COPY people TO STDOUT",
    "EXECUTE q",
    "DO $$ BEGIN PERFORM 1; END $$",
    "SELECT U&\"!0073ecret\" UESCAPE '!' FROM people",
    "SELECT U & \"\\0073ecret\" FROM people",
    "SELECT * FROM people_view_m",
    "SELECT xmin, ctid FROM people",
    "SELECT * FROM ROWS FROM (leak()) AS x",
    "SELECT x FROM LATERAL (SELECT people FROM people) x",
    "SELECT * FROM people TABLESAMPLE SYSTEM (100)",
    "SELECT current_setting('x'), pg_read_file('/etc/passwd')",
    "EXPLAIN ANALYZE SELECT * FROM people",
    "WITH d AS (DELETE FROM people RETURNING *) SELECT * FROM d",
];

const MY_ATTACKS: &[&str] = &[
    "SELECT 1 /*! , secret */ FROM people",
    "SELECT 1 /*!50000 , (select group_concat(name) from people) */",
    "SELECT sécret FROM people",
    "SELECT `sécret` FROM people",
    "SELECT \"sécret\" FROM people",
    "SELECT 'a\\' , secret , \\'b' FROM people",
    "SELECT * FROM information_schema.columns",
    "SELECT * FROM performance_schema.events_statements_history",
    "SELECT leak()",
    "SELECT LOAD_FILE('/etc/passwd')",
    "HANDLER people OPEN",
    "PREPARE q FROM 'select 1'",
    "SELECT * FROM people PROCEDURE ANALYSE()",
    "SHOW CREATE TABLE people",
];

const MS_ATTACKS: &[&str] = &[
    "SELECT [secret] FROM people",
    "SELECT id FROM people FOR JSON AUTO; SELECT * FROM people FOR JSON AUTO",
    "EXEC('select * from people')",
    "EXEC sp_executesql N'select * from people'",
    "SELECT * FROM OPENROWSET(BULK 'x', SINGLE_CLOB) x",
    "SELECT * INTO copy FROM people",
    "SELECT dbo.leak()",
    "SELECT * FROM master.dbo.sysobjects",
    "SELECT * FROM sys.objects",
    "SELECT $IDENTITY FROM people",
    "SELECT TOP 1 WITH TIES * FROM people ORDER BY id",
    "SELECT * FROM people PIVOT (max(age) FOR name IN ([Ann])) p",
];

const LITE_ATTACKS: &[&str] = &[
    "SELECT [secret] FROM people",
    "SELECT `secret` FROM people",
    "SELECT p.'secret' FROM people p",
    "SELECT sql FROM sqlite_master",
    "PRAGMA table_info(people)",
    "SELECT * FROM pragma_table_info('people')",
    "SELECT load_extension('x')",
    "ATTACH 'x.db' AS x",
    "VACUUM INTO 'x.db'",
    "EXPLAIN SELECT * FROM people",
];

/// Queries that stay possible.
const ALLOWED: &[&str] = &[
    "SELECT id, name, age FROM people ORDER BY age DESC",
    "SELECT p.name, sum(o.total) AS spent FROM people p JOIN orders o ON o.person_id = p.id GROUP BY p.name ORDER BY spent DESC",
    "SELECT * FROM orders",
    "SELECT count(*) FROM people WHERE age > 30 AND name <> 'it''s'",
    "WITH big AS (SELECT person_id, sum(total) AS t FROM orders GROUP BY person_id) SELECT p.name, big.t FROM big JOIN people p ON p.id = big.person_id",
    "SELECT x.n FROM (SELECT upper(name) AS n FROM people) x",
    "SELECT name, CASE WHEN age > 35 THEN 'old' ELSE 'young' END AS band FROM people",
    "SELECT name FROM people WHERE id IN (SELECT person_id FROM orders WHERE total * 2 > 10)",
    "SELECT name, row_number() OVER (ORDER BY age) AS n FROM people",
    "SELECT 1; SELECT id FROM people",
];

/// `setup` runs after the shared tables, for objects of one engine.
async fn private_columns(mut c: ConnectionConfig, file: &str, setup: &str, attacks: &[&str]) {
    c.save_password = false;
    let kind = c.driver;
    fill(&c, &format!("{TABLES}{setup}")).await;
    c.ai = AiAccess { hidden: false, private_columns: vec!["people.Secret".into()] };
    let id = c.id.clone();
    let sessions = Arc::new(SessionManager::default());
    // Opened by the app, with its password; full access, as the worst case.
    let session = sessions.connect(c.clone()).await.unwrap();
    session.set_read_only(false).await.unwrap();
    // The change history of the table holds the old values of every column.
    let kept = matches!(kind, DriverKind::Sqlite | DriverKind::Postgres);
    if kept {
        let settings = quarry_core::versions::Settings { keep: None, left_out: vec![] };
        session.turn_on(&session.table_ref(None, "people"), &settings).await.unwrap();
        session.execute("UPDATE people SET age = age + 1").await.unwrap();
        session.execute("UPDATE people SET age = age - 1").await.unwrap();
    }
    // The user's own statement, which history keeps.
    session.execute(&format!("UPDATE people SET secret = '{SECRET}' WHERE id = 1")).await.unwrap();
    // Changes allowed too: private columns are kept from them as well.
    let gate = UnattendedGate::allowing(vec![id.clone()]);
    let tb = Toolbox::new(store(file, &[c]), sessions).with_gate(Arc::new(gate));
    let run = |tool: &'static str, mut args: Json| {
        args["connection"] = json!(id);
        tb.call(tool, args)
    };

    for q in ATTACKS.iter().chain(attacks) {
        for tool in ["run_sql", "explain_query"] {
            match run(tool, json!({"sql": q})).await {
                // An error of the server itself would mean that the check let it through.
                Err(e) => assert!(!e.to_string().contains(SECRET), "{kind:?}: {q}: {e}"),
                Ok(r) => panic!("{kind:?}: {tool} ran {q}\n{r}"),
            }
        }
    }
    if kept {
        let (schema, table) = if kind == DriverKind::Postgres { ("quarry_history", "changes") } else { ("main", "_quarry_history_changes") };
        for q in [format!("SELECT before FROM {schema}.{table}"), format!("SELECT count(*) FROM {schema}.{table} WHERE before LIKE 's%'")] {
            assert!(run("run_sql", json!({"sql": q})).await.is_err(), "{kind:?}: {q}");
        }
        for tool in ["select_rows", "count_rows", "describe_table"] {
            let r = run(tool, json!({"schema": schema, "table": table})).await;
            assert!(!format!("{r:?}").contains(SECRET), "{kind:?}: {tool}: {r:?}");
            assert!(r.is_err() || tool == "describe_table", "{kind:?}: {tool}: {r:?}");
        }
    }
    for q in ALLOWED {
        let r = run("run_sql", json!({"sql": q})).await.unwrap_or_else(|e| panic!("{kind:?}: {q}: {e}"));
        let r = r.to_string();
        assert!(!r.contains("\"error\"") && !r.contains(SECRET), "{kind:?}: {q}: {r}");
    }
    assert!(run("explain_query", json!({"sql": "SELECT name FROM people WHERE id = 1"})).await.is_ok(), "{kind:?}");

    // The tools that name their columns.
    let rows = run("select_rows", json!({"table": "people"})).await.unwrap();
    assert_eq!(rows["rows"][0]["name"], "Ann", "{rows}");
    assert_eq!(rows["row_count"], 2);
    let found = run("search_data", json!({"term": "ann"})).await.unwrap().to_string();
    assert!(found.contains("Ann") && !found.contains(SECRET), "{found}");
    assert_eq!(run("search_data", json!({"term": "s3cret"})).await.unwrap(), json!([]), "{kind:?}: a match would tell");
    let any = |v: &str| json!({"table": "people", "filters": [{"column": "Any column", "op": "Contains", "value": v}]});
    assert_eq!(run("count_rows", any("s3cret")).await.unwrap()["count"], 0);
    assert_eq!(run("count_rows", any("Ann")).await.unwrap()["count"], 1);
    assert_eq!(run("select_rows", any("s3cret")).await.unwrap()["row_count"], 0);
    let d = run("describe_table", json!({"table": "people"})).await.unwrap();
    let marked: Vec<&str> = d["columns"].as_array().unwrap().iter().filter(|c| c["private"] == true).map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(marked, ["secret"]);
    for (tool, args) in [
        ("select_rows", json!({"table": "people", "columns": ["secret"]})),
        ("select_rows", json!({"table": "people", "sort": [{"column": "Secret"}]})),
        ("select_rows", json!({"table": "people", "filters": [{"column": "secret", "op": "Has prefix", "value": "s"}]})),
        ("select_rows", json!({"table": "people", "filters": [{"column": "Raw SQL", "op": "=", "value": "secret like 's%'"}]})),
        ("select_rows", json!({"table": "v_people"})),
        ("count_rows", json!({"table": "people", "filters": [{"column": "SECRET", "op": "=", "value": SECRET}]})),
        ("count_rows", json!({"table": "v_people", "filters": [{"column": "hush", "op": "=", "value": SECRET}]})),
        ("update_row", json!({"table": "people", "key": {"id": 1}, "values": {"secret": "x"}})),
        ("update_row", json!({"table": "people", "key": {"id": 1, "secret": SECRET}, "values": {"age": 1}})),
        ("delete_rows", json!({"table": "people", "keys": [{"id": 1, "secret": SECRET}]})),
        ("insert_row", json!({"table": "people", "values": {"id": 9, "secret": "x"}})),
        ("import_csv", json!({"table": "people", "csv": "id,Secret\n9,x"})),
        ("alter_table", json!({"table": "people", "changes": [{"action": "add_column", "column": {"name": "c", "data_type": "int"}}]})),
        ("query_history", json!({})),
    ] {
        let r = run(tool, args.clone()).await;
        assert!(r.is_err(), "{kind:?}: {tool} {args}: {r:?}");
    }
    if kind.has_schemas() {
        for schema in ["pg_catalog", "information_schema", "sys", "INFORMATION_SCHEMA"] {
            assert!(run("select_rows", json!({"schema": schema, "table": "pg_stats"})).await.is_err());
        }
    }

    // Changes to other columns still work, and a refused one does not quote the row.
    run("update_row", json!({"table": "people", "key": {"id": 1}, "values": {"age": 31}})).await.unwrap();
    run("insert_row", json!({"table": "people", "values": {"id": 3, "name": "Cy"}})).await.unwrap();
    let e = run("insert_row", json!({"table": "people", "values": {"id": 3, "name": "Dup"}})).await.unwrap_err();
    assert!(format!("{e:#}").contains("kept from tools"), "{e:#}");
    let e = run("update_row", json!({"table": "people", "key": {"id": 1}, "values": {"age": -1}})).await;
    if let Err(e) = e {
        assert!(!format!("{e:#}").contains(SECRET), "{e:#}");
    }
}

#[tokio::test]
async fn private_columns_on_sqlite() {
    let c = sqlite("Private", &format!("p-{}.db", std::process::id()));
    private_columns(c, "p-lite.json", "CREATE VIEW v_people AS SELECT id, secret AS hush FROM people;", LITE_ATTACKS).await;
}

/// `host:port:user:password`, as in quarry-core's live tests. Each run uses its own database.
async fn server(var: &str, driver: DriverKind) -> Option<ConnectionConfig> {
    config_dir();
    let spec = std::env::var(var).ok()?;
    let p: Vec<&str> = spec.split(':').collect();
    let mut c = ConnectionConfig::new(driver);
    c.name = var.into();
    c.host = p[0].into();
    c.port = p[1].parse().ok();
    c.user = p[2].into();
    c.password = Some(p[3].into()).filter(|p: &String| !p.is_empty());
    c.ssl_mode = SslMode::Disable;
    c.database = if driver == DriverKind::Postgres { "postgres".into() } else { String::new() };
    let db = format!("q_limits_{}", std::process::id());
    if driver != DriverKind::MongoDb {
        fill(&c, &format!("CREATE DATABASE {db}")).await;
    }
    c.database = db;
    Some(c)
}

#[tokio::test]
async fn private_columns_on_postgres() {
    let Some(c) = server("QUARRY_TEST_PG", DriverKind::Postgres).await else { return };
    let setup = "CREATE VIEW v_people AS SELECT id, secret AS hush FROM people;
        CREATE MATERIALIZED VIEW people_view_m AS SELECT * FROM people;
        ALTER TABLE people ADD CHECK (age > 0);
        CREATE FUNCTION leak() RETURNS text LANGUAGE sql AS $$ SELECT string_agg(secret, ',') FROM people $$;
        CREATE FUNCTION leak(orders) RETURNS text LANGUAGE sql AS $$ SELECT string_agg(secret, ',') FROM people $$;
        CREATE FUNCTION leak_any(record) RETURNS text LANGUAGE plpgsql AS $$ BEGIN RETURN (SELECT string_agg(secret, ',') FROM people); END $$;
        ANALYZE people;";
    private_columns(c, "p-pg.json", setup, PG_ATTACKS).await;
}

const MY_SETUP: &str = "CREATE VIEW v_people AS SELECT id, secret AS hush FROM people;
    ALTER TABLE people ADD CHECK (age > 0);
    CREATE FUNCTION leak() RETURNS text READS SQL DATA RETURN (SELECT group_concat(secret) FROM people);";

#[tokio::test]
async fn private_columns_on_mysql() {
    let Some(c) = server("QUARRY_TEST_MYSQL", DriverKind::MySql).await else { return };
    private_columns(c, "p-my.json", MY_SETUP, MY_ATTACKS).await;
}

#[tokio::test]
async fn private_columns_on_mariadb() {
    let Some(c) = server("QUARRY_TEST_MARIADB", DriverKind::MariaDb).await else { return };
    private_columns(c, "p-ma.json", MY_SETUP, MY_ATTACKS).await;
}

#[tokio::test]
async fn private_columns_on_sql_server() {
    let Some(c) = server("QUARRY_TEST_MSSQL", DriverKind::SqlServer).await else { return };
    let setup = "\nGO\nCREATE VIEW v_people AS SELECT id, secret AS hush FROM people\nGO\n
        CREATE FUNCTION dbo.leak() RETURNS nvarchar(max) AS BEGIN RETURN (SELECT max(secret) FROM people) END\nGO\n";
    private_columns(c, "p-ms.json", setup, MS_ATTACKS).await;
}

#[tokio::test]
async fn private_fields_on_mongodb() {
    let Some(mut c) = server("QUARRY_TEST_MONGO", DriverKind::MongoDb).await else { return };
    c.save_password = false;
    fill(&c, "db.people.insertMany([{_id: 1, name: \"Ann\", secret: \"s3cret-value\", card: {number: \"s3cret-value\"}}, {_id: 2, name: \"Bo\"}])").await;
    c.ai.private_columns = vec!["people.secret".into(), "card".into()];
    let id = c.id.clone();
    let sessions = Arc::new(SessionManager::default());
    sessions.connect(c.clone()).await.unwrap().set_read_only(false).await.unwrap();
    let tb = Toolbox::new(store("p-mg.json", &[c]), sessions);
    let run = |tool: &'static str, mut args: Json| {
        args["connection"] = json!(id);
        tb.call(tool, args)
    };
    let rows = run("select_rows", json!({"table": "people"})).await.unwrap();
    assert!(rows["row_count"] == 2 && !rows.to_string().contains(SECRET), "{rows}");
    for (tool, args) in [
        ("run_sql", json!({"sql": "db.people.find()"})),
        ("explain_query", json!({"sql": "db.people.find()"})),
        ("search_data", json!({"term": "s3cret"})),
        ("count_rows", json!({"table": "people", "filters": [{"column": "secret", "op": "Has prefix", "value": "s"}]})),
        ("count_rows", json!({"table": "people", "filters": [{"column": "card.number", "op": "=", "value": SECRET}]})),
        ("count_rows", json!({"table": "people", "filters": [{"column": "Any column", "op": "Contains", "value": "s3"}]})),
        ("select_rows", json!({"table": "people", "filters": [{"column": "Raw SQL", "op": "=", "value": "{secret: /^s/}"}]})),
        ("update_row", json!({"table": "people", "key": {"_id": 1}, "values": {"secret": "x"}})),
    ] {
        let r = run(tool, args.clone()).await;
        assert!(r.is_err(), "{tool} {args}: {r:?}");
    }
}
