//! Who can sign in to a server, what they may do in one database, and the
//! statements that change it. PostgreSQL, MySQL, MariaDB and SQL Server.

use anyhow::{Context as _, Result, bail};

use crate::model::DriverKind;
use crate::session::Session;
use crate::sql::Dialect;
use crate::value::Value;

/// What a user can do with the tables of one database or schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Nothing,
    Read,
    Write,
    /// Tables can be made and changed too.
    Everything,
}

impl Access {
    pub const ALL: [Access; 4] = [Access::Nothing, Access::Read, Access::Write, Access::Everything];

    pub fn label(self) -> &'static str {
        match self {
            Access::Nothing => "Nothing",
            Access::Read => "Read",
            Access::Write => "Read and write",
            Access::Everything => "Everything",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub name: String,
    /// MySQL: where they may sign in from. Two hosts are two users.
    pub host: Option<String>,
    /// Holds the rights to everything on the server.
    pub admin: bool,
    /// `false` for groups, and for users who are locked out.
    pub can_sign_in: bool,
    /// Groups or roles they belong to.
    pub member_of: Vec<String>,
}

impl User {
    pub fn label(&self) -> String {
        match &self.host {
            Some(h) if h != "%" => format!("{}@{h}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// What a user may do here, summed up, and in full.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rights {
    /// `None`: something between the four.
    pub access: Option<Access>,
    /// Rights, and what they are on.
    pub list: Vec<(String, String)>,
}

fn text(v: &Value) -> String {
    v.as_edit_text().unwrap_or_default()
}

fn yes(v: &Value) -> bool {
    matches!(text(v).to_ascii_lowercase().as_str(), "t" | "true" | "1" | "y" | "yes")
}

/// Puts what has the same rights on one line.
fn gather(rows: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, Vec<String>)> = vec![];
    for (rights, on) in rows {
        match out.iter_mut().find(|o| o.0 == rights) {
            Some(o) => o.1.push(on),
            None => out.push((rights, vec![on])),
        }
    }
    out.into_iter()
        .map(|(rights, on)| {
            let more = on.len().saturating_sub(6);
            let shown = on.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
            (rights, if more > 0 { format!("{shown} and {more} more") } else { shown })
        })
        .collect()
}

/// One line of MySQL's SHOW GRANTS: the rights and what they are on.
fn grant_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("GRANT ")?;
    let (rights, rest) = rest.split_once(" ON ")?;
    // The name may hold " TO ", but not outside of its backticks.
    let mut quoted = false;
    let end = rest.char_indices().find(|(i, c)| {
        quoted ^= *c == '`';
        !quoted && rest[*i..].starts_with(" TO ")
    })?;
    Some((rights.to_string(), rest[..end.0].trim_start_matches("TABLE ").to_string()))
}

/// `shop\_1`, as MySQL wants a database in a GRANT, where _ and % match anything.
fn database_pattern(d: Dialect, database: &str) -> String {
    format!("{}.*", d.quote_ident(&database.replace('\\', "\\\\").replace('_', "\\_").replace('%', "\\%")))
}

fn mysql_access(rights: &str) -> Option<Access> {
    let has = |r: &str| rights.split(',').any(|x| x.trim() == r);
    if has("ALL PRIVILEGES") || ["SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP"].iter().all(|r| has(r)) {
        return Some(Access::Everything);
    }
    match (has("SELECT"), ["INSERT", "UPDATE", "DELETE"].iter().filter(|r| has(r)).count()) {
        (true, 3) => Some(Access::Write),
        (true, 0) => Some(Access::Read),
        (false, 0) => Some(Access::Nothing),
        _ => None,
    }
}

impl Session {
    pub fn has_users(&self) -> bool {
        matches!(self.kind(), DriverKind::Postgres | DriverKind::MySql | DriverKind::MariaDb | DriverKind::SqlServer)
    }

    async fn ask(&self, sql: &str) -> Result<Vec<Vec<Value>>> {
        Ok(self.driver().execute(sql).await?.rows)
    }

    /// `'ana'@'%'`, `"ana"`, `[ana]`.
    fn user_sql(&self, u: &User) -> String {
        let d = self.dialect();
        match &u.host {
            Some(h) => format!("{}@{}", d.string_literal(&u.name), d.string_literal(h)),
            None => d.quote_ident(&u.name),
        }
    }

