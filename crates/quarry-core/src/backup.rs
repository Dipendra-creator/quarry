//! Backup and restore, once or on a schedule. Server engines use the vendor's
//! own dump and restore tools, found on PATH; without them, and for engines
//! whose tools write on the server, Quarry writes an SQL script itself.
//! SQLite is copied by SQLite. Connections over SSH go through their tunnel.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Datelike as _, Duration, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::model::{ConnectionConfig, DriverKind, SslMode};
use crate::session::{Outcome, Session};

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

/// A vendor's tool that is not installed.
#[derive(Debug)]
pub struct ToolMissing(String);

impl std::fmt::Display for ToolMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} was not found on PATH. Install the database client tools to use it.", self.0)
    }
}

impl std::error::Error for ToolMissing {}

/// A database client tool on the user's PATH (the login shell's, which
/// includes Homebrew and the like even when Quarry was opened from Finder).
fn tool(name: &str) -> Result<PathBuf> {
    crate::shell_env::find_program(name).ok_or_else(|| ToolMissing(name.to_string()).into())
}

/// A mongodump/mongorestore config file holding the connection string, so
/// the password stays out of the process list. Readable by the user only.
fn mongo_tool_config(c: &ConnectionConfig) -> Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("quarry-mongo-{}.yaml", uuid_like()));
    let uri = crate::driver::mongo_connection_string(c);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    use std::io::Write as _;
    options.open(&path)?.write_all(format!("uri: {}\n", serde_json::to_string(&uri)?).as_bytes())?;
    Ok(path)
}

fn uuid_like() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn run(mut cmd: Command) -> Result<()> {
    let out = cmd.env("PATH", crate::shell_env::user_path()).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// The config the tools connect with: the tunnel's local end, over SSH.
async fn reachable(c: &ConnectionConfig) -> Result<(ConnectionConfig, Option<crate::ssh::Tunnel>)> {
    match &c.ssh {
        Some(ssh) if !c.driver.is_file_based() => {
            let tunnel = crate::ssh::open(ssh, &c.host, c.port_or_default()).await?;
            let mut local = ConnectionConfig { host: "127.0.0.1".into(), port: Some(tunnel.local_port), ..c.clone() };
            // The certificate names the real server, not this end of the tunnel.
            if local.ssl_mode == SslMode::VerifyFull {
                local.ssl_mode = SslMode::VerifyCa;
            }
            Ok((local, Some(tunnel)))
        }
        _ => Ok((c.clone(), None)),
    }
}

/// File ending of a connection's backups.
pub fn extension(kind: DriverKind) -> &'static str {
    match kind {
        DriverKind::Sqlite => "db",
        DriverKind::Redis => "rdb",
        DriverKind::MongoDb => "archive.gz",
        _ => "sql",
    }
}

/// Backs up a connection's database to `path`. The file appears only once
/// the backup is whole. Returns what to know about it.
pub async fn backup(c: &ConnectionConfig, path: &Path) -> Result<Vec<String>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("could not make the folder {}", dir.display()))?;
    }
    let part = path.with_file_name(format!("{}.part", path.file_name().unwrap_or_default().to_string_lossy()));
    let _ = std::fs::remove_file(&part);
    let r = write_backup(c, &part).await;
    if let Err(e) = r {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(&part);
        bail!("the backup came out empty, so it was not kept");
    }
    // The whole database in a file: for its owner only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&part, path)?;
    r
}

