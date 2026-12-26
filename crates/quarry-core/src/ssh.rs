//! "Over SSH": a local port forwarded through an SSH server to the database.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use russh::MethodKind;
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{self, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;

use crate::ssh_config::{self, HostSettings};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshConfig {
    /// A server, or a name from `~/.ssh/config`.
    pub host: String,
    /// 0 means what the config says, or 22.
    pub port: u16,
    /// Empty means what the config says, or this computer's user.
    pub user: String,
    /// Kept in the OS keychain.
    #[serde(skip_serializing)]
    pub password: Option<String>,
    /// Private key file. Without one, or a password: the keys `ssh` would use.
    pub key_path: String,
    /// Kept in the OS keychain.
    #[serde(skip_serializing)]
    pub key_passphrase: Option<String>,
}

/// Our own trust-on-first-use host key file; `~/.ssh/known_hosts` is only read.
fn quarry_known_hosts() -> PathBuf {
    crate::store::config_dir().join("known_hosts")
}

fn user_known_hosts() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts"))
}

struct HostCheck {
    host: String,
    port: u16,
}

impl client::Handler for HostCheck {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let (host, port) = (self.host.as_str(), self.port);
        if let Some(path) = user_known_hosts().filter(|p| p.exists()) {
            match keys::check_known_hosts_path(host, port, key, &path) {
                Ok(true) => return Ok(true),
                Err(keys::Error::KeyChanged { .. }) => return Ok(false),
                _ => {}
            }
        }
        let ours = quarry_known_hosts();
        match keys::check_known_hosts_path(host, port, key, &ours) {
            Ok(true) => Ok(true),
            // A different key than the one seen before: possible man in the middle.
            Err(keys::Error::KeyChanged { .. }) => Ok(false),
            _ => {
                let _ = keys::known_hosts::learn_known_hosts_path(host, port, key, &ours);
                Ok(true)
            }
        }
    }
}

/// Open while held; dropping it closes the forward.
pub struct Tunnel {
    pub local_port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(path),
    }
}

type Handle = client::Handle<HostCheck>;
type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// A server to sign in to, with what `~/.ssh/config` adds to the form.
struct Hop {
    ssh: SshConfig,
    host: String,
    port: u16,
    user: String,
    more: HostSettings,
}

impl Hop {
    fn new(ssh: &SshConfig) -> Self {
        let more = ssh_config::lookup(&ssh.host);
        let some = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let me = || std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
        Hop {
            host: more.host_name.clone().unwrap_or_else(|| ssh.host.clone()),
            port: if ssh.port == 0 { more.port.unwrap_or(22) } else { ssh.port },
            user: some(&ssh.user).or_else(|| more.user.clone()).unwrap_or_else(me),
            more,
            ssh: ssh.clone(),
        }
    }

    /// `[user@]host[:port]`, as ProxyJump writes it.
    fn parse(text: &str) -> Self {
        let text = text.trim().trim_start_matches("ssh://");
        let (user, rest) = text.rsplit_once('@').unwrap_or(("", text));
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, p.parse().unwrap_or(0)),
            _ => (rest, 0),
        };
        Hop::new(&SshConfig { host: host.trim_matches(['[', ']']).into(), port, user: user.into(), ..Default::default() })
    }

    /// The servers on the way there, first to last, itself the last.
    fn path(self, depth: usize) -> Result<Vec<Hop>> {
        if depth > 8 {
            bail!("the ProxyJump of {} in ~/.ssh/config goes round in circles", self.host);
        }
        let mut path = vec![];
        for (i, jump) in self.more.proxy_jump.iter().flat_map(|j| j.split(',')).enumerate() {
            let hop = Hop::parse(jump);
            // Only the first of a list has a way of its own.
            if i == 0 { path.extend(hop.path(depth + 1)?) } else { path.push(hop) }
        }
        path.push(self);
        Ok(path)
    }
}

/// A signed-in connection, with those it goes through.
struct Link {
    handle: Handle,
    _through: Vec<Handle>,
}

