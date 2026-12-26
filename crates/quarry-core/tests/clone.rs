//! Cloned tables, on every engine.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::{DriverKind, clone};

#[tokio::test]
async fn a_clone_is_the_same_and_stands_alone() {
    for kind in [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "clone").await else { continue };
        let (id, extra) = match kind {
            DriverKind::Postgres => ("serial", ", twice int GENERATED ALWAYS AS (n * 2) STORED, tag int GENERATED ALWAYS AS IDENTITY"),
            DriverKind::MySql | DriverKind::MariaDb => ("int NOT NULL AUTO_INCREMENT", ", twice int GENERATED ALWAYS AS (n * 2) STORED"),
            DriverKind::SqlServer => ("int IDENTITY(1,1) NOT NULL", ", twice AS (n * 2) PERSISTED"),
            _ => ("integer", ", twice int GENERATED ALWAYS AS (n * 2) STORED"),
        };
        run(&s, "CREATE TABLE people (id int not null primary key)").await;
        run(&s, "INSERT INTO people VALUES (7)").await;
        run(
            &s,
            &format!("CREATE TABLE jobs (id {id}, up int, person int, n int DEFAULT 5, name varchar(20) NOT NULL{extra}, PRIMARY KEY (id), FOREIGN KEY (up) REFERENCES jobs (id), FOREIGN KEY (person) REFERENCES people (id))"),
        )
        .await;
        run(&s, "CREATE UNIQUE INDEX jobs_name ON jobs (name)").await;
        run(&s, "INSERT INTO jobs (up, person, n, name) VALUES (NULL, 7, 1, 'a')").await;
        run(&s, "INSERT INTO jobs (up, person, n, name) VALUES (1, 7, 2, 'b')").await;
        if kind.is_mysql() {
            run(&s, "SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_AUTO_VALUE_ON_ZERO'); INSERT INTO jobs (id, name) VALUES (0, 'zero'); SET SESSION sql_mode = DEFAULT").await;
        }
        let table = s.table_ref(None, "jobs");
        let rows = async |t: &str| s.execute(&format!("SELECT * FROM {t} ORDER BY id")).await.unwrap().rows;

        let plan = clone::plan(&s, &table, "Jobs 2", true).await.unwrap();
        clone::run(&s, &plan).await.unwrap_or_else(|e| panic!("{kind:?}: {e:#}\n{}", plan.sql()));
        let new = s.dialect().quote_ident("Jobs 2");
        assert_eq!(rows(&new).await, rows("jobs").await, "{kind:?}");
        let (a, b) = (s.structure(&table).await.unwrap(), s.structure(&plan.table).await.unwrap());
        let shape = |t: &quarry_core::TableStructure| t.columns.iter().map(|c| (c.name.clone(), c.data_type.clone(), c.nullable, c.is_generated(), c.primary_key)).collect::<Vec<_>>();
        assert_eq!(shape(&a), shape(&b), "{kind:?}");
        let unique = |t: &quarry_core::TableStructure| t.indexes.iter().filter(|i| i.unique && i.columns == ["name"]).count();
        assert_eq!((unique(&a), unique(&b)), (1, 1), "{kind:?}: {}", plan.sql());
        let mut to: Vec<&str> = b.foreign_keys.iter().map(|f| f.ref_table.as_str()).collect();
        to.sort();
        assert_eq!(to, ["Jobs 2", "people"], "{kind:?}: a link to itself follows");

        // Its numbers go on by themselves, and the first table does not notice.
        run(&s, &format!("INSERT INTO {new} (up, name) VALUES (2, 'c')")).await;
        run(&s, "INSERT INTO jobs (up, name) VALUES (2, 'c')").await;
        let top = async |t: &str| s.execute(&format!("SELECT MAX(id) FROM {t}")).await.unwrap().rows[0][0].display();
        assert_eq!((top(&new).await, top("jobs").await), ("3".into(), "3".into()), "{kind:?}");
        run(&s, &format!("DROP TABLE {new}")).await;
        run(&s, "INSERT INTO jobs (up, name) VALUES (2, 'd')").await;

        // Without rows; and a name that is taken.
        let empty = clone::plan(&s, &table, "bare", false).await.unwrap();
        clone::run(&s, &empty).await.unwrap();
        assert!(rows("bare").await.is_empty());
        assert!(clone::plan(&s, &table, "People", true).await.is_err() && clone::plan(&s, &table, " ", true).await.is_err());

        // When it fails half way, nothing stays.
        let mut bad = clone::plan(&s, &table, "half", true).await.unwrap();
        bad.statements.push("INSERT INTO half (nope) VALUES (1)".into());
        assert!(clone::run(&s, &bad).await.is_err());
        assert!(!s.list_items(None).await.unwrap().iter().any(|i| i.name() == "half"), "{kind:?}");
        drop_db(kind, s).await;
    }
}