    /// Everyone on the server; on SQL Server, everyone of this database and
    /// the logins that have no way into it.
    pub async fn users(&self) -> Result<Vec<User>> {
        let sql = match self.kind() {
            DriverKind::Postgres => {
                "SELECT r.rolname::text, NULL, r.rolsuper, r.rolcanlogin AND COALESCE(r.rolvaliduntil > now(), true), \
                 (SELECT string_agg(g.rolname, ',' ORDER BY g.rolname) FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid) \
                 FROM pg_roles r WHERE r.rolname !~ '^pg_' ORDER BY r.rolcanlogin DESC, r.rolname"
            }
            DriverKind::MySql => {
                "SELECT u.User, u.Host, u.Super_priv = 'Y' AND u.Grant_priv = 'Y', u.account_locked = 'N', \
                 (SELECT GROUP_CONCAT(e.FROM_USER ORDER BY e.FROM_USER) FROM mysql.role_edges e WHERE e.TO_USER = u.User AND e.TO_HOST = u.Host) \
                 FROM mysql.user u WHERE u.User NOT IN ('mysql.sys', 'mysql.session', 'mysql.infoschema') ORDER BY u.account_locked, u.User, u.Host"
            }
            DriverKind::MariaDb => {
                "SELECT u.User, u.Host, u.Super_priv = 'Y' AND u.Grant_priv = 'Y', u.is_role = 'N' AND COALESCE(JSON_VALUE(g.Priv, '$.account_locked'), '0') <> '1', \
                 (SELECT GROUP_CONCAT(m.Role ORDER BY m.Role) FROM mysql.roles_mapping m WHERE m.User = u.User AND m.Host = u.Host AND m.Admin_option = 'N') \
                 FROM mysql.user u LEFT JOIN mysql.global_priv g ON g.User = u.User AND g.Host = u.Host WHERE u.User <> 'mariadb.sys' ORDER BY u.is_role, u.User, u.Host"
            }
            DriverKind::SqlServer => {
                "SELECT p.name COLLATE DATABASE_DEFAULT, NULL, CASE WHEN IS_SRVROLEMEMBER('sysadmin', l.name) = 1 OR p.name = 'dbo' THEN 1 ELSE 0 END, \
                 CASE WHEN l.name IS NULL OR l.is_disabled = 1 THEN 0 ELSE 1 END, \
                 STUFF((SELECT ',' + r.name FROM sys.database_role_members m JOIN sys.database_principals r ON r.principal_id = m.role_principal_id WHERE m.member_principal_id = p.principal_id ORDER BY r.name FOR XML PATH('')), 1, 1, '') \
                 FROM sys.database_principals p LEFT JOIN sys.server_principals l ON l.sid = p.sid \
                 WHERE p.type IN ('S', 'U', 'G', 'E', 'X') AND p.name NOT IN ('guest', 'INFORMATION_SCHEMA', 'sys') AND p.name NOT LIKE '##%' \
                 UNION ALL \
                 SELECT l.name COLLATE DATABASE_DEFAULT, 'login', IS_SRVROLEMEMBER('sysadmin', l.name), CASE WHEN l.is_disabled = 1 THEN 0 ELSE 1 END, NULL FROM sys.server_principals l \
                 WHERE l.type IN ('S', 'U', 'G', 'E', 'X') AND l.name NOT LIKE '##%' AND l.name NOT LIKE 'NT %' AND l.sid NOT IN (SELECT sid FROM sys.database_principals WHERE sid IS NOT NULL) ORDER BY 1"
            }
            other => bail!("{} has no list of users that Quarry can show", other.label()),
        };
        let rows = self.ask(sql).await.context("The list of users could not be read. It takes an administrator's rights")?;
        let mysql = self.kind().is_mysql();
        let mut out: Vec<User> = rows
            .iter()
            .map(|r| User {
                name: text(&r[0]),
                // MariaDB's roles have no host; MySQL's have one.
                host: (mysql && !(text(&r[1]).is_empty() && !yes(&r[3]))).then(|| text(&r[1])),
                admin: yes(&r[2]),
                can_sign_in: yes(&r[3]),
                member_of: text(&r[4]).split(',').filter(|s| !s.is_empty()).map(str::to_string).collect(),
            })
            .collect();
        out.sort_by_key(|u| !u.can_sign_in);
        Ok(out)
    }

