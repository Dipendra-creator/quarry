//! What a cell can be set to, read from the database.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::{DriverKind, Value};

const ALL: [DriverKind; 5] = [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer];

#[tokio::test]
async fn lists_of_values() {
    for kind in ALL {
        let Some(s) = fresh(kind, "ch").await else { continue };
        let mood = match kind {
            DriverKind::Postgres => {
                run(&s, "CREATE TYPE mood AS ENUM ('sad', 'it''s ok', 'happy')").await;
                "mood"
            }
            DriverKind::MySql | DriverKind::MariaDb => "enum('sad','it''s ok','happy')",
            _ => "varchar(20)",
        };
        let bool_type = match kind {
            DriverKind::SqlServer => "bit",
            _ => "boolean",
        };
        run(&s, "CREATE TABLE city (id int not null primary key, code varchar(5), name varchar(20))").await;
        run(&s, "INSERT INTO city VALUES (1, 'PNQ', 'Pune'), (2, 'LIS', 'Lisbon')").await;
        run(&s, &format!("CREATE TABLE person (id int not null primary key, note varchar(20), mood {mood}, ok {bool_type} not null, city_id int, FOREIGN KEY (city_id) REFERENCES city(id))")).await;
        let t = s.structure(&s.table_ref(None, "person")).await.unwrap();
        let list = |c: &str| {
            let (s, t, c) = (s.clone(), t.clone(), c.to_string());
            async move { s.choices(&t, &c).await.unwrap().into_iter().map(|c| (c.value, c.about)).collect::<Vec<_>>() }
        };
        let one = |v: &str| (Value::from(v), String::new());
        assert_eq!(list("city_id").await, [(Value::Null, String::new()), (Value::Int(2), "Lisbon".into()), (Value::Int(1), "Pune".into())], "{kind:?}");
        assert_eq!(list("note").await, [], "{kind:?}");
        if mood != "varchar(20)" {
            assert_eq!(list("mood").await, [(Value::Null, String::new()), one("sad"), one("it's ok"), one("happy")], "{kind:?}");
            assert!(quarry_core::choices::may_have(kind, t.column("mood").unwrap()));
        }
        assert_eq!(list("ok").await.len(), 2, "{kind:?}: not null, so there is no NULL");
        assert!(!quarry_core::choices::may_have(kind, t.column("note").unwrap()), "{kind:?}");
        drop_db(kind, s).await;
    }
}