async fn log_in(ssh: &SshConfig) -> Result<Link> {
    let mut through: Vec<Handle> = vec![];
    for hop in Hop::new(ssh).path(0)? {
        let config = Arc::new(client::Config {
            inactivity_timeout: None,
            keepalive_interval: Some(Duration::from_secs(30)),
            ..Default::default()
        });
        let (host, port) = (hop.host.as_str(), hop.port);
        let check = HostCheck { host: host.into(), port };
        let connect = async {
            match (through.last(), &hop.more.proxy_command) {
                (Some(before), _) => {
                    let channel = before.channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0).await?;
                    client::connect_stream(config, channel.into_stream(), check).await
                }
                (None, Some(command)) => client::connect_stream(config, proxy(command, &hop)?, check).await,
                (None, None) => client::connect(config, (host, port), check).await,
            }
        };
        let mut handle = tokio::time::timeout(Duration::from_secs(15), connect)
            .await
            .with_context(|| format!("the SSH connection to {host}:{port} timed out"))?
            .with_context(|| format!("could not connect to SSH server {host}:{port} (or its host key changed)"))?;
        sign_in(&mut handle, &hop).await?;
        through.push(handle);
    }
    let handle = through.pop().context("no SSH server")?;
    Ok(Link { handle, _through: through })
}

/// Runs a ProxyCommand from the user's own ssh config, and speaks through it.
fn proxy(command: &str, hop: &Hop) -> std::io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
    let safe = |s: &str| s.chars().all(|c| c.is_alphanumeric() || "-_.:[]@%\\".contains(c)) && !s.starts_with('-');
    if !safe(&hop.host) || !safe(&hop.user) || !safe(&hop.ssh.host) {
        return Err(std::io::Error::other("the server's name cannot be used in a ProxyCommand"));
    }
    let command = command.replace("%%", "\0").replace("%h", &hop.host).replace("%n", &hop.ssh.host).replace("%p", &hop.port.to_string()).replace("%r", &hop.user).replace('\0', "%");
    let mut shell = if cfg!(windows) { tokio::process::Command::new("cmd") } else { tokio::process::Command::new("sh") };
    #[cfg(windows)]
    shell.creation_flags(0x0800_0000); // no console window
    let mut child = shell
        .arg(if cfg!(windows) { "/C" } else { "-c" })
        .arg(command)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let (Some(out), Some(input)) = (child.stdout.take(), child.stdin.take()) else { return Err(std::io::Error::other("no pipes")) };
    // It ends when its input does.
    tokio::spawn(async move { child.wait().await });
    Ok(tokio::io::join(out, input))
}

async fn agent() -> Option<Agent> {
    #[cfg(unix)]
    return Some(AgentClient::connect_env().await.ok()?.dynamic());
    #[cfg(windows)]
    {
        if let Ok(a) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            return Some(a.dynamic());
        }
        return Some(AgentClient::connect_pageant().await.ok()?.dynamic());
    }
    #[allow(unreachable_code)]
    None
}

