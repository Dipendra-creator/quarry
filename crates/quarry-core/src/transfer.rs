//! Moving connections to another computer in one locked file. The file is a
//! standard age file (https://age-encryption.org) locked with a passphrase,
//! so nothing in it can be read without the passphrase, and any age tool can
//! open it with the passphrase.

use std::path::Path;

use age::secrecy::SecretString;
use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::model::{ConnectionConfig, ConnectionGroup};
use crate::store::ConnectionStore;

pub const EXTENSION: &str = "quarry-connections";
pub const MIN_PASSPHRASE: usize = 8;
/// scrypt cost, 2^18: about a second to try one passphrase.
const WORK_FACTOR: u8 = 18;
/// The most a file may ask of this computer.
const MAX_WORK_FACTOR: u8 = 20;
const FORMAT: &str = "quarry-connections";

/// Secrets of a connection, which the connections file itself never holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Secrets {
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ssh_password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ssh_key_passphrase: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    config: ConnectionConfig,
    #[serde(default)]
    secrets: Secrets,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    format: String,
    version: u32,
    groups: Vec<ConnectionGroup>,
    connections: Vec<Entry>,
}

/// What an import did, by connection name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub added: Vec<String>,
    /// Already on this computer, so left as they are.
    pub skipped: Vec<String>,
    /// Added, but the file had no password for them.
    pub without_password: Vec<String>,
    /// SSH key files these need: the keys themselves are never in the file.
    pub key_files: Vec<String>,
    /// SQLite files these point to, which must be copied separately.
    pub database_files: Vec<String>,
}

fn check(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        bail!("use a passphrase of at least {MIN_PASSPHRASE} characters");
    }
    Ok(())
}

/// The locked file's bytes. `ids` picks connections; with `passwords`, their
/// saved passwords go in too.
pub fn export(store: &ConnectionStore, ids: &[String], passwords: bool, passphrase: &str) -> Result<Vec<u8>> {
    check(passphrase)?;
    let mut connections = Vec::new();
    for id in ids {
        let c = store.resolve(id).ok_or_else(|| anyhow!("a chosen connection is no longer there"))?;
        let secrets = if passwords {
            Secrets {
                password: c.password.clone(),
                ssh_password: c.ssh.as_ref().and_then(|s| s.password.clone()),
                ssh_key_passphrase: c.ssh.as_ref().and_then(|s| s.key_passphrase.clone()),
            }
        } else {
            Secrets::default()
        };
        connections.push(Entry { config: c, secrets });
    }
    let used = |g: &&ConnectionGroup| connections.iter().any(|c| c.config.group_id.as_ref() == Some(&g.id));
    let groups = store.list.groups.iter().filter(used).cloned().collect();
    let payload = Payload { format: FORMAT.into(), version: 1, groups, connections };
    let mut recipient = age::scrypt::Recipient::new(SecretString::from(passphrase.to_string()));
    recipient.set_work_factor(if cfg!(test) { 10 } else { WORK_FACTOR });
    age::encrypt(&recipient, &serde_json::to_vec(&payload)?).context("could not lock the file")
}

/// [`export`] into `path`, readable by the user only.
pub fn export_to(store: &ConnectionStore, ids: &[String], passwords: bool, passphrase: &str, path: &Path) -> Result<()> {
    use std::io::Write as _;
    let bytes = export(store, ids, passwords, passphrase)?;
    let tmp = path.with_extension("part");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp).and_then(|mut f| f.write_all(&bytes)).with_context(|| format!("could not write {}", path.display()))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn open(bytes: &[u8], passphrase: &str) -> Result<Payload> {
    if !bytes.starts_with(b"age-encryption.org/") {
        bail!("this is not a file of connections exported by Quarry");
    }
    let mut identity = age::scrypt::Identity::new(SecretString::from(passphrase.to_string()));
    identity.set_max_work_factor(MAX_WORK_FACTOR);
    let plain = age::decrypt(&identity, bytes).map_err(|e| match e {
        age::DecryptError::DecryptionFailed | age::DecryptError::KeyDecryptionFailed => anyhow!("the passphrase is wrong, or the file is damaged"),
        e => anyhow!("could not open the file: {e}"),
    })?;
    let payload: Payload = serde_json::from_slice(&plain).context("this is not a file of connections exported by Quarry")?;
    if payload.format != FORMAT {
        bail!("this is not a file of connections exported by Quarry");
    }
    if payload.version != 1 {
        bail!("this file was made by a newer Quarry; update Quarry to open it");
    }
    Ok(payload)
}

