//! MCP server (stdio, newline-delimited JSON-RPC 2.0) exposing Quarry's tools
//! to any MCP client, e.g. `claude mcp add quarry -- quarry-mcp`.
//!
//! While the Quarry app is open, tool calls go to the app and work on its
//! open connections, with its approval prompts for changes. Otherwise the
//! server opens saved connections itself. Nobody can approve a change then,
//! so it only reads, until the app is open again. A script that must change
//! data by itself names the connection with `--allow-writes`.
//!
//! `quarry-mcp --help` lists the options.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use quarry_ai::bridge::{self, BridgeClient};
use quarry_ai::{APP_HIDDEN, Scope, Toolbox, UnattendedGate};
use quarry_core::session::SessionManager;
use quarry_core::store::ConnectionStore;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const PROTOCOL_VERSION: &str = "2025-06-18";

const HELP: &str = "\
Quarry's MCP server: database tools for AI agents, over stdio.

Usage: quarry-mcp [options]

While the Quarry app is open, tools work on its connections and every change
waits for approval there. While it is closed, tools can only read.

  --only <connection>          use only this connection (name or id; repeat for more)
  --allow-writes <connection>  while the app is closed, let tools change this
                               connection WITHOUT ASKING (name or id; repeat for
                               more). For scripts and tests; it must be saved and
                               set to \"Run without asking\"
  --standalone                 never use the app, also when it is open
  --attach [bridge.json]       use only the app, and fail when it is closed
  --version, --help";

#[derive(Debug, Default, PartialEq)]
struct Options {
    only: Vec<String>,
    allow_writes: Vec<String>,
    standalone: bool,
    attach: bool,
    bridge: Option<PathBuf>,
}

impl Options {
    /// An option that is not known is an error: a mistyped limit must not
    /// mean no limit.
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Self::default();
        let mut args = args.iter().peekable();
        while let Some(arg) = args.next() {
            let (name, given) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (arg.as_str(), None),
            };
            let mut value = || given.clone().or_else(|| args.next_if(|a| !a.starts_with("--")).cloned()).filter(|v| !v.trim().is_empty());
            match name {
                "--only" => o.only.push(value().context("--only needs the name or id of a connection")?),
                "--allow-writes" => o.allow_writes.push(value().context("--allow-writes needs the name or id of a connection")?),
                "--attach" => {
                    o.attach = true;
                    o.bridge = value().map(PathBuf::from);
                }
                "--standalone" if given.is_none() => o.standalone = true,
                _ => bail!("unknown option {arg:?}; see quarry-mcp --help"),
            }
        }
        if o.attach && !o.allow_writes.is_empty() {
            bail!("--allow-writes is for when the app is closed, and --attach always uses the app");
        }
        if o.attach && o.standalone {
            bail!("--attach and --standalone exclude each other");
        }
        Ok(o)
    }

    fn scope(&self) -> Scope {
        if self.only.is_empty() { Scope::all() } else { Scope::only(self.only.clone()) }
    }
}

enum Backend {
    Local(Toolbox),
    App(BridgeClient),
}

struct Server {
    options: Options,
    /// `None` after the app went away, until the next call.
    backend: Option<Backend>,
    /// The bridge file with which the app could not be reached. The app writes
    /// a new one when it starts, so the same one is not tried twice.
    unreachable: Option<String>,
}

impl Server {
    async fn start(options: Options) -> Result<Self> {
        let mut server = Self { options, backend: None, unreachable: None };
        server.pick().await?;
        if let Some(Backend::Local(_)) = server.backend {
            // Not on stdout, which belongs to the protocol.
            match server.options.allow_writes.as_slice() {
                [] => eprintln!("quarry-mcp: the Quarry app is not in use, so tools can only read. See --allow-writes in quarry-mcp --help."),
                names => eprintln!("quarry-mcp: tools can change {} without asking.", names.join(", ")),
            }
        }
        Ok(server)
    }