    /// What `u` may do with the tables here: of `schema` on PostgreSQL, of the
    /// database elsewhere.
    pub async fn rights(&self, u: &User, schema: Option<&str>) -> Result<Rights> {
        let d = self.dialect();
        let name = d.string_literal(&u.name);
        match self.kind() {
            DriverKind::Postgres => {
                let schema = d.string_literal(schema.unwrap_or("public"));
                // Counted with what comes from groups and from PUBLIC.
                let r = self
                    .ask(&format!(
                        "SELECT count(*), count(*) FILTER (WHERE has_table_privilege(r.oid, c.oid, 'SELECT')), \
                         count(*) FILTER (WHERE has_table_privilege(r.oid, c.oid, 'INSERT') AND has_table_privilege(r.oid, c.oid, 'UPDATE') AND has_table_privilege(r.oid, c.oid, 'DELETE')), \
                         count(*) FILTER (WHERE has_table_privilege(r.oid, c.oid, 'INSERT,UPDATE,DELETE')), \
                         has_schema_privilege(r.oid, n.oid, 'USAGE') AND has_database_privilege(r.oid, current_database(), 'CONNECT'), has_schema_privilege(r.oid, n.oid, 'CREATE'), r.rolsuper \
                         FROM pg_roles r CROSS JOIN pg_namespace n LEFT JOIN pg_class c ON c.relnamespace = n.oid AND c.relkind IN ('r', 'p') \
                         WHERE r.rolname = {name} AND n.nspname = {schema} GROUP BY r.oid, n.oid, r.rolsuper"
                    ))
                    .await?;
                let r = r.first().context("this user or schema is gone")?;
                let n = |i: usize| text(&r[i]).parse::<u64>().unwrap_or(0);
                let (all, reads, writes, some, enter, make) = (n(0), n(1), n(2), n(3), yes(&r[4]), yes(&r[5]));
                let access = match () {
                    _ if yes(&r[6]) => Some(Access::Everything),
                    _ if !enter => Some(Access::Nothing),
                    // PUBLIC may look into a schema and see nothing.
                    _ if all > 0 && reads == 0 && some == 0 && !make => Some(Access::Nothing),
                    _ if reads < all => None,
                    _ if all > 0 && writes == all && make => Some(Access::Everything),
                    _ if all > 0 && writes == all => Some(Access::Write),
                    _ if all > 0 && some == 0 && !make => Some(Access::Read),
                    _ => None,
                };
                let list = self
                    .ask(&format!(
                        "WITH acl AS ( \
                           SELECT 1 AS o, 'database ' || datname AS what, datacl AS a FROM pg_database WHERE datname = current_database() \
                           UNION ALL SELECT 2, 'schema ' || nspname, nspacl FROM pg_namespace WHERE nspname !~ '^pg_' \
                           UNION ALL SELECT 4, n.nspname || '.' || c.relname, c.relacl FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f') \
                           UNION ALL SELECT 3, 'new ' || CASE d.defaclobjtype WHEN 'r' THEN 'tables' WHEN 'S' THEN 'sequences' WHEN 'f' THEN 'functions' ELSE 'objects' END || ' of ' || pg_get_userbyid(d.defaclrole) || COALESCE(' in ' || n.nspname, ''), d.defaclacl FROM pg_default_acl d LEFT JOIN pg_namespace n ON n.oid = d.defaclnamespace) \
                         SELECT string_agg(x.privilege_type, ', ' ORDER BY x.privilege_type), acl.what FROM acl, aclexplode(acl.a) x JOIN pg_roles r ON r.oid = x.grantee WHERE r.rolname = {name} GROUP BY acl.o, acl.what ORDER BY acl.o, acl.what"
                    ))
                    .await?;
                let mut list: Vec<_> = list.iter().map(|r| (text(&r[0]), text(&r[1]))).collect();
                let owns = self
                    .ask(&format!("SELECT n.nspname || '.' || c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_roles r ON r.oid = c.relowner WHERE r.rolname = {name} AND c.relkind IN ('r', 'p', 'v', 'm') AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' ORDER BY 1"))
                    .await?;
                list.extend(owns.iter().map(|r| ("Owner".to_string(), text(&r[0]))));
                Ok(Rights { access, list: gather(list) })
            }
            DriverKind::MySql | DriverKind::MariaDb => {
                let lines = self.ask(&format!("SHOW GRANTS FOR {}", self.user_sql(u))).await?;
                let grants: Vec<_> = lines.iter().filter_map(|r| grant_line(&text(&r[0]))).collect();
                let database = self.database();
                let here = [database_pattern(d, &database), format!("{}.*", d.quote_ident(&database)), "*.*".to_string()];
                let of = |on: &str| grants.iter().filter(|g| g.1 == on).map(|g| g.0.as_str()).collect::<Vec<_>>().join(", ");
                let together = here.iter().map(|h| of(h)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                let on_tables = grants.iter().any(|g| g.1.starts_with(&format!("{}.", d.quote_ident(&database))) && !here.contains(&g.1));
                let access = mysql_access(&together).filter(|a| !on_tables || *a == Access::Everything);
                Ok(Rights { access, list: gather(grants.into_iter().filter(|g| g.0 != "USAGE").map(|(r, on)| (r, if on == "*.*" { "the whole server".into() } else { on.replace("\\_", "_").replace("\\%", "%") })).collect()) })
            }
            _ => {
                let rows = self
                    .ask(&format!(
                        "SELECT r.name COLLATE DATABASE_DEFAULT, 'role' COLLATE DATABASE_DEFAULT FROM sys.database_role_members m JOIN sys.database_principals r ON r.principal_id = m.role_principal_id WHERE m.member_principal_id = USER_ID({name}) \
                         UNION ALL SELECT (LOWER(p.state_desc) + ' ' + p.permission_name) COLLATE DATABASE_DEFAULT, (CASE p.class WHEN 0 THEN 'this database' WHEN 1 THEN OBJECT_SCHEMA_NAME(p.major_id) + '.' + OBJECT_NAME(p.major_id) WHEN 3 THEN 'schema ' + SCHEMA_NAME(p.major_id) ELSE p.class_desc END) COLLATE DATABASE_DEFAULT \
                         FROM sys.database_permissions p WHERE p.grantee_principal_id = USER_ID({name}) AND p.permission_name <> 'CONNECT'"
                    ))
                    .await?;
                let has = |role: &str| rows.iter().any(|r| text(&r[1]) == "role" && text(&r[0]) == role);
                let own = rows.iter().any(|r| text(&r[1]) != "role" && !text(&r[0]).eq_ignore_ascii_case("grant EXECUTE"));
                let access = match () {
                    _ if u.admin || has("db_owner") => Some(Access::Everything),
                    _ if own || rows.iter().any(|r| text(&r[1]) == "role" && !["db_datareader", "db_datawriter"].contains(&text(&r[0]).as_str())) => None,
                    _ if has("db_datareader") && has("db_datawriter") => Some(Access::Write),
                    _ if has("db_datareader") => Some(Access::Read),
                    _ if has("db_datawriter") => None,
                    _ => Some(Access::Nothing),
                };
                Ok(Rights { access, list: gather(rows.iter().map(|r| if text(&r[1]) == "role" { (format!("Member of {}", text(&r[0])), "this database".into()) } else { (text(&r[0]), text(&r[1])) }).collect()) })
            }
        }
    }

    /// The password as it goes into a statement: worked into a verifier first
    /// where PostgreSQL takes one, so that no log ever holds the password.
    async fn password_literal(&self, password: &str) -> Result<String> {
        if password.is_empty() {
            bail!("a user needs a password");
        }
        let d = self.dialect();
        if self.kind() == DriverKind::Postgres {
            let how = self.ask("SHOW password_encryption").await.ok().and_then(|r| Some(text(r.first()?.first()?)));
            if how.as_deref() == Some("scram-sha-256") {
                return Ok(d.string_literal(&postgres_protocol::password::scram_sha_256(password.as_bytes())));
            }
        }
        Ok(d.string_literal(password))
    }

    /// Statements that make a user who may do `access` here and nothing else.
    pub async fn create_user_sql(&self, name: &str, password: &str, access: Access, schema: Option<&str>) -> Result<Vec<String>> {
        let name = name.trim();
        if name.is_empty() {
            bail!("the user needs a name");
        }
        let secret = self.password_literal(password).await?;
        let mysql = self.kind().is_mysql();
        let u = User { name: name.into(), host: mysql.then(|| "%".into()), admin: false, can_sign_in: true, member_of: vec![] };
        let who = self.user_sql(&u);
        let mut out = match self.kind() {
            DriverKind::Postgres => vec![format!("CREATE ROLE {who} LOGIN PASSWORD {secret};")],
            DriverKind::MySql | DriverKind::MariaDb => vec![format!("CREATE USER {who} IDENTIFIED BY {secret};")],
            DriverKind::SqlServer => vec![format!("CREATE LOGIN {who} WITH PASSWORD = {secret};"), format!("CREATE USER {who} FOR LOGIN {who};")],
            other => bail!("{} has no users that Quarry can make", other.label()),
        };
        out.extend(self.grants(&u, access, schema));
        Ok(out)
    }

    fn grants(&self, u: &User, access: Access, schema: Option<&str>) -> Vec<String> {
        let d = self.dialect();
        let who = self.user_sql(u);
        if access == Access::Nothing {
            return vec![];
        }
        let write = matches!(access, Access::Write | Access::Everything);
        match self.kind() {
            DriverKind::Postgres => {
                let s = d.quote_ident(schema.unwrap_or("public"));
                let tables = match access {
                    Access::Read => "SELECT",
                    Access::Write => "SELECT, INSERT, UPDATE, DELETE",
                    _ => "ALL",
                };
                let mut out = vec![
                    format!("GRANT CONNECT ON DATABASE {} TO {who};", d.quote_ident(&self.database())),
                    format!("GRANT USAGE{} ON SCHEMA {s} TO {who};", if access == Access::Everything { ", CREATE" } else { "" }),
                    format!("GRANT {tables} ON ALL TABLES IN SCHEMA {s} TO {who};"),
                ];
                if write {
                    out.push(format!("GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {s} TO {who};"));
                }
                // Tables that this connection's user makes from now on.
                out.push(format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} GRANT {tables} ON TABLES TO {who};"));
                if write {
                    out.push(format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} GRANT USAGE, SELECT ON SEQUENCES TO {who};"));
                }
                out
            }
            DriverKind::SqlServer => {
                let join = |role: &str| format!("ALTER ROLE {role} ADD MEMBER {who};");
                match access {
                    Access::Read => vec![join("db_datareader")],
                    Access::Write => vec![join("db_datareader"), join("db_datawriter"), format!("GRANT EXECUTE TO {who};")],
                    _ => vec![join("db_owner")],
                }
            }
            _ => {
                let rights = match access {
                    Access::Read => "SELECT, SHOW VIEW",
                    Access::Write => "SELECT, INSERT, UPDATE, DELETE, EXECUTE, SHOW VIEW",
                    _ => "ALL PRIVILEGES",
                };
                vec![format!("GRANT {rights} ON {} TO {who};", database_pattern(d, &self.database()))]
            }
        }
    }

    /// Statements that change what `u` may do here to `access`.
    pub async fn access_sql(&self, u: &User, access: Access, schema: Option<&str>) -> Result<Vec<String>> {
        if u.admin {
            bail!("{} is an administrator of the server, so limits on one database would change nothing", u.label());
        }
        let d = self.dialect();
        let who = self.user_sql(u);
        let mut out = vec![];
        match self.kind() {
            DriverKind::Postgres => {
                let s = d.quote_ident(schema.unwrap_or("public"));
                out.extend([
                    format!("REVOKE ALL ON ALL TABLES IN SCHEMA {s} FROM {who};"),
                    format!("REVOKE ALL ON ALL SEQUENCES IN SCHEMA {s} FROM {who};"),
                    format!("REVOKE ALL ON SCHEMA {s} FROM {who};"),
                    format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} REVOKE ALL ON TABLES FROM {who};"),
                    format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} REVOKE ALL ON SEQUENCES FROM {who};"),
                ]);
            }
            DriverKind::MySql | DriverKind::MariaDb => {
                // Taking away what was never given is an error there.
                let lines = self.ask(&format!("SHOW GRANTS FOR {who}")).await?;
                let database = self.database();
                let here = [database_pattern(d, &database), format!("{}.*", d.quote_ident(&database))];
                for (_, on) in lines.iter().filter_map(|r| grant_line(&text(&r[0]))).filter(|g| here.contains(&g.1)) {
                    let sql = format!("REVOKE ALL PRIVILEGES ON {on} FROM {who};");
                    if !out.contains(&sql) {
                        out.push(sql);
                    }
                }
            }
            DriverKind::SqlServer => {
                let known = self.ask(&format!("SELECT USER_ID({})", d.string_literal(&u.name))).await?;
                if known.first().is_none_or(|r| r[0].is_null()) {
                    out.push(format!("CREATE USER {who} FOR LOGIN {who};"));
                }
                out.extend(["db_datareader", "db_datawriter", "db_owner"].iter().filter(|r| u.member_of.iter().any(|m| m == *r)).map(|r| format!("ALTER ROLE {r} DROP MEMBER {who};")));
                out.push(format!("REVOKE EXECUTE TO {who};"));
            }
            other => bail!("{} has no users that Quarry can change", other.label()),
        }
        out.extend(self.grants(u, access, schema));
        Ok(out)
    }

