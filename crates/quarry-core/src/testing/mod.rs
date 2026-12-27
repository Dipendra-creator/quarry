//! "Just for testing": a small database to try Quarry with, made with Docker
//! on this computer, so that nobody has to point a new program at data that
//! matters. SQLite needs no Docker and gets a file.
//!
//! Every container is published on 127.0.0.1 only, because the user name and
//! password are both `root`. Containers carry a label that says which Quarry
//! made them, and only those are ever stopped or removed.

mod data;

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};

pub use data::{Example, examples, holds, script};

use crate::model::{ConnTag, ConnectionConfig, DriverKind, SslMode};
use crate::session::Session;

/// User name and password of every testing database.
pub const LOGIN: &str = "root";
const DATABASE: &str = "shop";
const ID_PREFIX: &str = "quarry-testing-";
/// Container names while a database is being made. It gets its real name when
/// it is filled, so that one that was interrupted is never taken for whole.
const UNFINISHED: &str = "quarry-unfinished-";

const LABEL_KIND: &str = "io.github.dipendra-creator.quarry.testing";
const LABEL_HOME: &str = "io.github.dipendra-creator.quarry.home";
const LABEL_PORT: &str = "io.github.dipendra-creator.quarry.port";

/// How long a server may take from its start until it answers.
const PATIENCE: Duration = Duration::from_secs(600);

/// Terms that the person has to accept before an image may run.
pub struct License {
    pub text: &'static str,
    pub url: &'static str,
}

/// How to run one engine.
pub struct Recipe {
    pub kind: DriverKind,
    pub image: &'static str,
    port: u16,
    env: &'static [(&'static str, &'static str)],
    args: &'static [&'static str],
    /// What the download weighs, about.
    pub megabytes: u32,
    pub license: Option<License>,
    /// Something to know before starting it.
    pub note: Option<&'static str>,
}

const RECIPES: [Recipe; 10] = [
    Recipe {
        kind: DriverKind::Postgres,
        image: "postgres:17-alpine",
        port: 5432,
        env: &[("POSTGRES_USER", LOGIN), ("POSTGRES_PASSWORD", LOGIN), ("POSTGRES_DB", DATABASE)],
        args: &[],
        megabytes: 120,
        license: None,
        note: None,
    },
    Recipe {
        kind: DriverKind::MySql,
        image: "mysql:8.4",
        port: 3306,
        env: &[("MYSQL_ROOT_PASSWORD", LOGIN), ("MYSQL_DATABASE", DATABASE)],
        args: &[],
        megabytes: 250,
        license: None,
        note: None,
    },
    Recipe {
        kind: DriverKind::MariaDb,
        image: "mariadb:11.8",
        port: 3306,
        env: &[("MARIADB_ROOT_PASSWORD", LOGIN), ("MARIADB_DATABASE", DATABASE)],
        args: &[],
        megabytes: 110,
        license: None,
        note: None,
    },
    Recipe {
        kind: DriverKind::SqlServer,
        image: "mcr.microsoft.com/mssql/server:2022-latest",
        port: 1433,
        // ACCEPT_EULA and the password of `sa` are added when it is made.
        env: &[("MSSQL_PID", "Developer")],
        args: &[],
        megabytes: 490,
        license: Some(License {
            text: "Microsoft asks you to accept its license terms for SQL Server. The Developer edition is free, but not for production use.",
            url: "https://go.microsoft.com/fwlink/?linkid=857698",
        }),
        note: Some("Needs about 2 GB of memory. Microsoft makes it for Intel and AMD processors, so on others, such as Apple silicon, Docker has to imitate one."),
    },
    Recipe {
        kind: DriverKind::ClickHouse,
        image: "clickhouse/clickhouse-server:26.8",
        port: 8123,
        env: &[("CLICKHOUSE_USER", LOGIN), ("CLICKHOUSE_PASSWORD", LOGIN), ("CLICKHOUSE_DB", DATABASE), ("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1")],
        args: &[],
        megabytes: 290,
        license: None,
        note: None,
    },
    Recipe {
        kind: DriverKind::CockroachDb,
        image: "cockroachdb/cockroach:latest-v26.2",
        port: 26257,
        env: &[("COCKROACH_DATABASE", DATABASE), ("COCKROACH_USER", LOGIN), ("COCKROACH_PASSWORD", LOGIN), ("COCKROACH_SKIP_ENABLING_DIAGNOSTIC_REPORTING", "true")],
        args: &["start-single-node"],
        megabytes: 200,
        license: None,
        note: None,
    },
    Recipe {
        kind: DriverKind::YugabyteDb,
        image: "yugabytedb/yugabyte:2025.2.9.1-b3",
        port: 5433,
        env: &[("YSQL_USER", LOGIN), ("YSQL_PASSWORD", LOGIN), ("YSQL_DB", DATABASE)],
        args: &["bin/yugabyted", "start", "--background=false", "--callhome=false"],
        megabytes: 430,
        license: None,
        note: None,
    },
    Recipe { kind: DriverKind::TiDb, image: "pingcap/tidb:v8.5.5", port: 4000, env: &[], args: &[], megabytes: 250, license: None, note: None },
    Recipe {
        kind: DriverKind::Redis,
        image: "redis:8-alpine",
        port: 6379,
        env: &[],
        args: &["redis-server", "--user", LOGIN, "on", ">root", "~*", "&*", "+@all", "--user", "default", "off"],
        megabytes: 50,
        license: None,
        note: None,
    },
    Recipe {
        kind: DriverKind::MongoDb,
        image: "mongo:8.0",
        port: 27017,
        env: &[("MONGO_INITDB_ROOT_USERNAME", LOGIN), ("MONGO_INITDB_ROOT_PASSWORD", LOGIN)],
        args: &[],
        megabytes: 320,
        license: None,
        note: None,
    },
];

