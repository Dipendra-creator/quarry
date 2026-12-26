//! Which tables point to which, on every engine there is.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::{DriverKind, Value};

async fn on(kind: DriverKind) {
    let Some(s) = fresh(kind, "links").await else { return eprintln!("skipped: {kind:?}") };
    run(
        &s,
        "CREATE TABLE shops (country varchar(2) NOT NULL, nr int NOT NULL, name varchar(20), PRIMARY KEY (country, nr));
         CREATE TABLE people (id int PRIMARY KEY, boss int, country varchar(2), nr int, FOREIGN KEY (boss) REFERENCES people (id), FOREIGN KEY (country, nr) REFERENCES shops (country, nr));
         INSERT INTO shops VALUES ('IN', 1, 'Pune'), ('IN', 2, 'Agra');
         INSERT INTO people VALUES (1, NULL, 'IN', 1);
         INSERT INTO people VALUES (2, 1, 'IN', 1);
         INSERT INTO people VALUES (3, 1, 'IN', 2);",
    )
    .await;
    let label = kind.label();
    let mut links: Vec<String> = s.links(None).await.unwrap().iter().map(|l| format!("{}({}) {}({})", l.table.name, l.columns.join(","), l.ref_table.name, l.ref_columns.join(","))).collect();
    links.sort();
    assert_eq!(links, ["people(boss) people(id)", "people(country,nr) shops(country,nr)"], "{label}");
    let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let shop = s.linked(&s.table_ref(None, "shops"), &names(&["country", "nr", "name"]), &["IN".into(), Value::Int(1), "Pune".into()]).await.unwrap();
    assert_eq!((shop.len(), s.count_some(&shop[0].link.table, &shop[0].filters).await.unwrap()), (1, 2), "{label}");
    let boss = s.linked(&s.table_ref(None, "people"), &names(&["id"]), &[Value::Int(1)]).await.unwrap();
    assert_eq!((boss.len(), s.count_some(&boss[0].link.table, &boss[0].filters).await.unwrap()), (1, 2), "{label}");
    drop_db(kind, s).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_links() {
    on(DriverKind::Sqlite).await;
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        on(kind).await;
    }
}