async fn write_backup(c: &ConnectionConfig, path: &Path) -> Result<Vec<String>> {
    match c.driver {
        DriverKind::Sqlite => {
            let session = Session::connect(c.clone()).await?;
            // A whole, tidy copy, also while another program is writing.
            session.driver().execute("PRAGMA query_only = OFF").await?;
            let to = session.dialect().string_literal(&path.to_string_lossy());
            session.driver().execute(&format!("VACUUM INTO {to}")).await?;
            Ok(vec![])
        }
        DriverKind::Redis | DriverKind::MongoDb => {
            let (local, _tunnel) = reachable(c).await?;
            let to = path.to_path_buf();
            blocking(move || run_tool(&local, &to)).await?;
            Ok(vec![])
        }
        _ => {
            if c.database.is_empty() && c.driver.default_database().is_empty() && !matches!(c.driver, DriverKind::SqlServer) {
                bail!("set a database in the connection to back it up");
            }
            if !matches!(c.driver, DriverKind::SqlServer | DriverKind::CockroachDb) {
                let (local, _tunnel) = reachable(c).await?;
                let to = path.to_path_buf();
                match blocking(move || run_tool(&local, &to)).await {
                    Ok(()) => return Ok(vec![]),
                    // Missing, or older than the server: Quarry can still do it.
                    Err(e) if e.is::<ToolMissing>() || ["version mismatch", "root certificate"].iter().any(|w| format!("{e:#}").contains(w)) => {}
                    Err(e) => return Err(e),
                }
            }
            let session = Session::connect(c.clone()).await?;
            let mut notes = crate::dump::write(&session, path, &|_| {}).await?;
            notes.insert(0, "written by Quarry itself as an SQL script".into());
            Ok(notes)
        }
    }
}

/// The connection's SSL mode, as PostgreSQL's tools take it.
fn pg_ssl(cmd: &mut Command, mode: SslMode) {
    let verify = matches!(mode, SslMode::VerifyCa | SslMode::VerifyFull);
    cmd.env("PGSSLMODE", match mode {
        SslMode::Disable => "disable",
        SslMode::Prefer => "prefer",
        SslMode::Require => "require",
        SslMode::VerifyCa => "verify-ca",
        SslMode::VerifyFull => "verify-full",
    });
    // Without a file of their own they can use the system's certificates.
    let own = dirs::home_dir().is_some_and(|h| h.join(".postgresql/root.crt").exists());
    if verify && !own {
        cmd.env("PGSSLMODE", "verify-full").env("PGSSLROOTCERT", "system");
    }
}

/// The vendor's dump tool, writing to `path`.
fn run_tool(c: &ConnectionConfig, path: &Path) -> Result<()> {
    let port = c.port_or_default().to_string();
    let pw = c.password.clone().unwrap_or_default();
    match c.driver {
        DriverKind::Postgres | DriverKind::YugabyteDb => {
            // YugabyteDB ships its own pg_dump as ysql_dump.
            let dump = match c.driver {
                DriverKind::YugabyteDb => tool("ysql_dump").or_else(|_| tool("pg_dump"))?,
                _ => tool("pg_dump")?,
            };
            let mut cmd = Command::new(dump);
            pg_ssl(&mut cmd, c.ssl_mode);
            cmd.args(["-h", &c.host, "-p", &port, "-U", &c.user, "-d", &c.database, "-f"]).arg(path).env("PGPASSWORD", pw);
            run(cmd)?;
        }
        DriverKind::MySql | DriverKind::MariaDb | DriverKind::TiDb => {
            let mut cmd = Command::new(tool("mysqldump")?);
            cmd.args(["-h", &c.host, "-P", &port, "-u", &c.user]);
            if c.driver == DriverKind::TiDb {
                // TiDB has no LOCK TABLES for dumps; a snapshot read is consistent.
                cmd.args(["--single-transaction", "--skip-lock-tables", "--column-statistics=0"]);
            }
            cmd.arg("--result-file").arg(path).arg(&c.database).env("MYSQL_PWD", pw);
            run(cmd)?;
        }
        DriverKind::Redis => {
            // An RDB snapshot of the whole server, downloaded over the connection.
            let mut cmd = Command::new(tool("redis-cli")?);
            cmd.args(["-h", &c.host, "-p", &port]);
            if !c.user.trim().is_empty() {
                cmd.args(["--user", c.user.trim()]);
            }
            if matches!(c.ssl_mode, SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull) {
                cmd.arg("--tls");
                if c.ssl_mode == SslMode::Require {
                    cmd.arg("--insecure");
                }
            }
            cmd.arg("--rdb").arg(path).env("REDISCLI_AUTH", pw);
            run(cmd)?;
        }
        DriverKind::MongoDb => {
            let db = if c.database.trim().is_empty() { None } else { Some(c.database.trim().to_string()) };
            let mut cmd = Command::new(tool("mongodump")?);
            let config = mongo_tool_config(c)?;
            cmd.arg(format!("--config={}", config.display())).arg(format!("--archive={}", path.display())).arg("--gzip");
            if let Some(db) = &db {
                cmd.arg(format!("--db={db}"));
            }
            let r = run(cmd);
            let _ = std::fs::remove_file(&config);
            r?;
        }
        _ => bail!("{} has no backup tool", c.driver.label()),
    }
    Ok(())
}