/// How to run `kind`. `None` for SQLite, which is a file.
pub fn recipe(kind: DriverKind) -> Option<&'static Recipe> {
    RECIPES.iter().find(|r| r.kind == kind)
}

/// The connection's id, the same each time, which is how Quarry knows it again.
pub fn connection_id(kind: DriverKind) -> String {
    format!("{ID_PREFIX}{}", slug(kind))
}

/// The engine, when `id` is the connection of a testing database.
pub fn kind_of(id: &str) -> Option<DriverKind> {
    let name = id.strip_prefix(ID_PREFIX)?;
    DriverKind::ALL.into_iter().find(|k| slug(*k) == name)
}

fn slug(kind: DriverKind) -> String {
    format!("{kind:?}").to_lowercase()
}

/// What to connect with. `port` does not matter for SQLite.
pub fn connection(kind: DriverKind, port: u16) -> ConnectionConfig {
    let base = ConnectionConfig { id: connection_id(kind), name: format!("{} test shop", kind.label()), tag: ConnTag::Testing, ..ConnectionConfig::new(kind) };
    if kind.is_file_based() {
        return ConnectionConfig { file_path: file().to_string_lossy().into_owned(), ..base };
    }
    ConnectionConfig {
        port: Some(port),
        user: LOGIN.into(),
        password: Some(LOGIN.into()),
        database: if kind == DriverKind::Redis { String::new() } else { DATABASE.into() },
        // It never leaves this computer. CockroachDB takes a password only over TLS.
        ssl_mode: if kind == DriverKind::CockroachDb { SslMode::Require } else { SslMode::Disable },
        ..base
    }
}

/// The SQLite one.
fn file() -> PathBuf {
    crate::store::config_dir().join("testing").join("shop.db")
}

// ---- docker ---------------------------------------------------------------------------

/// Whether a `docker` command is installed. The first call may take a few
/// seconds, because it asks the login shell for its PATH.
pub fn has_docker() -> bool {
    program().is_some()
}

