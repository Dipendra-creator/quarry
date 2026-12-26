//! Reads a connection from the address that a cloud console, a `.env` file or
//! another program gives: a URL, `key=value` words, or an ADO string.

use crate::model::{ConnectionConfig, DriverKind, SslMode};

/// `None` for text that is not an address. What it leaves out is as in a new
/// connection.
pub fn parse(text: &str) -> Option<ConnectionConfig> {
    let text = text.trim().trim_matches(['"', '\'']);
    // DATABASE_URL=…, as copied from a .env file.
    let text = match text.split_once('=') {
        Some((name, rest)) if rest.contains("://") && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') => rest.trim_matches(['"', '\'']),
        _ => text,
    };
    let text = text.strip_prefix("jdbc:").unwrap_or(text);
    match text.contains("://") {
        true => url(text),
        false => words(text),
    }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(c)) => {
                out.push(c);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn url(text: &str) -> Option<ConnectionConfig> {
    let (scheme, rest) = text.split_once("://")?;
    // postgresql+psycopg2://, as SQLAlchemy writes it.
    let base = scheme.split('+').next().unwrap_or(scheme).to_lowercase();
    let mut secure = None;
    let kind = match base.as_str() {
        "postgres" | "postgresql" | "pgsql" => DriverKind::Postgres,
        "cockroachdb" | "cockroach" => DriverKind::CockroachDb,
        "mysql" | "mysql2" => DriverKind::MySql,
        "mariadb" => DriverKind::MariaDb,
        "tidb" => DriverKind::TiDb,
        "sqlserver" | "mssql" => DriverKind::SqlServer,
        "redis" | "valkey" => DriverKind::Redis,
        "rediss" | "valkeys" => {
            secure = Some(SslMode::Require);
            DriverKind::Redis
        }
        "clickhouse" | "ch" => DriverKind::ClickHouse,
        "clickhouses" | "chs" => {
            secure = Some(SslMode::Require);
            DriverKind::ClickHouse
        }
        "sqlite" | "sqlite3" | "file" => {
            let mut c = ConnectionConfig::new(DriverKind::Sqlite);
            let path = rest.split('?').next().unwrap_or(rest);
            // sqlite:////abs/path is SQLAlchemy's; C:/ follows a slash.
            let path = if path.starts_with("//") { &path[1..] } else { path };
            let path = if path.as_bytes().get(2) == Some(&b':') { path.trim_start_matches('/') } else { path };
            c.file_path = decode(path);
            return (!c.file_path.is_empty()).then_some(c);
        }
        "mongodb" => {
            // Its options are the driver's own, so the whole string stays.
            let mut c = ConnectionConfig::new(DriverKind::MongoDb);
            c.host = text.to_string();
            return Some(c);
        }
        _ => return None,
    };
    let mut c = ConnectionConfig::new(kind);
    // SQL Server's JDBC form has ;key=value after the host.
    let (rest, options) = match rest.find(['?', ';']) {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (rest, ""),
    };
    let (place, database) = rest.split_once('/').unwrap_or((rest, ""));
    let (login, address) = match place.rsplit_once('@') {
        Some((l, a)) => (Some(l), a),
        None => (None, place),
    };
    if let Some(login) = login {
        let (user, password) = login.split_once(':').map_or((login, None), |(u, p)| (u, Some(p)));
        // redis://:password@host has no user.
        c.user = decode(user);
        c.password = password.map(decode).filter(|p| !p.is_empty());
    }
    // Of several hosts, the first.
    let address = address.split(',').next().unwrap_or(address);
    let (host, port) = match address.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') && p.chars().all(|c| c.is_ascii_digit()) => (h, p.parse().ok()),
        _ => (address, None),
    };
    c.host = decode(host.trim_matches(['[', ']']));
    c.port = port.or(c.port);
    if !database.is_empty() {
        c.database = decode(database.trim_end_matches('/'));
    }
    for (key, value) in options.split(['&', ';']).filter_map(|o| o.split_once('=')) {
        option(&mut c, key, &decode(value));
    }
    if c.ssl_mode == SslMode::Prefer {
        c.ssl_mode = secure.unwrap_or(c.ssl_mode);
    }
    if c.host.is_empty() {
        c.host = "127.0.0.1".into();
    }
    // Hosts that say which engine they are.
    let host = c.host.to_lowercase();
    if kind == DriverKind::Postgres && host.ends_with(".cockroachlabs.cloud") {
        c.driver = DriverKind::CockroachDb;
    }
    if kind == DriverKind::MySql && host.ends_with(".tidbcloud.com") {
        c.driver = DriverKind::TiDb;
    }
    Some(c)
}

fn option(c: &mut ConnectionConfig, key: &str, value: &str) {
    let yes = matches!(value.to_lowercase().as_str(), "true" | "1" | "yes" | "on" | "require" | "required" | "mandatory" | "strict");
    match key.trim().to_lowercase().replace([' ', '_', '-'], "").as_str() {
        "host" | "hostaddr" | "server" | "datasource" | "address" | "addr" => {
            let place = value.trim_start_matches("tcp:");
            let (host, port) = place.split_once([',', ':']).unwrap_or((place, ""));
            c.host = host.trim().into();
            c.port = port.trim().parse().ok().or(c.port);
        }
        "port" => c.port = value.parse().ok().or(c.port),
        "user" | "userid" | "uid" | "username" => c.user = value.into(),
        "password" | "pwd" => c.password = Some(value.to_string()).filter(|p| !p.is_empty()),
        "dbname" | "database" | "databasename" | "initialcatalog" => c.database = value.into(),
        "sslmode" | "sslrootcert" | "ssl" | "usessl" | "secure" | "encrypt" | "tls" => {
            c.ssl_mode = match value.to_lowercase().replace('_', "-").as_str() {
                "disable" | "disabled" | "false" | "0" | "no" | "off" => SslMode::Disable,
                "allow" | "prefer" | "preferred" | "optional" => SslMode::Prefer,
                "verify-ca" => SslMode::VerifyCa,
                "verify-full" | "verify-identity" | "system" => SslMode::VerifyFull,
                _ if yes => SslMode::Require,
                _ => c.ssl_mode,
            }
        }
        _ => {}
    }
}