/// Runs a backup file into a connection's database.
pub async fn restore(c: ConnectionConfig, path: PathBuf) -> Result<String> {
    let (local, _tunnel) = reachable(&c).await?;
    let (session_config, file) = (c, path.clone());
    match restore_here(local, path).await {
        // Quarry can run a plain script itself.
        Err(e) if e.is::<ToolMissing>() && session_config.driver.is_relational() => {
            let script = std::fs::read_to_string(&file).context("the file is not a plain SQL script")?;
            if script.lines().any(|l| l.starts_with("COPY ") && l.trim_end().ends_with("FROM stdin;")) {
                return Err(e.context("this file was made by pg_dump, which only psql can read"));
            }
            run_script(session_config, &script).await
        }
        r => r,
    }
}

async fn run_script(c: ConnectionConfig, script: &str) -> Result<String> {
    let session = Session::connect(c).await?;
    // Sessions open read-only; restoring is the write the user asked for.
    session.set_read_only(false).await?;
    let out = session.run_script(script, None).await;
    if let Some(o) = out.last() {
        if let Outcome::Error(e) = &o.outcome {
            let statement: String = o.statement.chars().take(200).collect();
            bail!("stopped after {}, at:\n{statement}\n{e}", crate::chart::count(out.len() as u64 - 1, "statement"));
        }
    }
    Ok(format!("Ran {}", crate::chart::count(out.len() as u64, "statement")))
}

async fn restore_here(c: ConnectionConfig, path: PathBuf) -> Result<String> {
    let port = c.port_or_default().to_string();
    let pw = c.password.clone().unwrap_or_default();
    match c.driver {
        DriverKind::Sqlite | DriverKind::Redis | DriverKind::ClickHouse => {
            let what = if c.driver == DriverKind::Redis { "Redis restore expects a text file of commands, one per line" } else { "the file is not a plain .sql script" };
            let script = std::fs::read_to_string(&path).context(what)?;
            run_script(c, &script).await
        }
        DriverKind::Postgres | DriverKind::CockroachDb | DriverKind::YugabyteDb => blocking(move || {
            let mut cmd = Command::new(tool("psql")?);
            pg_ssl(&mut cmd, c.ssl_mode);
            cmd.args(["-h", &c.host, "-p", &port, "-U", &c.user, "-d", &c.database, "-v", "ON_ERROR_STOP=1", "-f"]).arg(&path).env("PGPASSWORD", pw);
            run(cmd)?;
            Ok(format!("Restored {}", path.display()))
        })
        .await,
        DriverKind::MySql | DriverKind::MariaDb | DriverKind::TiDb => blocking(move || {
            let mut cmd = Command::new(tool("mysql")?);
            cmd.args(["-h", &c.host, "-P", &port, "-u", &c.user, &c.database]).env("MYSQL_PWD", pw).stdin(std::fs::File::open(&path)?);
            run(cmd)?;
            Ok(format!("Restored {}", path.display()))
        })
        .await,
        // A mongodump archive (gzipped, as Quarry writes them).
        DriverKind::MongoDb => blocking(move || {
            let mut cmd = Command::new(tool("mongorestore")?);
            let config = mongo_tool_config(&c)?;
            cmd.arg(format!("--config={}", config.display())).arg(format!("--archive={}", path.display())).arg("--gzip");
            let r = run(cmd);
            let _ = std::fs::remove_file(&config);
            r?;
            Ok(format!("Restored {}", path.display()))
        })
        .await,
        // A .sql script (with GO batches) through sqlcmd; .bak files are restored by the server.
        DriverKind::SqlServer => blocking(move || {
            let mut cmd = Command::new(tool("sqlcmd")?);
            cmd.args(["-S", &format!("{},{port}", c.host), "-U", &c.user, "-b", "-C", "-i"]).arg(&path).env("SQLCMDPASSWORD", pw);
            if !c.database.is_empty() {
                cmd.args(["-d", &c.database]);
            }
            run(cmd)?;
            Ok(format!("Restored {}", path.display()))
        })
        .await,
    }
}

