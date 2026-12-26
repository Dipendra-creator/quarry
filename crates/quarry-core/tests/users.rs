//! Users and what they may do, on real servers: each is tried by signing in.

mod common;

use common::{config, drop_db, fresh, run};
use quarry_core::users::{Access, without_secrets};
use quarry_core::{DriverKind, Session};

const PASSWORD: &str = "It's \\ a L0ng one";

#[tokio::test]
async fn users_and_rights() {
    for kind in [DriverKind::Postgres, DriverKind::MySql, DriverKind::MariaDb, DriverKind::SqlServer] {
        let Some(s) = fresh(kind, "us").await else { continue };
        run(&s, "CREATE TABLE a (id int PRIMARY KEY, name varchar(20)); INSERT INTO a VALUES (1, 'x'); CREATE TABLE b (id int PRIMARY KEY)").await;
        let me = format!("quarry_ana_{}", std::process::id());
        let find = async || s.users().await.unwrap().into_iter().find(|u| u.name == me);
        let sign_in = async |password: &str| {
            let mut c = config(kind).unwrap();
            (c.user, c.password, c.database) = (me.clone(), Some(password.into()), s.database());
            let s = Session::connect(c).await?;
            s.set_read_only(false).await?;
            anyhow::Ok(s)
        };
        let all = s.users().await.unwrap();
        assert!(all.iter().any(|u| u.admin && u.can_sign_in) || kind == DriverKind::SqlServer, "{kind:?} {all:?}");
        assert!(s.create_user_sql(&me, "", Access::Read, None).await.is_err());

        let sql = s.create_user_sql(&me, PASSWORD, Access::Read, None).await.unwrap();
        assert!(!without_secrets(&sql.join("\n")).contains("L0ng"), "{sql:?}");
        assert!(kind != DriverKind::Postgres || sql[0].contains("SCRAM-SHA-256$"), "{sql:?}");
        s.change_users("made a user", &sql).await.unwrap_or_else(|e| panic!("{kind:?} {e:#}"));
        let u = find().await.unwrap_or_else(|| panic!("{kind:?}: made"));
        assert!(!u.admin && u.can_sign_in, "{kind:?} {u:?}");
        // What each level lets them do: read, write, make tables.
        let tries = [
            "SELECT count(*) FROM a",
            "INSERT INTO a VALUES (2, 'y')",
            "CREATE TABLE theirs (id int)",
        ];
        for (access, works) in [(Access::Read, 1), (Access::Write, 2), (Access::Everything, 3), (Access::Read, 1), (Access::Nothing, 0)] {
            let u = find().await.unwrap();
            let sql = s.access_sql(&u, access, None).await.unwrap();
            s.change_users("changed", &sql).await.unwrap_or_else(|e| panic!("{kind:?} {access:?} {e:#}\n{sql:?}"));
            let u = find().await.unwrap();
            let r = s.rights(&u, None).await.unwrap();
            assert_eq!(r.access, Some(access), "{kind:?} {r:?}");
            assert!(access == Access::Nothing || !r.list.is_empty(), "{kind:?}");
            if let Ok(them) = sign_in(PASSWORD).await {
                for (i, t) in tries.iter().enumerate() {
                    let r = them.execute(t).await;
                    assert_eq!(r.is_ok(), i < works, "{kind:?} {access:?} {t}: {:?}", r.err());
                }
            } else {
                assert_eq!(access, Access::Nothing, "{kind:?} signs in");
            }
            run(&s, "DELETE FROM a WHERE id = 2").await;
            if works == 3 {
                // Deleting them would take their table along, or leave it without an owner.
                let e = s.drop_user_sql(&u).await;
                assert_eq!(e.is_err(), kind == DriverKind::Postgres, "{kind:?} {e:?}");
                run(&s, "DROP TABLE theirs").await;
            }
        }
        // Rights on one table only are none of the four.
        let who = match kind {
            DriverKind::Postgres => format!("\"{me}\""),
            DriverKind::SqlServer => format!("[{me}]"),
            _ => format!("'{me}'@'%'"),
        };
        run(&s, &format!("GRANT SELECT ON a TO {who}")).await;
        if kind == DriverKind::Postgres {
            run(&s, &format!("GRANT USAGE ON SCHEMA public TO {who}")).await;
        }
        let r = s.rights(&find().await.unwrap(), None).await.unwrap();
        assert!(r.access.is_none() && r.list.iter().any(|l| l.1.contains('a')), "{kind:?} {r:?}");

        let u = find().await.unwrap();
        s.change_users("password", &s.password_sql(&u, "An0ther one!").await.unwrap()).await.unwrap();
        assert!(sign_in(PASSWORD).await.is_err(), "{kind:?}: the old password is gone");
        sign_in("An0ther one!").await.unwrap_or_else(|e| panic!("{kind:?} {e:#}"));
        // A failure says what went wrong without the password.
        let again = s.create_user_sql(&me, PASSWORD, Access::Read, None).await.unwrap();
        let e = s.change_users("again", &again).await.unwrap_err().to_string();
        assert!(!e.contains("L0ng"), "{kind:?} {e}");

        s.change_users("gone", &s.drop_user_sql(&u).await.unwrap()).await.unwrap_or_else(|e| panic!("{kind:?} {e:#}"));
        assert!(find().await.is_none(), "{kind:?}: deleted");
        let own = config(kind).unwrap().user;
        if let Some(self_) = s.users().await.unwrap().into_iter().find(|u| u.name == own) {
            assert!(s.drop_user_sql(&self_).await.is_err(), "{kind:?}: not oneself");
        }
        drop_db(kind, s).await;
    }
}