/// Signs in with what the form has: a key, or a password. With neither, as
/// `ssh` does in a terminal: the keys of the config, of the agent, and the
/// usual files.
async fn sign_in(handle: &mut Handle, hop: &Hop) -> Result<()> {
    let ssh = &hop.ssh;
    let password = ssh.password.as_deref().filter(|p| !p.is_empty());
    let mut notes: Vec<String> = vec![];
    if !ssh.key_path.trim().is_empty() {
        if try_key(handle, hop, ssh.key_path.trim(), &mut None, &mut notes, true).await? {
            return Ok(());
        }
    } else if password.is_none() {
        let mut agent = agent().await;
        let mut known = vec![];
        if let Some(a) = &mut agent {
            known = a.request_identities().await.unwrap_or_default();
        }
        let mut held = agent.map(|a| (a, known));
        let usual = ["~/.ssh/id_ed25519", "~/.ssh/id_ecdsa", "~/.ssh/id_rsa"].map(String::from);
        let mut files = hop.more.identity_files.clone();
        if files.is_empty() {
            files.extend(usual);
        }
        files.retain(|f| expand_home(f).exists() || expand_home(&format!("{f}.pub")).exists());
        for f in &files {
            if try_key(handle, hop, f, &mut held, &mut notes, false).await? {
                return Ok(());
            }
        }
        if let Some((agent, keys)) = held.as_mut().filter(|_| !hop.more.identities_only) {
            for id in keys.iter() {
                if ask_agent(handle, &hop.user, agent, id).await? {
                    return Ok(());
                }
            }
            if !keys.is_empty() {
                notes.push(format!("the SSH agent's {} did not fit", if keys.len() == 1 { "key".into() } else { format!("{} keys", keys.len()) }));
            }
        }
        if notes.is_empty() {
            notes.push("no key was found, and no password is set".into());
        }
    }
    if let Some(password) = password {
        if with_password(handle, &hop.user, password).await? {
            return Ok(());
        }
    }
    let notes = if notes.is_empty() { String::new() } else { format!(": {}", notes.join("; ")) };
    bail!("SSH authentication failed for {}@{}{notes}", hop.user, hop.host)
}

/// One key file. The agent signs for it where the agent has it, so a key with
/// a passphrase works without asking for that.
async fn try_key(handle: &mut Handle, hop: &Hop, path: &str, held: &mut Option<(Agent, Vec<AgentIdentity>)>, notes: &mut Vec<String>, must: bool) -> Result<bool> {
    let file = expand_home(&path.replace("%d", &dirs::home_dir().unwrap_or_default().to_string_lossy()).replace("%u", &hop.user).replace("%r", &hop.user).replace("%h", &hop.host));
    let public = keys::load_public_key(file.with_file_name(format!("{}.pub", file.file_name().unwrap_or_default().to_string_lossy()))).ok();
    if let (Some(public), Some((agent, keys))) = (&public, held) {
        if let Some(i) = keys.iter().position(|k| matches!(k, AgentIdentity::PublicKey { key, .. } if key.key_data() == public.key_data())) {
            // It is not worth a second try.
            let id = keys.remove(i);
            return ask_agent(handle, &hop.user, agent, &id).await;
        }
    }
    let key = match keys::load_secret_key(&file, hop.ssh.key_passphrase.as_deref().filter(|p| !p.is_empty())) {
        Ok(k) => k,
        Err(e) if must => return Err(e).with_context(|| format!("could not load SSH key {path}")),
        Err(keys::Error::KeyIsEncrypted) => {
            notes.push(format!("{path} needs its passphrase"));
            return Ok(false);
        }
        Err(e) => {
            notes.push(format!("{path}: {e}"));
            return Ok(false);
        }
    };
    let hash = handle.best_supported_rsa_hash().await?.flatten();
    let ok = handle.authenticate_publickey(&hop.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await?.success();
    if !ok {
        notes.push(format!("{path} was not accepted"));
    }
    Ok(ok)
}

async fn ask_agent(handle: &mut Handle, user: &str, agent: &mut Agent, id: &AgentIdentity) -> Result<bool> {
    let hash = handle.best_supported_rsa_hash().await?.flatten();
    let r = match id {
        AgentIdentity::PublicKey { key, .. } => handle.authenticate_publickey_with(user, key.clone(), hash, agent).await,
        AgentIdentity::Certificate { certificate, .. } => handle.authenticate_certificate_with(user, certificate.clone(), hash, agent).await,
    };
    // An agent that will not sign with one key may with the next.
    if handle.is_closed() {
        bail!("the SSH server closed the connection, perhaps after too many keys. Name one key in the connection, or with IdentityFile and IdentitiesOnly in ~/.ssh/config");
    }
    Ok(r.is_ok_and(|r| r.success()))
}

/// A password, also where the server asks for it as a question.
async fn with_password(handle: &mut Handle, user: &str, password: &str) -> Result<bool> {
    let remaining = match handle.authenticate_password(user, password).await? {
        AuthResult::Success => return Ok(true),
        AuthResult::Failure { remaining_methods, .. } => remaining_methods,
    };
    if !remaining.contains(&MethodKind::KeyboardInteractive) {
        return Ok(false);
    }
    let mut r = handle.authenticate_keyboard_interactive_start(user, None).await?;
    for _ in 0..4 {
        r = match r {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                if prompts.iter().any(|p| p.echo) || prompts.len() > 1 {
                    bail!("the SSH server asks for more than a password: {}", prompts.iter().map(|p| p.prompt.trim()).collect::<Vec<_>>().join(", "));
                }
                handle.authenticate_keyboard_interactive_respond(prompts.iter().map(|_| password.to_string()).collect()).await?
            }
        };
    }
    Ok(false)
}