// ---- on a schedule ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Every {
    Hours(u32),
    /// At this hour, local time.
    Day { hour: u32 },
    /// On this day, 0 = Monday.
    Week { day: u32, hour: u32 },
}

impl Every {
    pub fn label(self) -> String {
        const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
        match self {
            Every::Hours(1) => "Every hour".into(),
            Every::Hours(n) => format!("Every {n} hours"),
            Every::Day { hour } => format!("Every day at {hour:02}:00"),
            Every::Week { day, hour } => format!("Every {} at {hour:02}:00", DAYS[day as usize % 7]),
        }
    }

    /// The first time after `last`, in local time.
    fn next(self, last: NaiveDateTime) -> NaiveDateTime {
        let at = |d: NaiveDateTime, hour: u32| d.date().and_hms_opt(hour.min(23), 0, 0).unwrap_or(d);
        match self {
            Every::Hours(n) => last + Duration::hours(n.max(1) as i64),
            Every::Day { hour } => {
                let today = at(last, hour);
                if today > last { today } else { today + Duration::days(1) }
            }
            Every::Week { day, hour } => {
                let ahead = (day as i64 % 7 - last.weekday().num_days_from_monday() as i64).rem_euclid(7);
                let this = at(last, hour) + Duration::days(ahead);
                if this > last { this } else { this + Duration::days(7) }
            }
        }
    }
}

/// A connection backed up by itself while Quarry is open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub id: String,
    pub connection_id: String,
    pub every: Every,
    pub folder: PathBuf,
    /// Backups to keep; older ones this schedule made are deleted.
    pub keep: usize,
    pub on: bool,
    /// Unix seconds. Set to now when made, so the first backup comes when due.
    pub last_try: i64,
    pub last_ok: Option<i64>,
    pub last_error: Option<String>,
    /// File names this schedule made, oldest first: the only files it may delete.
    pub files: Vec<String>,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            connection_id: String::new(),
            every: Every::Day { hour: 13 },
            folder: PathBuf::new(),
            keep: 7,
            on: true,
            last_try: Local::now().timestamp(),
            last_ok: None,
            last_error: None,
            files: vec![],
        }
    }
}

fn local(at: i64) -> NaiveDateTime {
    DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&Local).naive_local()
}

impl Schedule {
    /// When it runs next; in the past if a time was missed while Quarry was closed.
    pub fn next(&self) -> NaiveDateTime {
        let next = self.every.next(local(self.last_try));
        // After a failure, not only at the next turn.
        match self.last_error {
            Some(_) => next.min(local(self.last_try) + Duration::minutes(30)),
            None => next,
        }
    }

    pub fn is_due(&self, now: DateTime<Local>) -> bool {
        self.on && self.next() <= now.naive_local()
    }

    /// `shop-2026-12-26-1300.sql`, a name not yet taken.
    fn file_name(&self, c: &ConnectionConfig, now: DateTime<Local>) -> String {
        let clean: String = c.display_name().chars().map(|x| if x.is_alphanumeric() || x == '-' || x == '_' { x } else { '-' }).collect();
        let stem = format!("{}-{}", clean.trim_matches('-'), now.format("%Y-%m-%d-%H%M%S"));
        format!("{stem}.{}", extension(c.driver))
    }

    /// Makes one backup now, then deletes this schedule's oldest beyond
    /// `keep`. Files it did not make are never touched.
    pub async fn run(&mut self, c: &ConnectionConfig) -> Result<PathBuf> {
        let now = Local::now();
        self.last_try = now.timestamp();
        let path = self.folder.join(self.file_name(c, now));
        let r = async {
            if !c.save_password && c.password.is_none() && !c.driver.is_file_based() {
                bail!("this connection asks for its password every time, so it cannot be backed up by itself; store its password to use this");
            }
            if path.exists() {
                bail!("{} is already there", path.display());
            }
            backup(c, &path).await
        }
        .await;
        match r {
            Ok(_) => {
                self.last_ok = Some(now.timestamp());
                self.last_error = None;
                self.files.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned());
                while self.files.len() > self.keep.max(1) {
                    let old = self.files.remove(0);
                    // A plain name in this folder, whatever the settings file says.
                    if Path::new(&old).components().count() == 1 {
                        let _ = std::fs::remove_file(self.folder.join(old));
                    }
                }
                Ok(path)
            }
            Err(e) => {
                self.last_error = Some(format!("{e:#}"));
                Err(e)
            }
        }
    }
}