/// `host=… user=…` of libpq, or `Server=…;User Id=…` of .NET.
fn words(text: &str) -> Option<ConnectionConfig> {
    let ado = text.contains(';');
    let mut pairs: Vec<(String, String)> = vec![];
    let mut chars = text.chars().peekable();
    while chars.peek().is_some() {
        let key: String = chars.by_ref().take_while(|c| *c != '=').collect();
        let mut value = String::new();
        while chars.peek().is_some_and(|c| c.is_whitespace()) && !ado {
            chars.next();
        }
        let quote = chars.next_if(|c| matches!(c, '\'' | '"'));
        while let Some(c) = chars.next() {
            match (c, quote) {
                ('\\', Some('\'')) => value.extend(chars.next()),
                (c, Some(q)) if c == q => {
                    chars.next_if(|c| *c == ';');
                    break;
                }
                (';', None) if ado => break,
                (c, None) if !ado && c.is_whitespace() => break,
                (c, _) => value.push(c),
            }
        }
        pairs.push((key.trim().to_lowercase(), if quote.is_some() { value } else { value.trim().to_string() }));
    }
    let has = |names: &[&str]| pairs.iter().any(|(k, _)| names.contains(&k.as_str()));
    if pairs.len() < 2 || !has(&["host", "hostaddr", "server", "data source", "addr", "address"]) || !has(&["user", "user id", "uid", "username", "dbname", "database", "initial catalog"]) {
        return None;
    }
    let kind = if !ado {
        DriverKind::Postgres
    } else if has(&["server", "data source"]) && !has(&["port", "sslmode"]) {
        DriverKind::SqlServer
    } else if has(&["server"]) {
        DriverKind::MySql
    } else {
        DriverKind::Postgres
    };
    let mut c = ConnectionConfig::new(kind);
    for (k, v) in &pairs {
        option(&mut c, k, v);
    }
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made up, and put together here so that no scanner takes them for real.
    fn at(scheme: &str, rest: &str) -> String {
        format!("{scheme}://ann:p%40ss%3A1@{rest}")
    }

    #[test]
    fn addresses_of_every_kind() {
        let c = parse(&at("postgresql", "db.example.com:6543/shop?sslmode=verify-full&application_name=x")).unwrap();
        assert_eq!((c.driver, c.host.as_str(), c.port, c.user.as_str(), c.password.as_deref(), c.database.as_str(), c.ssl_mode), (DriverKind::Postgres, "db.example.com", Some(6543), "ann", Some("p@ss:1"), "shop", SslMode::VerifyFull));
        let c = parse(&format!("DATABASE_URL=\"{}\"", at("mysql2", "h/app?ssl=true"))).unwrap();
        assert_eq!((c.driver, c.port, c.ssl_mode), (DriverKind::MySql, Some(3306), SslMode::Require));
        let c = parse("jdbc:sqlserver://h:1444;databaseName=shop;user=sa;password=x y;encrypt=false").unwrap();
        assert_eq!((c.driver, c.port, c.database.as_str(), c.password.as_deref(), c.ssl_mode), (DriverKind::SqlServer, Some(1444), "shop", Some("x y"), SslMode::Disable));
        let c = parse("rediss://:secret@cache.example.com:6380/2").unwrap();
        assert_eq!((c.driver, c.user.as_str(), c.password.as_deref(), c.database.as_str(), c.ssl_mode), (DriverKind::Redis, "", Some("secret"), "2", SslMode::Require));
        assert_eq!(parse(&at("mongodb+srv", "c.example.com/?w=1")).unwrap().host, at("mongodb+srv", "c.example.com/?w=1"));
        assert_eq!(parse(&at("postgres", "x.cockroachlabs.cloud:26257/d")).unwrap().driver, DriverKind::CockroachDb);
        let c = parse("postgres://[::1]:5433/").unwrap();
        assert_eq!((c.host.as_str(), c.port, c.user.as_str()), ("::1", Some(5433), "postgres"));
        for (text, path) in [("sqlite:////var/a%20b.db", "/var/a b.db"), ("sqlite:///rel.db", "/rel.db"), ("sqlite:///C:/x/y.db", "C:/x/y.db")] {
            assert_eq!(parse(text).unwrap().file_path, path);
        }
    }

    #[test]
    fn words_of_other_programs() {
        let c = parse("host=h port=5433 user=ann password='it\\'s here' dbname=shop sslmode=require").unwrap();
        assert_eq!((c.driver, c.port, c.password.as_deref(), c.database.as_str(), c.ssl_mode), (DriverKind::Postgres, Some(5433), Some("it's here"), "shop", SslMode::Require));
        let c = parse("Server=tcp:x.database.windows.net,1433;Initial Catalog=shop;User ID=ann;Password=\"a;b\";Encrypt=True;").unwrap();
        assert_eq!((c.driver, c.host.as_str(), c.port, c.database.as_str(), c.password.as_deref(), c.ssl_mode), (DriverKind::SqlServer, "x.database.windows.net", Some(1433), "shop", Some("a;b"), SslMode::Require));
        for no in ["", "127.0.0.1", "my postgres", "db.example.com:5432", "a=b", "https://example.com/x", "postgres"] {
            assert!(parse(no).is_none(), "{no}");
        }
    }
}