fn program() -> Option<PathBuf> {
    crate::shell_env::find_program("docker").or_else(|| {
        // Docker Desktop without its command-line links.
        Some(PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker")).filter(|p| cfg!(target_os = "macos") && p.is_file())
    })
}

fn command(args: &[&str]) -> Result<tokio::process::Command> {
    let program = program().context("Docker is not installed on this computer")?;
    let mut cmd = tokio::process::Command::new(program);
    // Docker starts helpers of its own to sign in to registries.
    cmd.args(args).env("PATH", crate::shell_env::user_path());
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // No console window flashing up from the GUI app.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    Ok(cmd)
}

/// Runs `docker` and returns what it printed.
async fn docker(args: &[&str]) -> Result<String> {
    let run = command(args)?.output();
    let out = tokio::time::timeout(Duration::from_secs(60), run).await.context("Docker does not answer. Restart Docker and try again.")??;
    if !out.status.success() {
        bail!(explain(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Docker's error in words that say what to do.
fn explain(stderr: &str) -> String {
    let text = stderr.trim();
    let low = text.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|p| low.contains(p));
    if has(&["permission denied while trying to connect", "dial unix /var/run/docker.sock: connect: permission denied"]) {
        "Your user may not use Docker. On Linux, add yourself to the docker group, sign in again and try once more.".into()
    } else if has(&["cannot connect to the docker daemon", "failed to connect to the docker api", "error during connect", "docker desktop is not running", "docker daemon is not running"]) {
        "Docker is installed but not running. Start Docker, wait until it is ready and try again.".into()
    } else if has(&["port is already allocated", "address already in use", "ports are not available", "bind for 127.0.0.1"]) {
        "Another program took that port just now. Try again, and Quarry finds a free one.".into()
    } else if has(&["no space left on device"]) {
        "The disk Docker uses is full. Free some space and try again.".into()
    } else if has(&["no such host", "tls handshake timeout", "i/o timeout", "network is unreachable", "temporary failure in name resolution"]) {
        format!("Docker could not download the database. Check the internet connection.\n{}", last_lines(text, 2))
    } else {
        format!("Docker says: {}", last_lines(text, 4))
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// An error unless Docker runs, on this computer, and takes Linux images.
pub async fn check_docker() -> Result<()> {
    // Elsewhere, 127.0.0.1 would be that computer's, and its port could not be reached.
    let host = docker(&["context", "inspect", "--format", "{{.Endpoints.docker.Host}}"]).await.unwrap_or_default();
    if !is_local(&host) {
        bail!("Docker is set to run on another computer ({host}). Testing databases only work with Docker on this one.");
    }
    let os = docker(&["version", "--format", "{{.Server.Os}}"]).await?;
    if os != "linux" {
        bail!("Docker is set to Windows containers. Switch it to Linux containers and try again.");
    }
    Ok(())
}

fn is_local(host: &str) -> bool {
    match host.split_once("://") {
        None | Some(("unix" | "npipe" | "fd", _)) => true,
        Some((_, rest)) => ["localhost", "127.0.0.1", "[::1]"].iter().any(|l| rest == *l || rest.starts_with(&format!("{l}:"))),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Stopped,
    /// Quarry was interrupted while it made this one.
    Unfinished,
}

/// A testing database that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: DriverKind,
    pub state: State,
    /// On 127.0.0.1. 0 for SQLite.
    pub port: u16,
    /// The container. Empty for SQLite.
    id: String,
}

/// Which Quarry a container belongs to: another user of this computer, or a
/// copy with settings of its own, has its own ones.
fn home() -> String {
    crate::store::config_dir().to_string_lossy().into_owned()
}

/// The testing databases this Quarry made with Docker.
async fn containers() -> Result<Vec<Found>> {
    let format = format!("{{{{.ID}}}}\t{{{{.State}}}}\t{{{{.Names}}}}\t{{{{.Label \"{LABEL_KIND}\"}}}}\t{{{{.Label \"{LABEL_PORT}\"}}}}");
    let filter = format!("label={LABEL_HOME}={}", home());
    let list = docker(&["ps", "--all", "--no-trunc", "--filter", &filter, "--filter", &format!("label={LABEL_KIND}"), "--format", &format]).await?;
    Ok(list.lines().filter_map(found).collect())
}

fn found(line: &str) -> Option<Found> {
    let mut parts = line.split('\t');
    let (id, state, names, kind, port) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let state = match state {
        _ if names.starts_with(UNFINISHED) => State::Unfinished,
        "running" => State::Running,
        _ => State::Stopped,
    };
    let kind = DriverKind::ALL.into_iter().find(|k| slug(*k) == kind)?;
    Some(Found { kind, state, port: port.parse().ok()?, id: id.to_string() })
}

fn sqlite() -> Option<Found> {
    file().is_file().then(|| Found { kind: DriverKind::Sqlite, state: State::Running, port: 0, id: String::new() })
}

async fn find(kind: DriverKind) -> Result<Option<Found>> {
    if kind.is_file_based() {
        return Ok(sqlite());
    }
    Ok(containers().await?.into_iter().filter(|f| f.kind == kind).min_by_key(|f| f.state == State::Unfinished))
}

/// What there is, for the screen that lists them.
pub struct Overview {
    /// Why Docker cannot be used now.
    pub docker: Result<(), String>,
    pub found: Vec<Found>,
    /// Engines whose image is on this computer already.
    pub downloaded: Vec<DriverKind>,
}

pub async fn overview() -> Overview {
    let mut found: Vec<Found> = sqlite().into_iter().collect();
    let mut downloaded = vec![];
    let docker = async {
        check_docker().await?;
        found.extend(containers().await?);
        let images = docker(&["image", "ls", "--format", "{{.Repository}}:{{.Tag}}"]).await?;
        downloaded = RECIPES.iter().filter(|r| images.lines().any(|i| i == r.image || i.ends_with(&format!("/{}", r.image)))).map(|r| r.kind).collect();
        anyhow::Ok(())
    }
    .await
    .map_err(|e| format!("{e:#}"));
    Overview { docker, found, downloaded }
}

// ---- ports ----------------------------------------------------------------------------

/// Whether nothing on this computer uses `port`.
fn is_free(port: u16) -> bool {
    let here = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    // Some systems let two programs have the same port, one on every address
    // and one on 127.0.0.1, so see whether somebody answers as well.
    TcpListener::bind(here).is_ok() && TcpStream::connect_timeout(&here, Duration::from_millis(200)).is_err()
}

/// The first free port from `wanted` up, leaving out `reserved`.
fn free_port(wanted: u16, reserved: &[u16]) -> Option<u16> {
    (wanted..wanted.saturating_add(500)).find(|p| !reserved.contains(p) && is_free(*p))
}

/// What opening a testing database takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// It is there and runs.
    Open { port: u16 },
    /// It is there, and only has to be started.
    Start { port: u16 },
    /// It has to be made. `taken` is its usual port, when something else has
    /// that; the user is asked before `port` is used in its place.
    Make { port: u16, taken: Option<Taken> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub port: u16,
    /// The testing database that has it, if it is one.
    pub by: Option<DriverKind>,
    /// It was made before on this port, and has to be made again to get another.
    pub again: bool,
}

pub async fn plan(kind: DriverKind) -> Result<Plan> {
    let Some(recipe) = recipe(kind) else {
        return Ok(if sqlite().is_some() { Plan::Open { port: 0 } } else { Plan::Make { port: 0, taken: None } });
    };
    check_docker().await?;
    let all = containers().await?;
    let mine = all.iter().find(|f| f.kind == kind && f.state != State::Unfinished);
    let others: Vec<&Found> = all.iter().filter(|f| f.kind != kind && f.state != State::Unfinished).collect();
    let reserved: Vec<u16> = others.iter().map(|f| f.port).collect();
    let wanted = match mine {
        Some(f) if f.state == State::Running => return Ok(Plan::Open { port: f.port }),
        Some(f) if is_free(f.port) => return Ok(Plan::Start { port: f.port }),
        Some(f) => f.port,
        None => recipe.port,
    };
    let port = free_port(wanted, &reserved).with_context(|| format!("Port {wanted} is taken, and so are the 500 after it."))?;
    let by = others.iter().find(|f| f.port == wanted).map(|f| f.kind);
    Ok(Plan::Make { port, taken: (port != wanted).then_some(Taken { port: wanted, by, again: mine.is_some() }) })
}

// ---- making one -----------------------------------------------------------------------

/// How far it is, for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Parts of the image that are here, of all.
    Downloading { done: usize, of: usize },
    Starting,
    Filling,
}

/// Carries out a plan and returns what to connect with. The caller asked the
/// user about a port in the plan that is not the usual one, and passes
/// `licensed` only when the user accepted the image's license.
pub async fn open(kind: DriverKind, plan: &Plan, licensed: bool, tell: &(dyn Fn(Progress) + Send + Sync)) -> Result<ConnectionConfig> {
    match plan {
        Plan::Open { port } => Ok(connection(kind, *port)),
        Plan::Start { port } => {
            tell(Progress::Starting);
            let f = find(kind).await?.with_context(|| format!("The {} testing database is gone.", kind.label()))?;
            docker(&["start", &f.id]).await?;
            let config = connection(kind, *port);
            wait_for(&config, &f.id).await?;
            Ok(config)
        }
        Plan::Make { .. } if kind.is_file_based() => {
            tell(Progress::Filling);
            make_file().await?;
            Ok(connection(kind, 0))
        }
        Plan::Make { port, .. } => {
            let recipe = recipe(kind).context("there is no image for it")?;
            if recipe.license.is_some() && !licensed {
                bail!("Accept the license terms first.");
            }
            pull(recipe, tell).await?;
            // The one that cannot have its port any more, and any unfinished one.
            remove_containers(kind, |_| true).await?;
            let made = make(recipe, *port, tell).await;
            if made.is_err() {
                let _ = discard(kind).await;
            }
            made
        }
    }
}

async fn make_file() -> Result<()> {
    let (path, fresh) = (file(), file().with_extension("new"));
    std::fs::create_dir_all(path.parent().context("no folder")?)?;
    let _ = std::fs::remove_file(&fresh);
    let session = Session::connect(ConnectionConfig { file_path: fresh.to_string_lossy().into_owned(), ..connection(DriverKind::Sqlite, 0) }).await?;
    fill(&session).await?;
    drop(session);
    std::fs::rename(&fresh, &path)?;
    Ok(())
}

/// Downloads the image, unless it is here.
async fn pull(recipe: &Recipe, tell: &(dyn Fn(Progress) + Send + Sync)) -> Result<()> {
    if docker(&["image", "inspect", "--format", "{{.Id}}", recipe.image]).await.is_ok() {
        return Ok(());
    }
    tell(Progress::Downloading { done: 0, of: 0 });
    let mut args = vec!["pull"];
    args.extend(platform(recipe.kind));
    args.push(recipe.image);
    let mut child = command(&args)?.spawn()?;
    let mut stderr = child.stderr.take().context("no output")?;
    let errors = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });
    let mut lines = BufReader::new(child.stdout.take().context("no output")?).lines();
    let (mut parts, mut done) = (0, 0);
    while let Some(line) = lines.next_line().await? {
        parts += usize::from(line.ends_with(": Pulling fs layer"));
        done += usize::from(line.ends_with(": Pull complete") || line.ends_with(": Already exists"));
        tell(Progress::Downloading { done: done.min(parts), of: parts });
    }
    if !child.wait().await?.success() {
        bail!(explain(&errors.await.unwrap_or_default()));
    }
    Ok(())
}

/// SQL Server comes for one kind of processor only.
fn platform(kind: DriverKind) -> Option<&'static str> {
    (kind == DriverKind::SqlServer).then_some("--platform=linux/amd64")
}

/// The arguments of `docker run`.
fn run_args(recipe: &Recipe, name: &str, port: u16, secret: &str) -> Vec<String> {
    let mut args: Vec<String> = ["run", "--detach", "--name", name].map(String::from).into();
    args.extend(platform(recipe.kind).map(String::from));
    // Without the address, Docker would publish it to the whole network.
    args.extend(["--publish".into(), format!("127.0.0.1:{port}:{}", recipe.port)]);
    for (label, value) in [(LABEL_KIND, slug(recipe.kind)), (LABEL_HOME, home()), (LABEL_PORT, port.to_string())] {
        args.extend(["--label".into(), format!("{label}={value}")]);
    }
    for (key, value) in recipe.env {
        args.extend(["--env".into(), format!("{key}={value}")]);
    }
    if recipe.kind == DriverKind::SqlServer {
        // Only reached when the user accepted the terms.
        args.extend(["--env".into(), "ACCEPT_EULA=Y".into(), "--env".into(), format!("MSSQL_SA_PASSWORD={secret}")]);
    }
    args.push(recipe.image.into());
    args.extend(recipe.args.iter().map(|a| a.to_string()));
    args
}

async fn make(recipe: &Recipe, port: u16, tell: &(dyn Fn(Progress) + Send + Sync)) -> Result<ConnectionConfig> {
    tell(Progress::Starting);
    let kind = recipe.kind;
    let unique = uuid::Uuid::new_v4().simple().to_string();
    // Long, with every kind of character SQL Server asks for.
    let secret = format!("Qy-{unique}");
    let args = run_args(recipe, &format!("{UNFINISHED}{}", &unique[..8]), port, &secret);
    let id = docker(&args.iter().map(String::as_str).collect::<Vec<_>>()).await?;
    let config = connection(kind, port);
    sign_in_as_root(&config, &id, &secret).await?;
    let session = wait_for(&config, &id).await?;
    tell(Progress::Filling);
    fill(&session).await?;
    // Another program's container may have the name.
    let name = connection_id(kind);
    for n in 1..10 {
        let name = if n == 1 { name.clone() } else { format!("{name}-{n}") };
        if docker(&["rename", &id, &name]).await.is_ok() {
            return Ok(config);
        }
    }
    bail!("Docker could not name the new database. Remove the containers called {name} and try again.")
}

/// Makes `root` with the password `root` where the image cannot.
async fn sign_in_as_root(config: &ConnectionConfig, id: &str, secret: &str) -> Result<()> {
    match config.driver {
        DriverKind::SqlServer => {
            let sa = ConnectionConfig { user: "sa".into(), password: Some(secret.into()), database: String::new(), ..config.clone() };
            let s = wait_for(&sa, id).await?;
            s.set_read_only(false).await?;
            for sql in [
                format!("CREATE DATABASE {DATABASE}"),
                format!("CREATE LOGIN {LOGIN} WITH PASSWORD = '{LOGIN}', CHECK_POLICY = OFF, DEFAULT_DATABASE = {DATABASE}"),
                format!("ALTER SERVER ROLE sysadmin ADD MEMBER {LOGIN}"),
            ] {
                s.driver().execute(&sql).await?;
            }
        }
        DriverKind::TiDb => {
            let open = ConnectionConfig { password: None, database: String::new(), ..config.clone() };
            let s = wait_for(&open, id).await?;
            s.set_read_only(false).await?;
            for sql in [format!("CREATE DATABASE {DATABASE}"), format!("ALTER USER '{LOGIN}'@'%' IDENTIFIED BY '{LOGIN}'")] {
                s.driver().execute(&sql).await?;
            }
        }
        // It has a root of its own, who can sign in with a password once one is set.
        DriverKind::CockroachDb => {
            let sql = format!("ALTER USER {LOGIN} WITH PASSWORD '{LOGIN}'");
            let started = Instant::now();
            while let Err(e) = docker(&["exec", id, "./cockroach", "sql", "--certs-dir=certs", "--host=127.0.0.1", "--execute", &sql]).await {
                still_there(id, &e, started).await?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Connects as soon as the server answers.
async fn wait_for(config: &ConnectionConfig, id: &str) -> Result<Arc<Session>> {
    let started = Instant::now();
    loop {
        let e = match tokio::time::timeout(Duration::from_secs(20), Session::connect(config.clone())).await {
            Ok(Ok(session)) => return Ok(session),
            Ok(Err(e)) => e,
            Err(_) => anyhow::anyhow!("no answer"),
        };
        still_there(id, &e, started).await?;
    }
}

/// Waits a moment before the next try. An error when there is no point in one.
async fn still_there(id: &str, last: &anyhow::Error, started: Instant) -> Result<()> {
    let running = docker(&["inspect", "--format", "{{.State.Running}}", id]).await? == "true";
    if running && started.elapsed() < PATIENCE {
        tokio::time::sleep(Duration::from_secs(1)).await;
        return Ok(());
    }
    let logs = match command(&["logs", "--tail", "12", id])?.output().await {
        Ok(o) => last_lines(&format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), 6),
        Err(_) => String::new(),
    };
    if running {
        bail!("The database did not answer within {} minutes ({last:#}). Its last words:\n{logs}", PATIENCE.as_secs() / 60);
    }
    bail!("The database stopped by itself. Often Docker has too little memory or disk space left. Its last words:\n{logs}")
}

/// Puts the tables in, past the history that is kept of the user's own queries.
async fn fill(session: &Session) -> Result<()> {
    session.set_read_only(false).await?;
    let script = data::seed(session.kind(), chrono::Local::now().date_naive());
    let driver = session.driver();
    for s in crate::sql::split_for(session.kind(), &script) {
        driver.execute(&s.text).await.with_context(|| format!("could not fill it: {}", s.text.chars().take(80).collect::<String>()))?;
    }
    Ok(())
}

// ---- stopping and removing -------------------------------------------------------------

pub async fn stop(kind: DriverKind) -> Result<()> {
    for f in containers().await?.into_iter().filter(|f| f.kind == kind) {
        docker(&["stop", &f.id]).await?;
    }
    Ok(())
}

/// Removes the database with everything in it. The downloaded image stays.
pub async fn remove(kind: DriverKind) -> Result<()> {
    if kind.is_file_based() {
        for end in ["db", "db-wal", "db-shm", "db-journal", "new"] {
            match std::fs::remove_file(file().with_extension(end)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).context("could not remove the file"),
                _ => {}
            }
        }
        return Ok(());
    }
    if !has_docker() {
        // Docker is gone, and its containers with it.
        return Ok(());
    }
    remove_containers(kind, |_| true).await
}

/// Cleans up after making one was stopped or failed.
pub async fn discard(kind: DriverKind) -> Result<()> {
    if kind.is_file_based() {
        return Ok(());
    }
    remove_containers(kind, |f| f.state == State::Unfinished).await
}

/// `containers` lists only what this Quarry made, and it is asked anew each time.
async fn remove_containers(kind: DriverKind, which: impl Fn(&Found) -> bool) -> Result<()> {
    for f in containers().await?.into_iter().filter(|f| f.kind == kind && which(f)) {
        // With the unnamed volumes that came with it, and no others.
        docker(&["rm", "--force", "--volumes", &f.id]).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_can_be_tried() {
        for kind in DriverKind::ALL {
            assert_eq!(recipe(kind).is_none(), kind == DriverKind::Sqlite, "{kind:?}");
            assert_eq!(kind_of(&connection_id(kind)), Some(kind));
            let c = connection(kind, 5000);
            assert_eq!((c.host.as_str(), c.tag), ("127.0.0.1", ConnTag::Testing));
        }
        assert_eq!(kind_of("quarry-testing-nothing"), None);
        assert_eq!(kind_of(&ConnectionConfig::default().id), None);
    }

    #[test]
    fn containers_are_published_on_this_computer_only() {
        for r in &RECIPES {
            let args = run_args(r, "n", 6000, "s");
            let published: Vec<&String> = args.iter().zip(args.iter().skip(1)).filter(|(a, _)| *a == "--publish" || *a == "-p").map(|(_, b)| b).collect();
            assert_eq!(published, [&format!("127.0.0.1:6000:{}", r.port)]);
            assert!(!args.iter().any(|a| a == "-P" || a == "--publish-all" || a.starts_with("--network") || a.starts_with("--net")));
            assert_eq!(args.iter().any(|a| a.contains("EULA")), r.license.is_some());
            assert!(args.contains(&format!("{LABEL_KIND}={}", slug(r.kind))));
        }
    }

    #[tokio::test]
    async fn a_license_is_never_accepted_for_the_user() {
        let plan = Plan::Make { port: 1433, taken: None };
        let e = open(DriverKind::SqlServer, &plan, false, &|_| {}).await.unwrap_err();
        assert_eq!(e.to_string(), "Accept the license terms first.");
    }

    #[test]
    fn a_taken_port_gives_the_next_free_one() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port().min(65000);
        if port != taken.local_addr().unwrap().port() {
            return;
        }
        assert!(!is_free(port));
        let next = free_port(port, &[port + 1]).unwrap();
        assert!(next > port + 1);
    }

    #[test]
    fn reads_what_docker_prints() {
        let f = found("abc\trunning\tquarry-testing-mysql\tmysql\t3307").unwrap();
        assert_eq!((f.kind, f.state, f.port), (DriverKind::MySql, State::Running, 3307));
        assert_eq!(found("abc\texited\tx\tredis\t6379").unwrap().state, State::Stopped);
        assert_eq!(found("abc\trunning\tquarry-unfinished-1\tredis\t6379").unwrap().state, State::Unfinished);
        assert!(found("abc\trunning\tsomething\t\t").is_none(), "not one of ours");
        assert!(is_local("unix:///var/run/docker.sock") && is_local("npipe:////./pipe/docker_engine") && is_local("tcp://localhost:2375"));
        assert!(!is_local("ssh://me@server") && !is_local("tcp://10.0.0.5:2376") && !is_local("tcp://localhost.example.com:1"));
        assert!(explain("Cannot connect to the Docker daemon at unix:///x. Is the docker daemon running?").contains("not running"));
        assert!(explain("failed to connect to the docker API at unix:///var/run/docker.sock").contains("not running"));
        assert!(explain("docker: Error: driver failed: Bind for 127.0.0.1:5432 failed: port is already allocated").contains("took that port"));
    }

    #[tokio::test]
    async fn sqlite_without_docker() {
        let dir = std::env::temp_dir().join(format!("quarry-testing-{}", uuid::Uuid::new_v4()));
        let mut c = connection(DriverKind::Sqlite, 0);
        std::fs::create_dir_all(&dir).unwrap();
        c.file_path = dir.join("shop.db").to_string_lossy().into_owned();
        let s = Session::connect(c).await.unwrap();
        fill(&s).await.unwrap();
        s.set_read_only(true).await.unwrap();
        for o in s.run_script(&script(DriverKind::Sqlite), None).await {
            match o.outcome {
                crate::Outcome::Result(r) => assert!(!r.rows.is_empty(), "{}", o.source),
                crate::Outcome::Error(e) => panic!("{}: {e}", o.source),
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
