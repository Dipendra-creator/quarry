//! Signing in to an SSH server the ways `ssh` does. Needs `sshd`, `ssh-agent`
//! and `ssh-keygen` of OpenSSH, and to be root; otherwise it does nothing.
#![cfg(unix)]

use std::path::Path;
use std::process::{Child, Command, Stdio};

use quarry_core::ssh::{self, SshConfig};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(cmd: &mut Command) {
    assert!(cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success(), "{cmd:?}");
}

fn keygen(file: &Path, passphrase: &str) {
    run(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", passphrase, "-f"]).arg(file));
}

fn server(dir: &Path, port: u16) -> Kill {
    let config = dir.join(format!("sshd-{port}"));
    std::fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {0}/host\nPidFile none\nAuthorizedKeysFile {0}/allowed\nStrictModes no\nPermitRootLogin yes\nPasswordAuthentication no\nKbdInteractiveAuthentication yes\nUsePAM yes\nMaxAuthTries 4\n",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::create_dir_all("/run/sshd").unwrap();
    Kill(Command::new("/usr/sbin/sshd").arg("-D").arg("-f").arg(&config).stderr(Stdio::null()).spawn().unwrap())
}

/// Whether a line sent through a tunnel to `echo` comes back.
async fn echoes(t: &ssh::Tunnel) -> bool {
    let talk = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", t.local_port)).await?;
        s.write_all(b"hello").await?;
        let mut b = [0; 5];
        s.read_exact(&mut b).await?;
        std::io::Result::Ok(&b == b"hello")
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), talk).await.is_ok_and(|r| r.unwrap_or(false))
}

#[tokio::test]
async fn signs_in_as_ssh_does() {
    let have = |p: &str| Path::new(p).exists();
    if !have("/usr/sbin/sshd") || !have("/usr/bin/ssh-agent") || std::env::var("USER").is_ok_and(|u| u != "root") || !std::fs::metadata("/root/.").is_ok_and(|_| std::fs::read_dir("/root").is_ok()) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("quarry-sshd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, passphrase) in [("host", ""), ("plain", ""), ("locked", "open sesame"), ("stranger", ""), ("held", "")] {
        keygen(&dir.join(name), passphrase);
    }
    let public = |n: &str| std::fs::read_to_string(dir.join(format!("{n}.pub"))).unwrap();
    std::fs::write(dir.join("allowed"), public("plain") + &public("locked") + &public("held")).unwrap();
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let port = 20000 + (std::process::id() % 20000) as u16;
    let (jump, target) = (server(&dir, port), server(&dir, port + 1));
    let d = dir.display();
    std::fs::write(
        dir.join("config"),
        format!(
            "Host far\n  HostName 127.0.0.1\n  Port {}\n  User root\n  IdentityFile {d}/plain\n  ProxyJump near\n\
             Host near\n  HostName 127.0.0.1\n  Port {port}\n  User root\n  IdentityFile {d}/plain\n\
             Host piped\n  HostName 127.0.0.1\n  Port {port}\n  User root\n  IdentityFile {d}/plain\n  ProxyCommand python3 -c \"import socket,sys,threading,os\ns\"\n\
             Host other\n  HostName 127.0.0.1\n  Port {port}\n  User root\n  IdentityFile {d}/stranger\n\
             Host agent\n  HostName 127.0.0.1\n  Port {port}\n  User root\n  IdentityFile {d}/locked\n\
             Host loop\n  ProxyJump loop\n",
            port + 1
        )
        .replace("python3 -c \"import socket,sys,threading,os\ns\"", "ssh-relay %h %p"),
    )
    .unwrap();
    // A tiny stand-in for programs like cloudflared.
    std::fs::write(dir.join("ssh-relay"), "#!/bin/bash\nexec 3<>/dev/tcp/$1/$2\ncat <&3 & cat >&3\nkill $!\n").unwrap();
    run(Command::new("chmod").arg("+x").arg(dir.join("ssh-relay")));
    unsafe {
        std::env::set_var("QUARRY_CONFIG_DIR", &dir);
        std::env::set_var("QUARRY_SSH_CONFIG", dir.join("config"));
        std::env::set_var("PATH", format!("{d}:{}", std::env::var("PATH").unwrap()));
        std::env::remove_var("SSH_AUTH_SOCK");
    }
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() && std::net::TcpStream::connect(("127.0.0.1", port + 1)).is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let by = |host: &str| SshConfig { host: host.into(), ..Default::default() };
    let open = async |c: SshConfig| ssh::open(&c, "127.0.0.1", to).await;
    let fails = async |c: SshConfig| format!("{:#}", ssh::open(&c, "127.0.0.1", to).await.err().expect("no way in"));

    assert!(echoes(&open(by("near")).await.unwrap()).await, "a key of the config");
    assert!(echoes(&open(by("far")).await.unwrap()).await, "through another server");
    assert!(echoes(&open(by("piped")).await.unwrap()).await, "through a program");
    assert!(fails(by("loop")).await.contains("circles"));
    let e = fails(by("other")).await;
    assert!(e.contains("stranger was not accepted"), "{e}");
    let e = fails(by("agent")).await;
    assert!(e.contains("needs its passphrase"), "{e}");

    // A key named in the form, with its passphrase.
    let mut c = SshConfig { host: "127.0.0.1".into(), port, user: "root".into(), key_path: format!("{d}/locked"), ..Default::default() };
    assert!(fails(c.clone()).await.contains("could not load SSH key"));
    c.key_passphrase = Some("open sesame".into());
    assert!(echoes(&open(c).await.unwrap()).await);

    // The agent.
    let socket = dir.join("agent");
    let _agent = Kill(Command::new("ssh-agent").arg("-D").arg("-a").arg(&socket).stdout(Stdio::null()).spawn().unwrap());
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &socket) };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    run(Command::new("ssh-add").arg(dir.join("stranger")));
    run(Command::new("ssh-add").arg(dir.join("held")));
    assert!(echoes(&open(by("agent")).await.unwrap()).await, "a key the agent holds");

    // A tunnel outlives its connection.
    let t = open(by("near")).await.unwrap();
    assert!(echoes(&t).await);
    run(Command::new("pkill").args(["-KILL", "-P", &jump.0.id().to_string()]));
    drop(jump);
    assert!(!echoes(&t).await, "the server is gone");
    let _back = server(&dir, port);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(echoes(&t).await, "and works again when the server is back");
    drop(target);
    let _ = std::fs::remove_dir_all(dir);
}
