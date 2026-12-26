//! The safe test copy: few rows, whole relations, nothing real in the masked
//! columns, and a source that is never written.

use std::sync::atomic::AtomicBool;

use quarry_core::testcopy::{self, Mask};
use quarry_core::{DriverKind, TableRef};

mod common;
use common::{drop_db, fresh, run};

async fn suite(from: DriverKind, to: DriverKind, tag: &str) {
    let Some(source) = fresh(from, &format!("{tag}a")).await else { return };
    let Some(target) = fresh(to, &format!("{tag}b")).await else { return };
    let label = format!("{} to {}", from.label(), to.label());
    let (int, text, long) = match from {
        DriverKind::SqlServer => ("int", "nvarchar(80)", "nvarchar(max)"),
        DriverKind::Sqlite => ("INTEGER", "TEXT", "TEXT"),
        _ => ("int", "varchar(80)", "text"),
    };
    run(&source, &format!(
        "CREATE TABLE countries (code char(2) PRIMARY KEY, name {text});
         CREATE TABLE customers (id {int} PRIMARY KEY, country char(2) REFERENCES countries(code), name {text}, email {text} NOT NULL UNIQUE, phone {text}, born date, about {long}, referred_by {int} REFERENCES customers(id));
         CREATE TABLE orders (id {int} PRIMARY KEY, customer_id {int} NOT NULL REFERENCES customers(id), contact {text} REFERENCES customers(email), total decimal(9,2));
         CREATE TABLE log (line {text});"
    ).replace("REFERENCES customers(email)", if from.is_mysql() || from == DriverKind::SqlServer { "" } else { "REFERENCES customers(email)" })).await;
    if from.is_mysql() {
        // MySQL ignores REFERENCES inside a column.
        run(&source, "ALTER TABLE customers ADD FOREIGN KEY (country) REFERENCES countries(code); ALTER TABLE customers ADD FOREIGN KEY (referred_by) REFERENCES customers(id);
             ALTER TABLE orders ADD FOREIGN KEY (customer_id) REFERENCES customers(id); ALTER TABLE orders ADD FOREIGN KEY (contact) REFERENCES customers(email)").await;
    } else if from == DriverKind::SqlServer {
        run(&source, "ALTER TABLE orders ADD FOREIGN KEY (contact) REFERENCES customers(email)").await;
    }
    run(&source, "INSERT INTO countries VALUES ('IN', 'India'), ('PT', 'Portugal'), ('XX', 'Nobody')").await;
    let customers: Vec<String> = (1..=300)
        .map(|i| format!("({i}, '{}', 'Real Person {i}', 'real{i}@secret.org', '+91 98{:08}', '1980-02-03', 'met real{i}@secret.org at the fair', {})", if i % 2 == 0 { "IN" } else { "PT" }, i, if i > 100 { (i - 100).to_string() } else { "NULL".into() }))
        .collect();
    run(&source, &format!("INSERT INTO customers VALUES {}", customers.join(","))).await;
    // Every order is by an old customer, whom the newest ten leave out.
    let orders: Vec<String> = (1..=500).map(|i| format!("({i}, {c}, 'real{c}@secret.org', {i}.50)", c = i % 7 + 1)).collect();
    run(&source, &format!("INSERT INTO orders VALUES {}", orders.join(","))).await;
    run(&source, "INSERT INTO log VALUES ('a'), ('b')").await;
    source.set_read_only(true).await.unwrap();
    let tables: Vec<TableRef> = ["orders", "log", "customers", "countries"].iter().map(|t| source.table_ref(None, t)).collect();

    let choices = testcopy::suggest(&source, &tables).await.unwrap();
    let mask = |t: &str, c: &str| choices.iter().find(|x| x.table.name == t && x.column == c).unwrap().clone();
    assert_eq!(mask("customers", "name").mask, Mask::FullName, "{label}");
    assert_eq!(mask("customers", "email").mask, Mask::Email);
    assert_eq!(mask("customers", "phone").mask, Mask::Phone);
    assert_eq!(mask("customers", "born").mask, Mask::BirthDate);
    assert_eq!(mask("orders", "contact").mask, Mask::Email, "{label}: it points to the email");
    assert_eq!(mask("countries", "name").mask, Mask::Keep);
    let about = mask("customers", "about");
    assert!(about.mask == Mask::Keep && about.look, "{label}: {about:?}");

    let report = testcopy::run(&source, &target, &choices, 10, None, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    assert!(report.tables.iter().all(|t| t.complete() && !t.warnings.iter().any(|w| w.contains("not made"))), "{label}: {:#?}", report.tables);
    assert!(report.masked.contains(&"customers.email: Fake email".to_string()) && report.look_at.contains(&"customers.about".to_string()));
    let count = |t: &str| {
        let r = target.table_ref(None, t);
        let target = &target;
        async move { target.count(&r, &[]).await.unwrap() }
    };
    assert_eq!((count("orders").await, count("log").await), (10, 2), "{label}");
    // The newest ten, those who referred them (two steps), and seven with orders.
    assert_eq!(count("customers").await, 10 + 20 + 7, "{label}");
    // Nothing real is left where a column was masked, and rows still match.
    let all = target.execute("SELECT name, email, phone FROM customers").await.unwrap();
    for v in all.rows.iter().flatten() {
        let v = v.display();
        assert!(!v.contains("Real") && !v.contains("secret.org") && !v.contains("+91"), "{label}: {v}");
    }
    let joined = target.execute("SELECT COUNT(*) FROM orders o JOIN customers c ON c.email = o.contact AND c.id = o.customer_id").await.unwrap();
    assert_eq!(joined.rows[0][0].display(), "10", "{label}");
    let lost = target.execute("SELECT COUNT(*) FROM customers c LEFT JOIN customers r ON r.id = c.referred_by WHERE c.referred_by IS NOT NULL AND r.id IS NULL").await.unwrap();
    assert_eq!(lost.rows[0][0].display(), "0", "{label}");

    // A second time the tables are there, so nothing happens.
    let again = testcopy::run(&source, &target, &choices, 10, None, &|_| {}, &AtomicBool::new(false)).await.unwrap();
    assert!(again.tables.iter().all(|t| t.skipped.is_some()));
    // Never into itself.
    assert!(testcopy::run(&source, &source, &choices, 10, None, &|_| {}, &AtomicBool::new(false)).await.is_err());
    assert_eq!(source.count(&source.table_ref(None, "customers"), &[]).await.unwrap(), 300);
    drop_db(from, source).await;
    drop_db(to, target).await;
}

#[tokio::test]
async fn sqlite_to_sqlite() {
    suite(DriverKind::Sqlite, DriverKind::Sqlite, "tc1").await;
}

#[tokio::test]
async fn postgres_to_sqlite() {
    suite(DriverKind::Postgres, DriverKind::Sqlite, "tc2").await;
}

#[tokio::test]
async fn mysql_to_mysql() {
    suite(DriverKind::MySql, DriverKind::MySql, "tc3").await;
}

#[tokio::test]
async fn sql_server_to_postgres() {
    suite(DriverKind::SqlServer, DriverKind::Postgres, "tc4").await;
}

#[tokio::test]
async fn mariadb_to_sql_server() {
    suite(DriverKind::MariaDb, DriverKind::SqlServer, "tc5").await;
}
