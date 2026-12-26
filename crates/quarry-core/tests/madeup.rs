//! Made-up rows, on every engine there is.

mod common;

use common::{drop_db, fresh, run};
use quarry_core::DriverKind;

async fn on(kind: DriverKind) {
    let Some(s) = fresh(kind, "madeup").await else { return eprintln!("skipped: {kind:?}") };
    let (id, long, at, flag) = match kind {
        DriverKind::Postgres => ("serial PRIMARY KEY", "text", "timestamptz", "boolean"),
        DriverKind::SqlServer => ("int IDENTITY PRIMARY KEY", "nvarchar(max)", "datetime2", "bit"),
        DriverKind::Sqlite => ("integer PRIMARY KEY", "text", "text", "boolean"),
        _ => ("int AUTO_INCREMENT PRIMARY KEY", "longtext", "datetime", "boolean"),
    };
    run(
        &s,
        &format!(
            "CREATE TABLE people (id {id}, full_name varchar(60) NOT NULL, email varchar(60) NOT NULL UNIQUE, city varchar(30), code int NOT NULL UNIQUE, born date, vip {flag} NOT NULL);
             CREATE TABLE sales (id {id}, person_id int NOT NULL REFERENCES people(id), status varchar(10) NOT NULL CHECK (status IN ('new', 'paid')), amount decimal(8,2) NOT NULL CHECK (amount > 0),
               rating smallint NOT NULL CHECK (rating BETWEEN 1 AND 5), note {long}, created_at {at} NOT NULL, updated_at {at} NOT NULL, FOREIGN KEY (person_id) REFERENCES people(id));
             CREATE TABLE tags (person_id int NOT NULL, tag int NOT NULL, PRIMARY KEY (person_id, tag), FOREIGN KEY (person_id) REFERENCES people(id), CHECK (tag >= 1 AND tag <= 3));"
        ),
    )
    .await;
    let label = kind.label();
    let t = |n: &str| s.table_ref(None, n);
    let e = s.filler(&t("sales")).await.err().unwrap().to_string();
    assert!(e.contains("Fill people first"), "{label}: {e}");
    let mut f = s.filler(&t("people")).await.unwrap();
    assert!(f.columns[0].is_left_out() && f.sample().len() == 7, "{label}");
    assert_eq!(s.fill(&mut f, 1200).await.unwrap(), 1200, "{label}");
    // Goes on where the last rows end.
    let mut again = s.filler(&t("people")).await.unwrap();
    assert!(again.columns[4].about.contains("1201"), "{label}: {}", again.columns[4].about);
    s.fill(&mut again, 5).await.unwrap();
    let mut f = s.filler(&t("sales")).await.unwrap();
    s.fill(&mut f, 500).await.unwrap();
    let one = async |sql: &str| s.execute(sql).await.unwrap().rows[0][0].display();
    assert_eq!(one("SELECT COUNT(DISTINCT email) FROM people WHERE email LIKE '%@example.com'").await, "1205", "{label}");
    assert_eq!(one("SELECT COUNT(*) FROM sales WHERE updated_at > created_at").await, "500", "{label}");
    assert_eq!(one("SELECT COUNT(DISTINCT status) FROM sales").await, "2", "{label}");
    // Three tags each at the most.
    run(&s, "DELETE FROM sales; DELETE FROM people WHERE code > 4;").await;
    let e = s.fill(&mut s.filler(&t("tags")).await.unwrap(), 13).await.unwrap_err().to_string();
    assert!(e.contains("only 12 more rows fit"), "{label}: {e}");
    assert_eq!(s.fill(&mut s.filler(&t("tags")).await.unwrap(), 12).await.unwrap(), 12, "{label}");
    drop_db(kind, s).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn fills_tables() {
    on(DriverKind::Sqlite).await;
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        on(kind).await;
    }
}