/// The schedules, in `backups.json`.
pub struct Schedules {
    path: PathBuf,
    pub list: Vec<Schedule>,
}

impl Schedules {
    pub fn load() -> Result<Self> {
        Self::load_from(crate::store::config_dir().join("backups.json"))
    }

    pub fn load_from(path: PathBuf) -> Result<Self> {
        Ok(Self { list: crate::store::read_json(&path)?, path })
    }

    pub fn save(&self) -> Result<()> {
        crate::store::write_json(&self.path, &self.list)
    }

    pub fn upsert(&mut self, s: Schedule) -> Result<()> {
        match self.list.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s,
            None => self.list.push(s),
        }
        self.save()
    }

    /// Stops a schedule. Its backups stay where they are.
    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.list.retain(|s| s.id != id);
        self.save()
    }

    pub fn due(&self, now: DateTime<Local>) -> Option<&Schedule> {
        self.list.iter().filter(|s| s.is_due(now)).min_by_key(|s| s.last_try)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn next_times() {
        // 2026-12-26 is a Saturday.
        let from = at("2026-12-26 10:30");
        assert_eq!(Every::Hours(6).next(from), at("2026-12-26 16:30"));
        assert_eq!(Every::Day { hour: 13 }.next(from), at("2026-12-26 13:00"));
        assert_eq!(Every::Day { hour: 9 }.next(from), at("2026-12-27 09:00"));
        assert_eq!(Every::Week { day: 5, hour: 9 }.next(from), at("2027-01-02 09:00"));
        assert_eq!(Every::Week { day: 5, hour: 11 }.next(from), at("2026-12-26 11:00"));
        assert_eq!(Every::Week { day: 0, hour: 0 }.next(from), at("2026-12-28 00:00"));
    }

    #[tokio::test]
    async fn keeps_only_its_own_newest() {
        let dir = std::env::temp_dir().join(format!("quarry-backups-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("source.db");
        std::fs::File::create(&db).unwrap();
        unsafe { std::env::set_var("QUARRY_CONFIG_DIR", dir.join("cfg")) };
        let c = ConnectionConfig { driver: DriverKind::Sqlite, name: "My/Shop".into(), file_path: db.to_string_lossy().into(), ..Default::default() };
        let s = Session::connect(c.clone()).await.unwrap();
        s.set_read_only(false).await.unwrap();
        s.execute("CREATE TABLE t (a int)").await.unwrap();
        s.execute("INSERT INTO t VALUES (1), (2)").await.unwrap();
        let folder = dir.join("out");
        let mut plan = Schedule { folder: folder.clone(), keep: 2, last_try: 0, ..Default::default() };
        assert!(plan.is_due(Local::now()), "a time was missed");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("My-Shop-2020-01-01-000000.db"), "someone else's").unwrap();
        let mut made = vec![];
        for i in 0..3 {
            // Names differ by the second.
            if i > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            }
            made.push(plan.run(&c).await.unwrap());
        }
        assert!(!plan.is_due(Local::now()));
        assert!(!made[0].exists() && made[1].exists() && made[2].exists());
        assert!(folder.join("My-Shop-2020-01-01-000000.db").exists(), "not its own file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&made[2]).unwrap().permissions().mode() & 0o777, 0o600, "nobody else can read it");
        }
        let copy = Session::connect(ConnectionConfig { file_path: made[2].to_string_lossy().into(), id: "copy".into(), ..c.clone() }).await.unwrap();
        assert_eq!(copy.execute("SELECT COUNT(*) FROM t").await.unwrap().rows[0][0].display(), "2");
        // A failure is kept, tried again within the hour, and deletes nothing.
        let gone = ConnectionConfig { file_path: dir.join("no/such.db").to_string_lossy().into(), ..c.clone() };
        assert!(plan.run(&gone).await.is_err());
        assert!(plan.last_error.is_some() && made[1].exists() && plan.next() <= local(plan.last_try) + Duration::minutes(30));
        let ask = ConnectionConfig { driver: DriverKind::Postgres, save_password: false, ..Default::default() };
        assert!(plan.run(&ask).await.unwrap_err().to_string().contains("every time"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
