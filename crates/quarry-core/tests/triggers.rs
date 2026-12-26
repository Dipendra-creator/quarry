//! Triggers are listed and dropped, and tables renamed, on every engine.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::DriverKind;

const ALL: [DriverKind; 5] = [DriverKind::Sqlite, DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer];

#[tokio::test]
async fn triggers_and_new_names() {
    for kind in ALL {
        let Some(s) = fresh(kind, "tr").await else { continue };
        run(&s, "CREATE TABLE t (id int not null primary key, n int)").await;
        run(&s, "CREATE TABLE log (n int)").await;
        assert!(s.triggers(None).await.unwrap().is_empty(), "{kind:?}");
        match kind {
            DriverKind::Postgres => {
                run(&s, "CREATE FUNCTION note() RETURNS trigger AS $$ BEGIN INSERT INTO log VALUES (NEW.n); RETURN NEW; END $$ LANGUAGE plpgsql").await;
                run(&s, "CREATE TRIGGER keep AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION note()").await;
            }
            DriverKind::Sqlite => run(&s, "CREATE TRIGGER keep AFTER INSERT ON t BEGIN INSERT INTO log VALUES (NEW.n); END").await,
            DriverKind::SqlServer => run(&s, "CREATE TRIGGER keep ON t AFTER INSERT AS INSERT INTO log SELECT n FROM inserted").await,
            _ => run(&s, "CREATE TRIGGER keep AFTER INSERT ON t FOR EACH ROW INSERT INTO log VALUES (NEW.n)").await,
        }
        let list = s.triggers(None).await.unwrap();
        let [t] = &list[..] else { panic!("{kind:?}: {list:?}") };
        assert_eq!((t.name.as_str(), t.table.name.as_str(), t.off), ("keep", "t", false), "{kind:?}");
        assert!(t.sql.contains("CREATE TRIGGER") && t.sql.to_lowercase().contains("insert into log"), "{kind:?}: {}", t.sql);

        // What it shows makes the same trigger again.
        run(&s, &s.drop_trigger_sql(t)).await;
        assert!(s.triggers(None).await.unwrap().is_empty(), "{kind:?}");
        let again = if kind == DriverKind::Postgres { t.sql.split_once(";\n").unwrap().0.to_string() } else { t.sql.clone() };
        run(&s, &again).await;
        run(&s, "INSERT INTO t VALUES (1, 7)").await;
        assert_eq!(s.execute("SELECT n FROM log").await.unwrap().rows.len(), 1, "{kind:?}");

        let items = s.list_items(None).await.unwrap();
        let item = items.iter().find(|i| i.name() == "t").unwrap();
        assert!(s.rename_sql(item, " ").is_err() && s.rename_sql(item, "t").is_err());
        run(&s, &s.rename_sql(item, "it's new").unwrap()).await;
        let names: Vec<String> = s.list_items(None).await.unwrap().iter().map(|i| i.name().to_string()).collect();
        assert!(names.contains(&"it's new".into()) && !names.contains(&"t".into()), "{kind:?}: {names:?}");
        assert_eq!(s.triggers(None).await.unwrap()[0].table.name, "it's new", "{kind:?}");
        drop_db(kind, s).await;
    }
}
