//! What `~/.ssh/config` says about a server, so a name that works in the
//! terminal works here too.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostSettings {
    pub host_name: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub identity_files: Vec<String>,
    pub identities_only: bool,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<String>,
}

fn file() -> Option<PathBuf> {
    std::env::var_os("QUARRY_SSH_CONFIG").map(PathBuf::from).or_else(|| Some(dirs::home_dir()?.join(".ssh").join("config")))
}

/// The lines of a config as (keyword in lower case, argument), with those of
/// the files it includes in their place.
fn lines(path: &Path, depth: usize) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else { return vec![] };
    let mut out = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
        let key = line[..end].to_ascii_lowercase();
        let value = line[end..].trim_start().strip_prefix('=').unwrap_or(&line[end..]).trim().to_string();
        if key == "include" {
            if depth < 8 {
                for pattern in words(&value) {
                    for f in included(&pattern, path.parent()) {
                        out.extend(lines(&f, depth + 1));
                    }
                }
            }
            continue;
        }
        out.push((key, value));
    }
    out
}

/// Files that an Include names; `*` and `?` only in the last part.
fn included(pattern: &str, base: Option<&Path>) -> Vec<PathBuf> {
    let path = crate::ssh::expand_home(pattern);
    let path = if path.is_absolute() { path } else { base.unwrap_or(Path::new(".")).join(path) };
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return vec![] };
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| matches(name, n)))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// Words of an argument; quotes keep spaces.
fn words(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut word = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) && p[i] != '*' {
            (i, j) = (i + 1, j + 1);
        } else if i < p.len() && p[i] == '*' {
            (star, mark) = (Some(i), j);
            i += 1;
        } else if let Some(s) = star {
            mark += 1;
            (i, j) = (s + 1, mark);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn applies(patterns: &str, host: &str) -> bool {
    let list = words(patterns);
    !list.iter().any(|p| p.strip_prefix('!').is_some_and(|p| matches(p, host))) && list.iter().any(|p| !p.starts_with('!') && matches(p, host))
}

/// The settings for `host`. As in ssh, the first value found counts.
pub fn lookup(host: &str) -> HostSettings {
    file().map(|f| lookup_in(&f, host)).unwrap_or_default()
}

fn lookup_in(path: &Path, host: &str) -> HostSettings {
    let mut s = HostSettings::default();
    let mut on = true;
    let mut only = None;
    for (key, value) in lines(path, 0) {
        match key.as_str() {
            "host" => on = applies(&value, host),
            // Its conditions can run programs; only the plain one is followed.
            "match" => on = value.eq_ignore_ascii_case("all"),
            _ if !on => {}
            _ => {
                let one = words(&value).into_iter().next().unwrap_or_default();
                match key.as_str() {
                    "hostname" if s.host_name.is_none() => s.host_name = Some(one.replace("%h", host).replace("%%", "%")),
                    "port" if s.port.is_none() => s.port = one.parse().ok(),
                    "user" if s.user.is_none() => s.user = Some(one),
                    "identityfile" => s.identity_files.push(one),
                    "identitiesonly" if only.is_none() => only = Some(one.eq_ignore_ascii_case("yes")),
                    // Whichever comes first turns the other off.
                    "proxyjump" if s.proxy_jump.is_none() && s.proxy_command.is_none() => s.proxy_jump = Some(one),
                    "proxycommand" if s.proxy_jump.is_none() && s.proxy_command.is_none() => s.proxy_command = Some(value),
                    _ => {}
                }
            }
        }
    }
    s.identities_only = only.unwrap_or(false);
    let real = |v: &String| !v.eq_ignore_ascii_case("none");
    s.proxy_jump = s.proxy_jump.filter(real);
    s.proxy_command = s.proxy_command.filter(real);
    s.identity_files.retain(real);
    s
}

/// The names in the config that stand for one server each, to pick from.
pub fn hosts() -> Vec<(String, HostSettings)> {
    let Some(path) = file() else { return vec![] };
    let mut names: Vec<String> = lines(&path, 0)
        .into_iter()
        .filter(|(k, _)| k == "host")
        .flat_map(|(_, v)| words(&v))
        .filter(|n| !n.contains(['*', '?', '!']))
        .collect();
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    names.into_iter().map(|n| (n.clone(), lookup_in(&path, &n))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_value_counts() {
        let dir = std::env::temp_dir().join(format!("quarry-sshconf-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("conf.d")).unwrap();
        std::fs::write(
            dir.join("config"),
            "# mine\nInclude conf.d/*.conf\nHost db prod-*\n  HostName %h.example.com\n  Port=2222\n  IdentityFile \"~/keys/a key\"\n  ProxyJump me@jump:2200,two\n\nHost !prod-old *\n  User everyone\n  Port 22\n  ProxyCommand nc %h %p\nMatch exec \"true\"\n  User nobody\n",
        )
        .unwrap();
        std::fs::write(dir.join("conf.d/x.conf"), "Host work\n  User ann\n  IdentitiesOnly yes\n  ProxyCommand cloudflared access ssh --hostname %h\n").unwrap();
        let at = |h| lookup_in(&dir.join("config"), h);
        let db = at("db");
        assert_eq!((db.host_name.as_deref(), db.port, db.user.as_deref()), (Some("db.example.com"), Some(2222), Some("everyone")));
        assert_eq!((db.identity_files, db.proxy_jump.as_deref(), db.proxy_command), (vec!["~/keys/a key".to_string()], Some("me@jump:2200,two"), None));
        assert_eq!(at("prod-old"), HostSettings { user: None, proxy_command: None, ..at("prod-old") });
        let work = at("work");
        assert!(work.identities_only && work.user.as_deref() == Some("ann") && work.proxy_command.unwrap().starts_with("cloudflared access ssh"));
        assert!(matches("a*c?", "abbcd") && !matches("a*c?", "abbc") && matches("*", ""));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