    pub async fn password_sql(&self, u: &User, password: &str) -> Result<Vec<String>> {
        let secret = self.password_literal(password).await?;
        let who = self.user_sql(u);
        Ok(vec![match self.kind() {
            DriverKind::Postgres => format!("ALTER ROLE {who} PASSWORD {secret};"),
            DriverKind::SqlServer => format!("ALTER LOGIN {who} WITH PASSWORD = {secret};"),
            _ => format!("ALTER USER {who} IDENTIFIED BY {secret};"),
        }])
    }

    /// Statements that delete a user. Refuses where tables would go with them.
    pub async fn drop_user_sql(&self, u: &User) -> Result<Vec<String>> {
        let d = self.dialect();
        let (who, name) = (self.user_sql(u), d.string_literal(&u.name));
        if u.name.eq_ignore_ascii_case(self.config.user.trim()) {
            bail!("this connection signs in as {}", u.name);
        }
        match self.kind() {
            DriverKind::Postgres => {
                let owns = self
                    .ask(&format!("SELECT count(*), string_agg(DISTINCT COALESCE(b.datname, 'the server'), ', ') FROM pg_shdepend s JOIN pg_roles r ON r.oid = s.refobjid LEFT JOIN pg_database b ON b.oid = s.dbid WHERE s.refclassid = 'pg_authid'::regclass AND s.deptype = 'o' AND r.rolname = {name}"))
                    .await?;
                if let Some(r) = owns.first().filter(|r| text(&r[0]) != "0") {
                    bail!("{} owns things in {}. Give them to someone else first: REASSIGN OWNED BY {who} TO another_user", u.name, text(&r[1]));
                }
                // Owning nothing, only rights that they were given are dropped.
                Ok(vec![format!("DROP OWNED BY {who};"), format!("DROP ROLE {who};")])
            }
            DriverKind::MySql => Ok(vec![format!("DROP USER {who};")]),
            DriverKind::MariaDb => Ok(vec![format!("DROP {} {who};", if u.host.is_some() { "USER" } else { "ROLE" })]),
            DriverKind::SqlServer => {
                let known = self.ask(&format!("SELECT USER_ID({name}), SUSER_ID({name})")).await?;
                let is = |i: usize| known.first().is_some_and(|r| !r[i].is_null());
                let mut out = vec![];
                if is(0) {
                    out.push(format!("DROP USER {who};"));
                }
                if is(1) {
                    out.push(format!("DROP LOGIN {who};"));
                }
                Ok(out)
            }
            other => bail!("{} has no users that Quarry can delete", other.label()),
        }
    }