    /// Chooses between the app and opening connections here. `true` when that
    /// changed, and with it the list of tools.
    async fn pick(&mut self) -> Result<bool> {
        if matches!(self.backend, Some(Backend::App(_))) {
            return Ok(false);
        }
        if !self.options.standalone {
            let info = self.options.bridge.clone().unwrap_or_else(bridge::info_path);
            let seen = std::fs::read_to_string(&info).ok();
            if self.options.attach || (seen.is_some() && seen != self.unreachable) {
                match BridgeClient::connect(&info).await {
                    Ok(mut client) => {
                        client.limit(self.options.scope());
                        // Closes the connections opened here.
                        self.backend = Some(Backend::App(client));
                        return Ok(true);
                    }
                    Err(e) if self.options.attach => return Err(e.context("--attach: cannot reach the Quarry app")),
                    Err(_) => self.unreachable = seen,
                }
            }
        }
        if self.backend.is_some() {
            return Ok(false);
        }
        let toolbox = Toolbox::new(ConnectionStore::load()?, Arc::new(SessionManager::default()));
        let writable = toolbox.writable_ids(&self.options.allow_writes, &self.options.scope()).context("--allow-writes")?;
        self.backend = Some(Backend::Local(toolbox.with_gate(Arc::new(UnattendedGate::allowing(writable)))));
        Ok(true)
    }

    fn in_app(&self) -> bool {
        matches!(self.backend, Some(Backend::App(_)))
    }

    async fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        match &mut self.backend {
            Some(Backend::Local(toolbox)) => toolbox.call_scoped(name, args, &self.options.scope()).await,
            Some(Backend::App(client)) => {
                let answer = client.call(name, args).await;
                if client.is_closed() {
                    // Not tried again here: the app may have run it before it closed.
                    self.backend = None;
                }
                answer
            }
            None => bail!("the Quarry app is not running"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("quarry-mcp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut server = Server::start(Options::parse(&args)?).await?;

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let responses = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&mut server, msg).await,
            Err(e) => vec![json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})],
        };
        for r in responses {
            stdout.write_all(format!("{r}\n").as_bytes()).await?;
        }
        stdout.flush().await?;
    }
    Ok(())
}

/// The reply, with a notice before it when the tools changed. Nothing for
/// notifications, which get no reply.
async fn handle(server: &mut Server, msg: Value) -> Vec<Value> {
    let Some(id) = msg.get("id").cloned() else { return vec![] };
    let method = msg.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let mut out = Vec::new();
    // The app may have been opened or closed since the last call.
    let picked = match method {
        "tools/list" | "tools/call" => server.pick().await,
        _ => Ok(false),
    };
    if method == "tools/call" && matches!(picked, Ok(true)) {
        out.push(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
    }
    let in_app = server.in_app();
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION),
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "quarry", "version": env!("CARGO_PKG_VERSION")},
            "instructions": if in_app {
                "Quarry database tools, working on the connections open in the Quarry app. Start with list_connections, then schema_overview to learn a database before querying it. Changes may need the user's approval in the app."
            } else if server.options.allow_writes.is_empty() {
                "Quarry database tools. Start with list_connections, then schema_overview to learn a database before querying it. The Quarry app is closed, so nobody can approve a change and tools can only read. If the user wants a change, ask them to open Quarry."
            } else {
                "Quarry database tools. Start with list_connections, then schema_overview to learn a database before querying it. Changes run without asking on the connections the user allowed at the start; the others can only be read."
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": Toolbox::tools().iter().filter(|t| !in_app || !APP_HIDDEN.contains(&t.name)).map(|t| json!({
            "name": t.name, "description": t.description, "inputSchema": t.input_schema, "annotations": t.annotations()
        })).collect::<Vec<_>>()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let outcome = match picked {
                Ok(_) => server.call(name, args).await,
                Err(e) => Err(e),
            };
            Ok(match outcome {
                Ok(v) => json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}]}),
                Err(e) => json!({"content": [{"type": "text", "text": format!("{e:#}")}], "isError": true}),
            })
        }
        other => Err(json!({"code": -32601, "message": format!("method not found: {other}")})),
    };
    out.push(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Options> {
        Options::parse(&line.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn options_that_are_not_understood_are_errors() {
        let o = parse("--only dev --only=test --allow-writes test --standalone").unwrap();
        assert_eq!((o.only, o.allow_writes, o.standalone), (vec!["dev".into(), "test".into()], vec!["test".into()], true));
        let o = parse("--attach /tmp/bridge.json --only dev").unwrap();
        assert!(o.attach && o.bridge == Some("/tmp/bridge.json".into()));
        assert!(parse("--attach").unwrap().bridge.is_none());
        for wrong in ["--onyl dev", "--only", "--only --standalone", "--only=", "--allow-writes", "--allow-writes --standalone", "dev", "--standalone=no", "--attach --allow-writes dev", "--attach --standalone"] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }
}
