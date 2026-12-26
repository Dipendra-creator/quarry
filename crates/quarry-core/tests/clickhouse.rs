//! ClickHouse, live: QUARRY_TEST_CLICKHOUSE=127.0.0.1:58123:default:password

use std::time::Duration;

use quarry_core::query::{ANY_COLUMN, Sort};
use quarry_core::{BrowseRequest, ConnectionConfig, DriverKind, Filter, FilterOp, ItemKind, Outcome, Session, TableRef, Value};

fn config() -> Option<ConnectionConfig> {
    let spec = std::env::var("QUARRY_TEST_CLICKHOUSE").ok()?;
    let p: Vec<&str> = spec.split(':').collect();
    let mut c = ConnectionConfig::new(DriverKind::ClickHouse);
    (c.host, c.port, c.user, c.password) = (p[0].into(), p[1].parse().ok(), p[2].into(), Some(p[3].into()));
    unsafe { std::env::set_var("QUARRY_CONFIG_DIR", std::env::temp_dir().join("quarry-clickhouse")) };
    Some(c)
}

async fn run(s: &Session, sql: &str) {
    for o in s.run_script(sql, None).await {
        if let Outcome::Error(e) = o.outcome {
            panic!("{}: {e}", o.statement);
        }
    }
}

#[tokio::test]
async fn clickhouse() {
    let Some(mut c) = config() else { return };
    let s = Session::connect(c.clone()).await.unwrap();
    assert!(s.server_version.contains('.') && s.database() == "default");
    assert!(s.execute("CREATE DATABASE nope").await.is_err(), "opens read-only");
    s.set_read_only(false).await.unwrap();
    let db = format!("quarry_{}", std::process::id());
    run(&s, &format!("CREATE DATABASE {db}; USE {db}")).await;
    assert_eq!(s.execute("SELECT currentDatabase() AS d").await.unwrap().rows[0][0], Value::Text(db.clone()));
    run(
        &s,
        "CREATE TABLE hits (id UInt64, day Date, page LowCardinality(String) COMMENT 'which page', ms Nullable(Float64), tags Array(String), price Decimal(38, 10), INDEX by_ms ms TYPE minmax) ENGINE = MergeTree PARTITION BY toYYYYMM(day) ORDER BY (page, id);\n\
         INSERT INTO hits VALUES (18446744073709551615, '2026-01-02', 'it''s \\\\ home', NULL, ['a', 'b'], '1234567890123456789.0000000001'), (2, '2026-02-03', 'about; us', 1.5, [], 2);\n\
         CREATE VIEW pages AS SELECT page, count() AS n FROM hits GROUP BY page;\n\
         CREATE TABLE totals (page String, n UInt64) ENGINE = SummingMergeTree ORDER BY page;\n\
         CREATE MATERIALIZED VIEW adds TO totals AS SELECT page, count() AS n FROM hits GROUP BY page;",
    )
    .await;
    let wrote = s.execute("INSERT INTO hits SELECT number, '2026-03-01', concat('p', toString(number % 50)), number / 10, [], 0 FROM numbers(1000)").await.unwrap();
    assert!(wrote.rows_affected.is_some_and(|n| n >= 1000), "{wrote:?}");

    let items = s.list_items(None).await.unwrap();
    let kind = |n: &str| items.iter().find(|i| i.name() == n).map(|i| i.kind);
    assert_eq!([kind("hits"), kind("pages"), kind("adds"), kind("totals")], [Some(ItemKind::Table), Some(ItemKind::View), Some(ItemKind::MaterializedView), Some(ItemKind::Table)]);
    assert!(!s.can_edit(ItemKind::Table));
    let hits = TableRef::new(None, "hits");
    let t = s.structure(&hits).await.unwrap();
    assert_eq!((t.columns.len(), t.columns[2].comment.as_deref(), t.columns[3].nullable, t.primary_key().len()), (6, Some("which page"), true, 0));
    assert_eq!(t.indexes.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["ORDER BY", "PRIMARY KEY", "by_ms"]);
    let ddl = s.ddl(items.iter().find(|i| i.name() == "hits").unwrap()).await.unwrap();
    assert!(ddl.starts_with("CREATE TABLE") && ddl.contains("\n") && ddl.contains("PARTITION BY"), "{ddl}");

    // Values keep every digit.
    let r = s.execute("SELECT * FROM hits WHERE id IN (18446744073709551615, 2) ORDER BY day LIMIT 2").await.unwrap();
    assert_eq!(r.rows[0], [Value::Text("18446744073709551615".into()), Value::Text("2026-01-02".into()), Value::Text("it's \\ home".into()), Value::Null, Value::Text("[\"a\",\"b\"]".into()), Value::Text("1234567890123456789.0000000001".into())]);
    assert_eq!(r.columns[0].type_name, "UInt64");

    // Browsing: filters of every kind, sorting, paging, counting.
    let filter = |column: &str, op, value: &str| Filter { column: column.into(), op, value: value.into(), enabled: true };
    let req = |filters: Vec<Filter>| BrowseRequest { table: hits.clone(), filters, sort: vec![Sort { column: "id".into(), descending: false }], limit: 10, offset: 0, columns: vec![] };
    for (f, n) in [
        (filter("page", FilterOp::Eq, "it's \\ home"), 1),
        (filter("page", FilterOp::ContainsCi, "HOME"), 1),
        (filter("ms", FilterOp::IsNull, ""), 1),
        (filter("id", FilterOp::Eq, "2"), 2),
        (filter(ANY_COLUMN, FilterOp::ContainsCi, "about; US"), 1),
    ] {
        assert_eq!(s.count(&hits, std::slice::from_ref(&f)).await.unwrap(), n, "{f:?}");
        assert_eq!(s.browse(&req(vec![f.clone()])).await.unwrap().rows.len() as u64, n, "{f:?}");
    }
    assert_eq!(s.browse(&BrowseRequest { offset: 1000, ..req(vec![]) }).await.unwrap().rows.len(), 2);
    assert_eq!(s.search("about; us", None, 10, 5).await.unwrap().len(), 1);

    // A table out of a file, and more rows from another.
    let dir = std::env::temp_dir().join(format!("{db}.csv"));
    std::fs::write(&dir, "id,name,price,day,at,active,note\n1,Ana,10.50,2024-02-29,2024-02-29T10:30:00Z,true,\n2,\"O'Neil \\\\\",-3,2024-03-01,2024-03-01T00:00:00+05:30,false,x\n").unwrap();
    let sheet = quarry_core::newtable::read(&dir).unwrap().remove(0);
    std::fs::remove_file(&dir).unwrap();
    let made = TableRef::new(None, "made");
    let columns = quarry_core::newtable::columns_for(&sheet, DriverKind::ClickHouse);
    assert_eq!(s.create_table(&made, &columns, Some(&sheet)).await.unwrap(), 2);
    assert_eq!(s.import_csv(&made, "id,name,at,active\n3,Zoe,2024-05-01T00:00:00Z,true\n", ',', true).await.unwrap(), 1);
    let show = |r: Vec<Vec<Value>>| r.iter().map(|r| r.iter().map(Value::display).collect::<Vec<_>>().join("|")).collect::<Vec<_>>();
    assert_eq!(
        show(s.execute("SELECT * FROM made ORDER BY id").await.unwrap().rows),
        ["1|Ana|10.5|2024-02-29|2024-02-29 10:30:00.000000|true|NULL", "2|O'Neil \\\\|-3|2024-03-01|2024-02-29 18:30:00.000000|false|x", "3|Zoe|NULL|NULL|2024-05-01 00:00:00.000000|true|NULL"]
    );
    let st = s.structure(&made).await.unwrap();
    assert_eq!(st.columns.iter().map(|c| c.data_type.as_str()).collect::<Vec<_>>(), ["Int32", "Nullable(String)", "Nullable(Decimal(12, 2))", "Nullable(Date32)", "Nullable(DateTime64(6, 'UTC'))", "Nullable(Bool)", "Nullable(String)"]);
    let mut strict = columns.clone();
    strict[6].nullable = false;
    let e = s.create_table(&TableRef::new(None, "strict"), &strict, Some(&sheet)).await.unwrap_err().to_string();
    assert_eq!(e, "row 1 has no value for note, which has to have one");

    let p = s.plan("SELECT page, count() FROM hits WHERE page = 'p7' GROUP BY page", false).await.unwrap();
    assert!(p.list().iter().any(|(_, s)| s.name.starts_with("ReadFrom") && s.facts.iter().any(|(k, v)| k == "PrimaryKey" && v.contains("granules"))), "{}", p.text());
    assert!(s.plan("SELECT 1", true).await.is_err());
    // A FORMAT of one's own, settings that last, errors that read well.
    assert_eq!(s.execute("SELECT 1 AS a FORMAT CSV").await.unwrap().rows[0][0], Value::Text("1\n".into()));
    run(&s, "SET max_threads = 3; CREATE TEMPORARY TABLE mine (a Int8); INSERT INTO mine VALUES (4)").await;
    assert_eq!(s.execute("SELECT a, getSetting('max_threads') FROM mine").await.unwrap().rows[0], [Value::Int(4), Value::Int(3)]);
    let e = s.execute("SELECT nothing FROM hits").await.unwrap_err().to_string();
    assert!(e.contains("nothing") && !e.contains("official build"), "{e}");

    // A long query stops.
    let long = {
        let s = s.clone();
        tokio::spawn(async move { s.execute("SELECT count() FROM numbers(1000000000000) WHERE NOT ignore(sipHash64(number))").await })
    };
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(s.processes().await.unwrap().rows.iter().any(|r| r.last().is_some_and(|q| q.as_edit_text().unwrap_or_default().contains("sipHash64"))));
    s.stop().await.unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(20), long).await.expect("it stopped").unwrap();
    assert!(stopped.is_err());
    assert_eq!(s.execute("SELECT 1 AS a").await.unwrap().rows.len(), 1);

    // A read that nobody waits for any more ends by itself.
    s.set_read_only(true).await.unwrap();
    let left = tokio::time::timeout(Duration::from_millis(800), s.execute("SELECT count() AS nobody_waits FROM numbers(1000000000000) WHERE NOT ignore(sipHash64(number))")).await;
    assert!(left.is_err());
    let mut running = true;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        running = s.processes().await.unwrap().rows.iter().any(|r| r.last().is_some_and(|q| q.as_edit_text().unwrap_or_default().contains("AS nobody_waits")));
        if !running {
            break;
        }
    }
    assert!(!running, "it goes on without us");

    // Read-only holds on the server too, and a user who may not change settings gets in.
    s.set_read_only(true).await.unwrap();
    assert!(s.execute("INSERT INTO hits (id) VALUES (1)").await.is_err());
    s.set_read_only(false).await.unwrap();
    run(&s, &format!("CREATE USER looker_{db} IDENTIFIED BY 'look' SETTINGS readonly = 1; GRANT SELECT ON {db}.* TO looker_{db}")).await;
    (c.user, c.password, c.database) = (format!("looker_{db}"), Some("look".into()), db.clone());
    let looker = Session::connect(c.clone()).await.unwrap();
    assert_eq!(looker.execute("SELECT count() AS n FROM hits").await.unwrap().rows[0][0], Value::Int(1002));
    c.password = Some("wrong".into());
    let e = format!("{:#}", Session::connect(c).await.err().unwrap());
    assert!(e.contains("Authentication failed"), "{e}");
    run(&s, &format!("DROP USER looker_{db}; DROP DATABASE {db}")).await;
}
