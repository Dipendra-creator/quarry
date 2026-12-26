//! The diagram finds every engine's links.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::{DriverKind, diagram};

#[tokio::test]
async fn links_on_every_engine() {
    for kind in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "diagram").await else { continue };
        run(&s, "CREATE TABLE people (id int not null primary key, boss int, FOREIGN KEY (boss) REFERENCES people (id))").await;
        run(&s, "CREATE TABLE orders (id int not null primary key, person_id int, FOREIGN KEY (person_id) REFERENCES people (id))").await;
        run(&s, "CREATE TABLE bills (order_id int not null primary key, FOREIGN KEY (order_id) REFERENCES orders (id))").await;
        run(&s, "CREATE VIEW v AS SELECT id FROM people").await;
        let d = diagram::load(&s, s.schema().as_deref()).await.unwrap();
        let names: Vec<&str> = d.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["bills", "orders", "people"], "{kind:?}");
        let mut links: Vec<_> = d.links.iter().map(|l| (names[l.from], names[l.to], l.many)).collect();
        links.sort();
        assert_eq!(links, [("bills", "orders", false), ("orders", "people", true), ("people", "people", true)], "{kind:?}");
        assert_eq!(d.outside, 0, "{kind:?}");
        drop_db(kind, s).await;
    }
}