    /// Runs what the functions above gave. The history keeps `what`, never
    /// the statements: they can hold a password.
    pub async fn change_users(&self, what: &str, statements: &[String]) -> Result<()> {
        self.ensure_writable()?;
        if self.transaction().is_some() {
            bail!("commit or roll back what is open first");
        }
        // MySQL ends a transaction with each of these anyway, and says which failed.
        let done = self.driver().execute_batch(statements).await;
        // The error may repeat the statement.
        done.map_err(|e| anyhow::anyhow!("{}", without_secrets(&format!("{e:#}"))))?;
        self.record_history(&format!("-- {what}"));
        self.note_change(what, "Users and permissions are changed back from the page for them.");
        Ok(())
    }
}

/// A password that is hard to guess and can be read out loud: no 0 and O, no 1 and l.
pub fn random_password() -> String {
    const LETTERS: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    loop {
        // Four of them, of which only the first 6 bytes are used: those are all random.
        let bytes = (0..4).flat_map(|_| uuid::Uuid::new_v4().into_bytes().into_iter().take(6));
        let letters: Vec<char> = bytes.filter(|b| (*b as usize) < LETTERS.len() * 4).map(|b| LETTERS[b as usize % LETTERS.len()] as char).take(20).collect();
        let has = |f: fn(&char) -> bool| letters.iter().any(f);
        // SQL Server wants some of each.
        if letters.len() == 20 && has(char::is_ascii_digit) && has(char::is_ascii_lowercase) && has(char::is_ascii_uppercase) {
            return letters.chunks(5).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-");
        }
    }
}

/// The statements as they can be shown: passwords become dots.
pub fn without_secrets(sql: &str) -> String {
    let mut out = String::new();
    let mut rest = sql;
    while let Some(at) = ["PASSWORD = ", "PASSWORD ", "IDENTIFIED BY "].iter().filter_map(|w| Some(rest.find(&format!("{w}'")).or(rest.find(&format!("{w}N'")))? + w.len())).min() {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        out.push_str("'••••••'");
        let body = after.trim_start_matches('N');
        // Two quotes, or a backslash before one, are a part of it.
        let mut chars = body.char_indices().skip(1).peekable();
        let mut end = body.len();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => _ = chars.next(),
                '\'' if chars.peek().is_some_and(|n| n.1 == '\'') => _ = chars.next(),
                '\'' => {
                    end = i + 1;
                    break;
                }
                _ => {}
            }
        }
        rest = &body[end..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_grants() {
        assert_eq!(grant_line("GRANT SELECT, INSERT ON `a TO b`.* TO `ana`@`%`").unwrap(), ("SELECT, INSERT".into(), "`a TO b`.*".into()));
        assert_eq!(grant_line("GRANT `reader`@`%` TO `ana`@`%`"), None);
        assert_eq!(database_pattern(Dialect(DriverKind::MySql), "my_shop"), "`my\\_shop`.*");
        assert_eq!(mysql_access("USAGE"), Some(Access::Nothing));
        assert_eq!(mysql_access("SELECT, SHOW VIEW"), Some(Access::Read));
        assert_eq!(mysql_access("SELECT, INSERT, UPDATE, DELETE"), Some(Access::Write));
        assert_eq!(mysql_access("SELECT, INSERT"), None);
        assert_eq!(gather(vec![("A".into(), "x".into()), ("B".into(), "y".into()), ("A".into(), "z".into())]), [("A".to_string(), "x, z".to_string()), ("B".into(), "y".into())]);
    }

    #[test]
    fn makes_passwords() {
        let (a, b) = (random_password(), random_password());
        assert!(a.len() == 23 && a != b && !a.contains(['0', 'O', '1', 'l', 'I', 'o']), "{a}");
    }

    #[test]
    fn hides_passwords() {
        let sql = "CREATE LOGIN [a] WITH PASSWORD = N'it''s';\nCREATE USER 'b'@'%' IDENTIFIED BY 'x\\'y'; GRANT; ALTER ROLE \"c\" PASSWORD 'SCRAM$1';";
        assert_eq!(without_secrets(sql), "CREATE LOGIN [a] WITH PASSWORD = '••••••';\nCREATE USER 'b'@'%' IDENTIFIED BY '••••••'; GRANT; ALTER ROLE \"c\" PASSWORD '••••••';");
        assert_eq!(without_secrets("SELECT 'PASSWORD'"), "SELECT 'PASSWORD'");
    }
}