/// Connects to the SSH server and forwards `127.0.0.1:<local_port>` to
/// `remote_host:remote_port` as seen from that server. A connection that was
/// lost, as when the computer slept, is made again for the next one who asks.
pub async fn open(ssh: &SshConfig, remote_host: &str, remote_port: u16) -> Result<Tunnel> {
    let link = log_in(ssh).await?;
    // Probe once so a refused forward is reported here, not as a dropped connection.
    link.handle
        .channel_open_direct_tcpip(remote_host, remote_port as u32, "127.0.0.1", 0)
        .await
        .with_context(|| format!("the SSH server refused to forward to {remote_host}:{remote_port}"))?
        .close()
        .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let local_port = listener.local_addr()?.port();
    let link = Arc::new(tokio::sync::Mutex::new(link));
    let (ssh, remote_host) = (ssh.clone(), remote_host.to_string());
    let task = tokio::spawn(async move {
        while let Ok((mut socket, peer)) = listener.accept().await {
            let (link, ssh, host) = (link.clone(), ssh.clone(), remote_host.clone());
            tokio::spawn(async move {
                let Ok(channel) = channel(&link, &ssh, &host, remote_port, peer).await else { return };
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
            });
        }
    });
    Ok(Tunnel { local_port, task })
}

async fn channel(link: &tokio::sync::Mutex<Link>, ssh: &SshConfig, host: &str, port: u16, peer: SocketAddr) -> Result<russh::Channel<client::Msg>> {
    let mut link = link.lock().await;
    match ask(&link, host, port, peer).await {
        Ok(Ok(c)) => Ok(c),
        // The server answers, and says no.
        Ok(Err(e @ russh::Error::ChannelOpenFailure(_))) => Err(e.into()),
        _ => {
            *link = log_in(ssh).await?;
            Ok(ask(&link, host, port, peer).await??)
        }
    }
}

async fn ask(link: &Link, host: &str, port: u16, peer: SocketAddr) -> Result<Result<russh::Channel<client::Msg>, russh::Error>, tokio::time::error::Elapsed> {
    let open = link.handle.channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32);
    tokio::time::timeout(Duration::from_secs(10), open).await
}

/// `'it'\''s'`, with a `~/` in front left for the shell to fill in.
fn shell_path(path: &str) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    match path.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", quote(rest)),
        None => quote(path),
    }
}

/// Runs a command on the server and writes what it prints to `out`.
async fn run(link: &Link, command: &str, mut out: impl std::io::Write) -> Result<()> {
    let mut channel = link.handle.channel_open_session().await.context("the SSH server allows no commands")?;
    channel.exec(true, command).await?;
    let (mut said, mut status) = (vec![], None);
    while let Some(m) = tokio::time::timeout(Duration::from_secs(60), channel.wait()).await.context("the SSH server stopped answering")? {
        match m {
            russh::ChannelMsg::Data { data } => out.write_all(&data)?,
            russh::ChannelMsg::ExtendedData { data, .. } if said.len() < 2000 => said.extend_from_slice(&data),
            russh::ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            _ => {}
        }
    }
    if status != Some(0) {
        let said = String::from_utf8_lossy(&said).trim().to_string();
        bail!("{}", if said.is_empty() { "the copy broke off".into() } else { said });
    }
    out.flush()?;
    Ok(())
}