/// Adds the file's connections to `store`. Those already there, by id, stay
/// as they are.
pub fn import(store: &mut ConnectionStore, bytes: &[u8], passphrase: &str) -> Result<Imported> {
    let payload = open(bytes, passphrase)?;
    store.reload()?;
    let mut done = Imported::default();
    for g in payload.groups {
        if !store.list.groups.iter().any(|x| x.id == g.id) {
            store.list.groups.push(g);
        }
    }
    for Entry { mut config, secrets } in payload.connections {
        let name = config.display_name();
        if store.list.connections.iter().any(|c| c.id == config.id) {
            done.skipped.push(name);
            continue;
        }
        config.password = secrets.password;
        if let Some(ssh) = &mut config.ssh {
            ssh.password = secrets.ssh_password;
            ssh.key_passphrase = secrets.ssh_key_passphrase;
            if !ssh.key_path.is_empty() && !done.key_files.contains(&ssh.key_path) {
                done.key_files.push(ssh.key_path.clone());
            }
        }
        if config.driver.is_file_based() {
            done.database_files.push(config.file_path.clone());
        } else if config.save_password && config.password.as_deref().unwrap_or_default().is_empty() {
            done.without_password.push(name.clone());
        }
        store.upsert(config).with_context(|| format!("could not add {name}"))?;
        done.added.push(name);
    }
    store.save()?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AiAccess, DriverKind};
    use crate::ssh::SshConfig;

    fn store() -> ConnectionStore {
        ConnectionStore::load_from(std::env::temp_dir().join(format!("quarry-transfer-{}.json", uuid::Uuid::new_v4()))).unwrap()
    }

    #[test]
    fn round_trip() {
        let mut a = store();
        let g = a.add_group("Work").unwrap();
        let mut c = ConnectionConfig::new(DriverKind::Postgres);
        (c.name, c.host, c.group_id, c.save_password) = ("Main".into(), "db.example.com".into(), Some(g.id.clone()), false);
        c.ai = AiAccess { hidden: true, private_columns: vec!["email".into()] };
        c.ssh = Some(SshConfig { host: "jump".into(), key_path: "/home/me/.ssh/id".into(), ..Default::default() });
        a.upsert(c.clone()).unwrap();
        // As if the keychain had them: secrets are filled in by `resolve`.
        a.list.connections[0].password = Some("hunter2-secret".into());
        a.list.connections[0].ssh.as_mut().unwrap().password = Some("ssh-secret".into());
        let mut lite = ConnectionConfig::new(DriverKind::Sqlite);
        (lite.name, lite.file_path) = ("Local".into(), "/data/x.db".into());
        a.upsert(lite.clone()).unwrap();
        let ids = vec![c.id.clone(), lite.id.clone()];

        assert!(export(&a, &ids, true, "short").is_err());
        let file = export(&a, &ids, true, "correct horse").unwrap();
        for word in ["db.example.com", "hunter2", "Main", "ssh-secret"] {
            assert!(!file.windows(word.len()).any(|w| w == word.as_bytes()), "{word} is readable in the file");
        }

        let mut b = store();
        assert!(import(&mut b, &file, "wrong horse").unwrap_err().to_string().contains("passphrase is wrong"));
        assert!(b.list.connections.is_empty());
        let payload = open(&file, "correct horse").unwrap();
        assert_eq!(payload.connections[0].secrets.password.as_deref(), Some("hunter2-secret"));
        assert_eq!(payload.connections[0].secrets.ssh_password.as_deref(), Some("ssh-secret"));
        // The passwords are in their own place only.
        assert!(payload.connections[0].config.password.is_none());

        // Without passwords the file has none; importing says which lack one.
        let file = export(&a, &ids, false, "correct horse").unwrap();
        let payload = open(&file, "correct horse").unwrap();
        assert_eq!(payload.connections[0].secrets, Secrets::default());
        let done = import(&mut b, &file, "correct horse").unwrap();
        assert_eq!(done.added, vec!["Main", "Local"]);
        assert_eq!((done.key_files, done.database_files), (vec!["/home/me/.ssh/id".to_string()], vec!["/data/x.db".to_string()]));
        let got = b.find("Main").unwrap();
        assert_eq!((got.host.as_str(), &got.ai, b.list.groups[0].name.as_str()), ("db.example.com", &c.ai, "Work"));
        // A second import changes nothing.
        let again = import(&mut b, &file, "correct horse").unwrap();
        assert_eq!((again.added.len(), again.skipped.len(), b.list.connections.len(), b.list.groups.len()), (0, 2, 2, 1));

        // A changed byte is noticed, and other files are refused.
        let mut bad = file.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(import(&mut b, &bad, "correct horse").is_err());
        assert!(import(&mut b, b"{}", "correct horse").unwrap_err().to_string().contains("not a file of connections"));
    }
}