/// A copy of a SQLite file that is on the server, taken by reading it alone.
/// Changes that wait in the file beside it (`-wal`) come along. A program that
/// writes meanwhile could leave the two halves of different times, so the
/// copy is taken again until the files stayed the same all the while.
pub async fn fetch_sqlite(ssh: &SshConfig, path: &str, to: &std::path::Path) -> Result<()> {
    let link = log_in(ssh).await?;
    let (file, wal) = (shell_path(path), shell_path(&format!("{path}-wal")));
    // Size and time, as Linux or as macOS and BSD say it.
    let state = format!("for f in {file} {wal}; do stat -c '%s %y' \"$f\" 2>/dev/null || stat -f '%z %Fm' \"$f\" 2>/dev/null || echo none; done");
    let look = async || {
        let mut s = vec![];
        run(&link, &state, &mut s).await?;
        anyhow::Ok(String::from_utf8_lossy(&s).into_owned())
    };
    let beside = to.with_file_name(format!("{}-wal", to.file_name().unwrap_or_default().to_string_lossy()));
    for _ in 0..5 {
        let before = look().await?;
        run(&link, &format!("cat < {file}"), std::io::BufWriter::new(std::fs::File::create(to)?)).await?;
        let _ = std::fs::remove_file(&beside);
        if before.lines().nth(1).is_some_and(|l| l != "none" && !l.starts_with("0 ")) {
            run(&link, &format!("cat < {wal}"), std::io::BufWriter::new(std::fs::File::create(&beside)?)).await?;
        }
        if look().await? == before {
            return Ok(());
        }
    }
    bail!("{path} is being written to all the time, so no copy of one moment could be made")
}

/// A SQLite file on another computer, copied to a folder that goes away with this.
pub struct RemoteFile {
    ssh: SshConfig,
    path: String,
    dir: PathBuf,
    /// Held as long as this runs, so that no other Quarry takes the folder for a left one.
    _lock: std::fs::File,
    copies: std::sync::atomic::AtomicUsize,
}

const COPIES: &str = "quarry-copy-";
static OPEN: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(vec![]);

/// Removes the copies that are open here, before the app ends.
pub fn remove_copies() {
    for dir in OPEN.lock().unwrap().drain(..) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Removes copies that were left by a Quarry that did not end as it should.
pub fn remove_left_copies() {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(COPIES) {
            let left = std::fs::File::open(e.path().join("lock")).is_ok_and(|f| f.try_lock().is_ok());
            if left {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

impl RemoteFile {
    pub fn new(ssh: &SshConfig, path: &str) -> Result<Self> {
        remove_left_copies();
        let dir = std::env::temp_dir().join(format!("{COPIES}{}", uuid::Uuid::new_v4()));
        let mut make = std::fs::DirBuilder::new();
        // It is someone's database: for its owner only.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&dir)?;
        let lock = std::fs::File::create(dir.join("lock"))?;
        lock.lock()?;
        OPEN.lock().unwrap().push(dir.clone());
        Ok(Self { ssh: ssh.clone(), path: path.trim().into(), dir, _lock: lock, copies: Default::default() })
    }

    /// Takes a new copy, and says where it is. An older one may still be open.
    pub async fn fetch(&self) -> Result<PathBuf> {
        let n = self.copies.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let to = self.dir.join(format!("{n}.db"));
        let r = fetch_sqlite(&self.ssh, &self.path, &to).await;
        r.with_context(|| format!("could not copy {} from {}", self.path, self.ssh.host))?;
        for old in 0..n {
            for end in ["db", "db-wal", "db-shm"] {
                let _ = std::fs::remove_file(self.dir.join(format!("{old}.{end}")));
            }
        }
        Ok(to)
    }
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        OPEN.lock().unwrap().retain(|d| *d != self.dir);
    }
}
