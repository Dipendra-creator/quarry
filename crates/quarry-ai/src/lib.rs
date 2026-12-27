//! Every Quarry database feature as a JSON-in/JSON-out tool.
//!
//! [`Toolbox::tools`] describes the tools (name, description, JSON schema);
//! [`Toolbox::call`] runs one. The MCP server binary exposes them to any
//! agent, and the in-app assistant ([`assistant`]) uses the same `Toolbox`
//! with the app's live [`SessionManager`]. [`bridge`] lets an MCP server
//! started outside the app reach those live connections.
//!
//! Write policy: every statement that changes a database passes a
//! [`WriteGate`]. The app's gate ([`ApprovalGate`]) asks the user. An MCP
//! server running without the app has nobody to ask, so its gate
//! ([`UnattendedGate`]) refuses every change, except on the connections that
//! whoever started it named with `--allow-writes`.
//!
//! Read limits: a connection can be hidden from AI tools or have private
//! columns ([`quarry_core::AiAccess`]), and a client can be restricted to some
//! connections ([`Scope`]). [`access`] enforces them for every caller.

pub mod access;
pub mod assistant;
pub mod bridge;

use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, anyhow, bail};
use quarry_core::changes::{ColumnValues, KeyKind, RowChange};
use quarry_core::query::{ANY_COLUMN, BrowseRequest, Filter, RAW_SQL, Sort};
use quarry_core::risk::{Finding, assess};
use quarry_core::session::{Outcome, Session, SessionManager};
use quarry_core::store::ConnectionStore;
use quarry_core::{AiAccess, ConnectionConfig, DriverKind, Item, ItemKind, SafeMode, TableRef, TableStructure, Value, sql};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use tokio::sync::{mpsc, oneshot};

pub use access::Scope;
use access::{check_sql, ensure_not_private, readable_table};

const MAX_ROWS: usize = 1000;
const DEFAULT_ROWS: usize = 100;

/// Tools agents may not use while the app owns the connections: they would
/// close or repoint a connection under the user's open tabs.
pub const APP_HIDDEN: &[&str] = &["disconnect", "save_connection", "switch_database"];

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Json,
}

impl Tool {
    /// MCP's hints on what a tool can do, by which clients decide when to ask.
    /// They protect nothing: the [`WriteGate`] does.
    pub fn annotations(&self) -> Json {
        let (reads, destroys) = match self.name {
            "run_sql" | "update_row" | "delete_rows" | "alter_table" => (false, true),
            "insert_row" | "import_csv" | "save_connection" | "save_query" => (false, false),
            _ => (true, false),
        };
        json!({"readOnlyHint": reads, "destructiveHint": destroys})
    }
}

/// Decides whether a tool may run statements that change a database.
#[async_trait::async_trait]
pub trait WriteGate: Send + Sync {
    /// `sql` is what would run. An error refuses, with a message for the model.
    async fn allow(&self, session: &Session, sql: &str) -> Result<()>;

    /// Why no change at all can be made on this connection, if so. Asked
    /// first, so that the reason names what the user can do about it.
    fn refuses(&self, _session: &Session) -> Option<String> {
        None
    }

    /// Whether a connection the tools open themselves starts with full
    /// access. Connections otherwise start read-only, and in the app only
    /// the user's title-bar toggle gives full access.
    fn opens_writable(&self, _config: &ConnectionConfig) -> bool {
        false
    }
}

/// The gate where nobody can be asked: the MCP server while the app is closed.
/// It refuses every change. A saved setting cannot open it, since the tools
/// themselves can save connections; only the ids given when it is made can.
#[derive(Default)]
pub struct UnattendedGate {
    writable: Vec<String>,
}

impl UnattendedGate {
    /// Allows changes on the connections with these ids, without asking.
    /// See [`Toolbox::writable_ids`].
    pub fn allowing(writable: Vec<String>) -> Self {
        Self { writable }
    }
}

#[async_trait::async_trait]
impl WriteGate for UnattendedGate {
    fn refuses(&self, s: &Session) -> Option<String> {
        let name = s.config.display_name();
        if !self.writable.contains(&s.config.id) {
            return Some(format!(
                "Nothing was changed. {name} is read-only for tools now, because the Quarry app is closed and nobody can approve a change. \
                 Ask the user to open Quarry and switch {name} to Full access; then try again, and Quarry asks them about the change."
            ));
        }
        // Checked at the start too, but the user may have changed it since.
        (s.safe_mode() != SafeMode::Silent).then(|| unattended_safe_mode(&s.config))
    }

    fn opens_writable(&self, config: &ConnectionConfig) -> bool {
        self.writable.contains(&config.id) && config.safe_mode == SafeMode::Silent
    }

    async fn allow(&self, s: &Session, _: &str) -> Result<()> {
        self.refuses(s).map_or(Ok(()), |why| Err(anyhow!(why)))
    }
}

fn unattended_safe_mode(c: &ConnectionConfig) -> String {
    format!(
        "Nothing was changed. {} is set to \"{}\", and with the Quarry app closed nobody can be asked.",
        c.display_name(),
        c.safe_mode.label()
    )
}

/// What the app's AI settings let agents change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    /// Every change waits for the user's approval.
    #[default]
    Ask,
    /// Changes run without asking, except on connections in a safe mode.
    Allow,
    /// Agents may only read.
    ReadOnly,
}

/// A change waiting for the user's decision; send `true` to allow it.
/// Dropping `reply` refuses.
pub struct Approval {
    pub connection: String,
    pub sql: String,
    /// What the change would do, once Quarry has looked. Dropped when there
    /// is nothing to say.
    pub findings: oneshot::Receiver<Vec<Finding>>,
    pub reply: oneshot::Sender<bool>,
}

/// The app's gate: applies the [`WritePolicy`] and sends the changes that
/// need approval to the UI.
pub struct ApprovalGate {
    policy: Mutex<WritePolicy>,
    requests: mpsc::UnboundedSender<Approval>,
}

impl ApprovalGate {
    pub fn new(policy: WritePolicy) -> (Arc<Self>, mpsc::UnboundedReceiver<Approval>) {
        let (requests, rx) = mpsc::unbounded_channel();
        (Arc::new(Self { policy: Mutex::new(policy), requests }), rx)
    }

    pub fn set_policy(&self, policy: WritePolicy) {
        *self.policy.lock().unwrap() = policy;
    }
}

#[async_trait::async_trait]
impl WriteGate for ApprovalGate {
    async fn allow(&self, s: &Session, sql: &str) -> Result<()> {
        let policy = *self.policy.lock().unwrap();
        match policy {
            WritePolicy::ReadOnly => bail!("Quarry's AI settings allow reading only, so the change was not made."),
            WritePolicy::Allow if s.safe_mode() == SafeMode::Silent => Ok(()),
            _ => {
                let (reply, answer) = oneshot::channel();
                let (tell, findings) = oneshot::channel();
                let request = Approval { connection: s.config.display_name(), sql: sql.to_string(), findings, reply };
                self.requests.send(request).map_err(|_| anyhow!("Quarry could not ask the user to approve the change"))?;
                // Quarry looks while the user reads. A quick answer waits for
                // the look to end: its queries run on the same connection.
                let look = async move {
                    if s.kind().is_sql() {
                        let _ = tell.send(assess(s, sql).await);
                    }
                };
                match tokio::join!(answer, look).0 {
                    Ok(true) => Ok(()),
                    _ => bail!("The user declined this change. Do not retry it unless they ask."),
                }
            }
        }
    }
}

pub struct Toolbox {
    store: Mutex<ConnectionStore>,
    sessions: Arc<SessionManager>,
    gate: Arc<dyn WriteGate>,
}

fn conn_arg() -> Json {
    json!({"type": "string", "description": "Connection id or name (see list_connections)."})
}

fn table_args(extra: Json) -> Json {
    let mut props = json!({
        "connection": conn_arg(),
        "table": {"type": "string", "description": "Table or view name."},
        "schema": {"type": "string", "description": "Schema (PostgreSQL, SQL Server). Defaults to the current schema."}
    });
    props.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
    props
}

fn object(props: Json, required: &[&str]) -> Json {
    json!({"type": "object", "properties": props, "required": required})
}

fn filters_schema() -> Json {
    json!({
        "type": "array",
        "description": "AND-ed conditions. column may also be \"Any column\" or \"Raw SQL\" (value is then a SQL condition).",
        "items": {"type": "object", "properties": {
            "column": {"type": "string"},
            "op": {"type": "string", "enum": ["=", "<>", "<", ">", "<=", ">=", "IN", "NOT IN", "IS NULL", "IS NOT NULL",
                "BETWEEN", "NOT BETWEEN", "LIKE", "ILIKE", "Contains", "Not contains", "Contains - Case insensitive",
                "Not contains - Case insensitive", "Has prefix", "Has suffix", "Has prefix - Case insensitive",
                "Has suffix - Case insensitive"]},
            "value": {"type": "string", "description": "IN: \"1, 2, 3\"; BETWEEN: \"1 AND 100\"."}
        }, "required": ["column", "op"]}
    })
}

impl Toolbox {
    pub fn new(store: ConnectionStore, sessions: Arc<SessionManager>) -> Self {
        Self { store: Mutex::new(store), sessions, gate: Arc::new(UnattendedGate::default()) }
    }

    pub fn with_gate(mut self, gate: Arc<dyn WriteGate>) -> Self {
        self.gate = gate;
        self
    }

    pub fn tools() -> Vec<Tool> {
        let row_obj = json!({"type": "object", "description": "Column name → value.", "additionalProperties": true});
        vec![
            Tool {
                name: "list_connections",
                description: "List saved database connections (id, name, driver, host, database, tag, safe mode, whether connected).",
                input_schema: object(json!({}), &[]),
            },
            Tool {
                name: "connect",
                description: "Open a saved connection. Returns server version, current database and schema.",
                input_schema: object(json!({"connection": conn_arg()}), &["connection"]),
            },
            Tool {
                name: "disconnect",
                description: "Close an open connection.",
                input_schema: object(json!({"connection": conn_arg()}), &["connection"]),
            },
            Tool {
                name: "save_connection",
                description: "Save a new connection. The password goes to the OS keychain. Saved connections cannot be changed: only the user can do that, in Quarry.",
                input_schema: object(
                    json!({
                        "name": {"type": "string"},
                        "driver": {"type": "string", "enum": ["postgres", "mysql", "mariadb", "sqlserver", "sqlite", "cockroachdb", "yugabytedb", "tidb", "redis", "mongodb"]},
                        "host": {"type": "string"}, "port": {"type": "integer"}, "user": {"type": "string"},
                        "password": {"type": "string"}, "database": {"type": "string"},
                        "file_path": {"type": "string", "description": "SQLite database file."},
                        "safe_mode": {"type": "string", "enum": ["silent", "alert", "alert_except_read", "safe", "safe_except_read"]}
                    }),
                    &["name", "driver"],
                ),
            },
            Tool {
                name: "list_databases",
                description: "List databases on the server and the current one.",
                input_schema: object(json!({"connection": conn_arg()}), &["connection"]),
            },
            Tool {
                name: "switch_database",
                description: "Make another database current for this connection.",
                input_schema: object(json!({"connection": conn_arg(), "database": {"type": "string"}}), &["connection", "database"]),
            },
            Tool {
                name: "list_schemas",
                description: "List schemas of the current database (PostgreSQL, SQL Server; empty for MySQL/SQLite).",
                input_schema: object(json!({"connection": conn_arg()}), &["connection"]),
            },
            Tool {
                name: "list_tables",
                description: "List tables, views, materialized views, functions, procedures and sequences of a schema.",
                input_schema: object(json!({"connection": conn_arg(), "schema": {"type": "string"}}), &["connection"]),
            },
            Tool {
                name: "describe_table",
                description: "Columns (type, nullable, default, primary key, references), indexes and foreign keys of a table. Columns marked private hold values you cannot read or use: leave them out of queries.",
                input_schema: object(table_args(json!({})), &["connection", "table"]),
            },
            Tool {
                name: "get_ddl",
                description: "CREATE statement of a table, view, function, procedure or sequence.",
                input_schema: object(
                    table_args(json!({"kind": {"type": "string", "enum": ["table", "view", "materialized_view", "function", "procedure", "sequence"]}})),
                    &["connection", "table"],
                ),
            },
            Tool {
                name: "schema_overview",
                description: "Every table and view of a schema with its columns and keys. Call this first to learn a database.",
                input_schema: object(json!({"connection": conn_arg(), "schema": {"type": "string"}}), &["connection"]),
            },
            Tool {
                name: "select_rows",
                description: "Read rows of a table with filters, sorting and paging, like the data view.",
                input_schema: object(
                    table_args(json!({
                        "filters": filters_schema(),
                        "sort": {"type": "array", "items": {"type": "object", "properties": {
                            "column": {"type": "string"}, "descending": {"type": "boolean"}}, "required": ["column"]}},
                        "columns": {"type": "array", "items": {"type": "string"}},
                        "limit": {"type": "integer", "description": "Default 100, max 1000."},
                        "offset": {"type": "integer"}
                    })),
                    &["connection", "table"],
                ),
            },
            Tool {
                name: "count_rows",
                description: "Count rows of a table, optionally filtered.",
                input_schema: object(table_args(json!({"filters": filters_schema()})), &["connection", "table"]),
            },
            Tool {
                name: "search_data",
                description: "Search a text in every column of every table of a schema. Returns matching rows per table.",
                input_schema: object(
                    json!({
                        "connection": conn_arg(), "term": {"type": "string"}, "schema": {"type": "string"},
                        "max_tables": {"type": "integer", "description": "Default 50."},
                        "rows_per_table": {"type": "integer", "description": "Default 10."}
                    }),
                    &["connection", "term"],
                ),
            },
            Tool {
                name: "explain_query",
                description: "The database's execution plan for one query (EXPLAIN). Use it to find full scans and missing indexes before suggesting optimizations. analyze=true runs the query to report real row counts and timings; it works for read-only queries only.",
                input_schema: object(
                    json!({"connection": conn_arg(), "sql": {"type": "string"}, "analyze": {"type": "boolean"}}),
                    &["connection", "sql"],
                ),
            },
            Tool {
                name: "run_sql",
                description: "Run one or more statements in the connection's language: SQL, or on Redis one redis-cli command per line, or on MongoDB mongosh-style calls (db.users.find({...}).limit(10)). Statements that change data or structure need permission: they can be refused.",
                input_schema: object(
                    json!({
                        "connection": conn_arg(), "sql": {"type": "string"},
                        "limit": {"type": "integer", "description": "LIMIT added to SELECTs (and .limit() to MongoDB find() calls) without one. Default 100."}
                    }),
                    &["connection", "sql"],
                ),
            },
            Tool {
                name: "insert_row",
                description: "Insert one row. Set dry_run to get the SQL without running it.",
                input_schema: object(
                    table_args(json!({"values": row_obj, "dry_run": {"type": "boolean"}})),
                    &["connection", "table", "values"],
                ),
            },
            Tool {
                name: "update_row",
                description: "Update one row identified by its primary key. key must contain every primary-key column.",
                input_schema: object(
                    table_args(json!({"key": row_obj, "values": row_obj, "dry_run": {"type": "boolean"}})),
                    &["connection", "table", "key", "values"],
                ),
            },
            Tool {
                name: "alter_table",
                description: "Change a table's structure: add/drop/modify columns, add/drop indexes. Set dry_run to get the ALTER statements without running them.",
                input_schema: object(
                    table_args(json!({
                        "changes": {"type": "array", "items": {"type": "object", "description":
                            "One of: {action:\"add_column\", column:{name,data_type,nullable?,default?,comment?}},                              {action:\"drop_column\", name}, {action:\"modify_column\", old:{...current definition}, new:{...}},                              {action:\"add_index\", name, columns:[..], unique?}, {action:\"drop_index\", name}.                              default is a SQL expression used verbatim, e.g. \"'text'\" or \"now()\"."}},
                        "dry_run": {"type": "boolean"}
                    })),
                    &["connection", "table", "changes"],
                ),
            },
            Tool {
                name: "import_csv",
                description: "Insert CSV rows into a table in one transaction. The header row must name table columns; empty fields become NULL.",
                input_schema: object(
                    table_args(json!({
                        "csv": {"type": "string", "description": "CSV text including the header row."},
                        "path": {"type": "string", "description": "Or a CSV file on this machine."},
                        "delimiter": {"type": "string", "description": "Default \",\"."}
                    })),
                    &["connection", "table"],
                ),
            },
            Tool {
                name: "query_history",
                description: "Recent statements run on a connection, newest first.",
                input_schema: object(json!({"connection": conn_arg(), "limit": {"type": "integer", "description": "Default 50."}}), &["connection"]),
            },
            Tool {
                name: "list_saved_queries",
                description: "Saved queries of a connection (the Queries tab).",
                input_schema: object(json!({"connection": conn_arg()}), &["connection"]),
            },
            Tool {
                name: "save_query",
                description: "Save a named query to a connection's Queries tab.",
                input_schema: object(json!({"connection": conn_arg(), "name": {"type": "string"}, "sql": {"type": "string"}}), &["connection", "name", "sql"]),
            },
            Tool {
                name: "delete_rows",
                description: "Delete rows identified by their primary keys.",
                input_schema: object(
                    table_args(json!({"keys": {"type": "array", "items": row_obj}, "dry_run": {"type": "boolean"}})),
                    &["connection", "table", "keys"],
                ),
            },
        ]
    }

    pub async fn call(&self, name: &str, args: Json) -> Result<Json> {
        self.call_scoped(name, args, &Scope::all()).await
    }

    /// [`Self::call`] for a client that may use only the connections in `scope`.
    pub async fn call_scoped(&self, name: &str, args: Json, scope: &Scope) -> Result<Json> {
        let a = Args { json: args, scope: scope.clone() };
        match name {
            "list_connections" => Ok(self.list_connections(scope)),
            "connect" => {
                let s = self.session(&a).await?;
                Ok(json!({"id": s.config.id, "server": s.title(), "database": s.database(), "schema": s.schema()}))
            }
            "disconnect" => {
                let c = self.config(a.str("connection")?, scope)?;
                self.sessions.disconnect(&c.id);
                Ok(json!({"disconnected": c.id}))
            }
            "save_connection" => self.save_connection(&a),
            "list_databases" => {
                let s = self.session(&a).await?;
                Ok(json!({"current": s.database(), "databases": s.list_databases().await?}))
            }
            "switch_database" => {
                let s = self.session(&a).await?;
                s.switch_database(a.str("database")?).await?;
                Ok(json!({"database": s.database(), "schema": s.schema()}))
            }
            "list_schemas" => {
                let s = self.session(&a).await?;
                Ok(json!({"current": s.schema(), "schemas": s.list_schemas().await?}))
            }
            "list_tables" => {
                let s = self.session(&a).await?;
                Ok(serde_json::to_value(s.list_items(a.opt_str("schema")).await?)?)
            }
            "describe_table" => {
                let s = self.session(&a).await?;
                Ok(self.structure_json(&s, &s.structure(&self.table(&s, &a)?).await?)?)
            }
            "get_ddl" => {
                let s = self.session(&a).await?;
                let kind = match a.opt_str("kind") {
                    Some(k) => serde_json::from_value(json!(k)).context("unknown kind")?,
                    None => ItemKind::Table,
                };
                let item = Item { table: self.table(&s, &a)?, kind, comment: None };
                Ok(json!({"ddl": s.ddl(&item).await?}))
            }
            "schema_overview" => {
                let s = self.session(&a).await?;
                let tables = s.overview(a.opt_str("schema")).await?;
                Ok(Json::Array(tables.iter().map(|t| self.structure_json(&s, t)).collect::<Result<_>>()?))
            }
            "select_rows" => self.select_rows(&a).await,
            "count_rows" => {
                let s = self.session(&a).await?;
                let filters = a.parse::<Vec<Filter>>("filters")?.unwrap_or_default();
                let table = self.table(&s, &a)?;
                let access = self.access(&s);
                if access.has_private() {
                    let structure = self.private_read(&s, &access, &table, &filters, &[], &[]).await?;
                    if s.kind().is_sql() {
                        let visible = visible_columns(&access, &structure);
                        let r = s.driver().execute(&s.dialect().count_query(&structure.table, &filters, &visible)).await?;
                        let n = r.rows.first().and_then(|r| r.first()).map(Value::display).unwrap_or_default();
                        return Ok(json!({"count": n.parse::<u64>().unwrap_or_default()}));
                    }
                }
                Ok(json!({"count": s.count(&table, &filters).await?}))
            }
            "search_data" => {
                let s = self.session(&a).await?;
                let (tables, rows) = (a.opt_u64("max_tables").unwrap_or(50) as usize, a.opt_u64("rows_per_table").unwrap_or(10) as u32);
                let access = self.access(&s);
                if access.has_private() {
                    return self.private_search(&s, &access, a.str("term")?, a.opt_str("schema"), tables, rows).await;
                }
                Ok(serde_json::to_value(s.search(a.str("term")?, a.opt_str("schema"), tables, rows).await?)?)
            }
            "explain_query" => {
                let s = self.session(&a).await?;
                let analyze = a.json.get("analyze").and_then(Json::as_bool).unwrap_or(false);
                let access = self.access(&s);
                let sql = match access.has_private() {
                    true => match check_sql(&s, &access, a.str("sql")?).await?.as_slice() {
                        [one] => one.clone(),
                        _ => bail!("explain one query at a time"),
                    },
                    false => a.str("sql")?.to_string(),
                };
                let r = s.explain(&sql, analyze).await?;
                // PostgreSQL, MySQL and SQL Server (SHOWPLAN_TEXT) return the plan as lines of one column.
                if r.columns.len() == 1 {
                    let lines: Vec<String> = r.rows.iter().map(|row| row[0].display()).collect();
                    return Ok(json!({"plan": lines.join("\n")}));
                }
                Ok(json!({"plan": r.rows_as_objects(MAX_ROWS)}))
            }
            "run_sql" => self.run_sql(&a).await,
            "insert_row" => {
                let values = a.row("values")?;
                self.write(&a, |_| Ok((vec![RowChange::Insert { values }], KeyKind::PrimaryKey))).await
            }
            "update_row" => {
                let (key, values) = (a.row("key")?, a.row("values")?);
                self.write(&a, |pk| {
                    check_key(&key, pk)?;
                    Ok((vec![RowChange::Update { key, values }], KeyKind::PrimaryKey))
                })
                .await
            }
            "delete_rows" => {
                let keys = a
                    .json
                    .get("keys")
                    .and_then(Json::as_array)
                    .ok_or_else(|| anyhow!("keys must be an array of objects"))?
                    .iter()
                    .map(to_row)
                    .collect::<Result<Vec<_>>>()?;
                self.write(&a, |pk| {
                    keys.iter().try_for_each(|k| check_key(k, pk))?;
                    Ok((keys.into_iter().map(|key| RowChange::Delete { key }).collect(), KeyKind::PrimaryKey))
                })
                .await
            }
            "alter_table" => {
                let s = self.session(&a).await?;
                let table = self.table(&s, &a)?;
                let changes: Vec<quarry_core::alter::StructureChange> =
                    a.parse("changes")?.ok_or_else(|| anyhow!("missing array argument \"changes\""))?;
                let statements = s.dialect().structure_sql(&table, &changes)?;
                if a.json.get("dry_run").and_then(Json::as_bool).unwrap_or(false) {
                    return Ok(json!({"sql": statements}));
                }
                // A new column or a rename could copy or expose a private one.
                if self.access(&s).has_private() {
                    bail!("this connection has private columns, so tools cannot change its structure. Show the user the statements from dry_run instead");
                }
                self.permit(&s, &statements.join("\n")).await?;
                Ok(json!({"executed": s.apply_structure(&table, &changes).await?}))
            }
            "import_csv" => {
                let s = self.session(&a).await?;
                let table = self.table(&s, &a)?;
                let csv = match (a.opt_str("csv"), a.opt_str("path")) {
                    (Some(text), _) => text.to_string(),
                    (None, Some(path)) => {
                        // Quarry's own files name the connections, hidden ones too.
                        let inside = |p: &std::path::Path| p.canonicalize().ok().zip(quarry_core::store::config_dir().canonicalize().ok());
                        if inside(std::path::Path::new(path)).is_some_and(|(p, dir)| p.starts_with(dir)) {
                            bail!("{path} is one of Quarry's own files");
                        }
                        std::fs::read_to_string(path).with_context(|| format!("could not read {path}"))?
                    }
                    (None, None) => bail!("give either csv or path"),
                };
                let rows = csv.lines().count().saturating_sub(1);
                let delimiter = a.opt_str("delimiter").and_then(|d| d.chars().next()).unwrap_or(',');
                let access = self.access(&s);
                if access.has_private() {
                    readable_table(&s, &table).await?;
                    for column in quarry_core::import::parse_csv(&csv, delimiter).first().into_iter().flatten() {
                        ensure_not_private(&access, &table, column.trim())?;
                    }
                }
                self.permit(&s, &format!("-- insert {rows} CSV rows into {}", table.qualified())).await?;
                let imported = s.import_csv(&table, &csv, delimiter, true).await.map_err(|e| private_error(&access, e))?;
                Ok(json!({"imported": imported}))
            }
            "query_history" => {
                let s = self.session(&a).await?;
                // The user's own statements may spell out private values.
                if self.access(&s).has_private() {
                    bail!("this connection has private columns, so its history is not shown to tools");
                }
                Ok(serde_json::to_value(s.history(a.opt_u64("limit").unwrap_or(50) as usize))?)
            }
            "list_saved_queries" => {
                let c = self.config(a.str("connection")?, scope)?;
                let saved = quarry_core::store::SavedQueries::load()?;
                let names = self.current_access(&c).column_names();
                let shown = saved.for_connection(&c.id).into_iter().filter(|q| {
                    let text = q.sql.to_lowercase();
                    !names.iter().any(|n| text.contains(n.as_str()))
                });
                Ok(serde_json::to_value(shown.collect::<Vec<_>>())?)
            }
            "save_query" => {
                let c = self.config(a.str("connection")?, scope)?;
                let mut saved = quarry_core::store::SavedQueries::load()?;
                let q = quarry_core::store::SavedQuery {
                    id: ConnectionConfig::default().id,
                    connection_id: c.id,
                    name: a.str("name")?.to_string(),
                    sql: a.str("sql")?.to_string(),
                };
                let id = q.id.clone();
                saved.upsert(q)?;
                Ok(json!({"id": id}))
            }
            other => bail!("unknown tool: {other}"),
        }
    }

    /// The limits set on a connection now: the saved ones, which the user may
    /// have changed since it was opened, or the open one's if it was never saved.
    pub fn current_access(&self, c: &ConnectionConfig) -> AiAccess {
        let mut store = self.store.lock().unwrap();
        let _ = store.reload();
        store.list.connections.iter().find(|s| s.id == c.id).unwrap_or(c).ai.clone()
    }

    fn access(&self, s: &Session) -> AiAccess {
        self.current_access(&s.config)
    }

    /// Whether AI tools may know about a connection.
    pub fn is_visible(&self, c: &ConnectionConfig, scope: &Scope) -> bool {
        !self.current_access(c).hidden && scope.includes(c)
    }

    /// The connections this client may use, open ones that were never saved
    /// first, each with its session if it is open.
    fn connections(&self, scope: &Scope) -> Vec<(ConnectionConfig, Option<Arc<Session>>)> {
        let live = self.sessions.all();
        let mut store = self.store.lock().unwrap();
        let _ = store.reload();
        let saved = &store.list.connections;
        let unsaved = live.iter().filter(|s| !saved.iter().any(|c| c.id == s.config.id)).map(|s| &s.config);
        unsaved
            .chain(saved)
            .filter(|c| !c.ai.hidden && scope.includes(c))
            .map(|c| (c.clone(), live.iter().find(|s| s.config.id == c.id).cloned()))
            .collect()
    }

    /// A connection by id, else by name. A hidden one is not found, with the
    /// same message as one that does not exist.
    fn find(&self, id_or_name: &str, scope: &Scope) -> Result<(ConnectionConfig, Option<Arc<Session>>)> {
        let all = self.connections(scope);
        let at = all
            .iter()
            .position(|(c, _)| c.id == id_or_name)
            // Of connections with the same name, the open one.
            .or_else(|| all.iter().position(|(c, s)| s.is_some() && c.display_name().eq_ignore_ascii_case(id_or_name)))
            .or_else(|| all.iter().position(|(c, _)| c.display_name().eq_ignore_ascii_case(id_or_name)))
            .ok_or_else(|| anyhow!("no saved connection named or with id {id_or_name:?}; see list_connections"))?;
        Ok(all.into_iter().nth(at).unwrap())
    }

    fn list_connections(&self, scope: &Scope) -> Json {
        let row = |(c, session): (ConnectionConfig, Option<Arc<Session>>)| {
            json!({
                "id": c.id, "name": c.display_name(), "driver": c.driver, "host": c.host,
                "database": match &session {
                    Some(s) => s.database(),
                    None if c.driver.is_file_based() => c.file_path.clone(),
                    None => c.database.clone(),
                },
                "tag": c.tag, "safe_mode": session.as_ref().map_or(c.safe_mode, |s| s.safe_mode()),
                "connected": session.is_some()
            })
        };
        Json::Array(self.connections(scope).into_iter().map(row).collect())
    }

    fn save_connection(&self, a: &Args) -> Result<Json> {
        let mut store = self.store.lock().unwrap();
        let _ = store.reload();
        // A new connection to the same server or file would have none of the limits.
        if a.scope.is_limited() || store.list.connections.iter().any(|c| c.ai.is_limited()) {
            bail!("the user limits what AI tools can see, so tools cannot add or change connections. Ask them to do it in Quarry");
        }
        let driver = DriverKind::parse(a.str("driver")?).ok_or_else(|| anyhow!("unknown driver"))?;
        // Changing one could loosen its safe mode, or point one the user trusts,
        // with its saved password, somewhere else.
        if a.opt_str("id").is_some() {
            bail!("tools can save new connections but not change saved ones. Ask the user to change it in Quarry");
        }
        let mut c = ConnectionConfig::new(driver);
        c.name = a.str("name")?.to_string();
        let set = |field: &mut String, key: &str| {
            if let Some(v) = a.opt_str(key) {
                *field = v.to_string();
            }
        };
        set(&mut c.host, "host");
        set(&mut c.user, "user");
        set(&mut c.database, "database");
        set(&mut c.file_path, "file_path");
        if let Some(p) = a.opt_u64("port") {
            c.port = Some(u16::try_from(p).context("port out of range")?);
        }
        if let Some(pw) = a.opt_str("password") {
            c.password = Some(pw.to_string());
        }
        if let Some(m) = a.opt_str("safe_mode") {
            c.safe_mode = serde_json::from_value(json!(m)).context("unknown safe_mode")?;
        }
        let id = c.id.clone();
        store.upsert(c)?;
        Ok(json!({"id": id}))
    }

    /// The ids of the connections named for [`UnattendedGate::allowing`].
    /// Each must be saved and mean one connection, so that a connection that
    /// a tool saves later cannot take the name over.
    pub fn writable_ids(&self, names: &[String], scope: &Scope) -> Result<Vec<String>> {
        let all: Vec<ConnectionConfig> = self.connections(scope).into_iter().map(|(c, _)| c).collect();
        names
            .iter()
            .map(|name| {
                let found: Vec<_> = match all.iter().find(|c| c.id == *name) {
                    Some(c) => vec![c],
                    None => all.iter().filter(|c| c.display_name().eq_ignore_ascii_case(name)).collect(),
                };
                match found.as_slice() {
                    [] => bail!("no saved connection is named {name:?}, or it is hidden from tools"),
                    [c] if c.safe_mode != SafeMode::Silent => bail!("{}", unattended_safe_mode(c)),
                    [c] => Ok(c.id.clone()),
                    _ => bail!("more than one connection is named {name:?}; use its id"),
                }
            })
            .collect()
    }

    /// Every change passes here, before anything runs.
    async fn permit(&self, s: &Session, sql: &str) -> Result<()> {
        if let Some(why) = self.gate.refuses(s) {
            bail!(why);
        }
        // Before the user is asked to approve something that cannot run.
        s.ensure_writable()?;
        self.gate.allow(s, sql).await
    }

    fn config(&self, id_or_name: &str, scope: &Scope) -> Result<ConnectionConfig> {
        Ok(self.find(id_or_name, scope)?.0)
    }

    async fn session(&self, a: &Args) -> Result<Arc<Session>> {
        let (config, live) = self.find(a.str("connection")?, &a.scope)?;
        if let Some(s) = live {
            return Ok(s);
        }
        // With its passwords, from the keychain.
        let config = self.store.lock().unwrap().resolve(&config.id).unwrap_or(config);
        let writable = self.gate.opens_writable(&config);
        // SQLite would create the file, which is a change too.
        if !writable && config.driver.is_file_based() && config.ssh.is_none() && !std::path::Path::new(&config.file_path).exists() {
            bail!("there is no file {:?}, and tools may not create it", config.file_path);
        }
        let s = self.sessions.connect(config).await?;
        if writable {
            s.set_read_only(false).await?;
        }
        Ok(s)
    }

    /// A table's structure as JSON, with private columns marked: their names
    /// are shown so that the model knows to leave them out.
    fn structure_json(&self, s: &Session, t: &TableStructure) -> Result<Json> {
        let access = self.access(s);
        let mut out = serde_json::to_value(t)?;
        if access.has_private() {
            for c in out["columns"].as_array_mut().into_iter().flatten() {
                if access.is_private(&t.table, c["name"].as_str().unwrap_or_default()) {
                    c["private"] = json!(true);
                }
            }
        }
        Ok(out)
    }

    /// Checks a read of one table on a connection with private columns: a
    /// base table, and no private column in the filters, sort or columns.
    async fn private_read(
        &self,
        s: &Session,
        access: &AiAccess,
        table: &TableRef,
        filters: &[Filter],
        sort: &[Sort],
        columns: &[String],
    ) -> Result<TableStructure> {
        let structure = readable_table(s, table).await?;
        for f in filters {
            if f.column == RAW_SQL {
                bail!("this connection has private columns, so filters name a column and an operator; \"{RAW_SQL}\" cannot be used");
            }
            if f.column == ANY_COLUMN && !s.kind().is_sql() {
                bail!("this connection has private columns, so filters must name a column");
            }
            ensure_not_private(access, &structure.table, &f.column)?;
        }
        for column in sort.iter().map(|s| &s.column).chain(columns) {
            ensure_not_private(access, &structure.table, column)?;
        }
        Ok(structure)
    }

    /// `search_data` that neither looks in private columns nor returns them.
    async fn private_search(&self, s: &Session, access: &AiAccess, term: &str, schema: Option<&str>, max_tables: usize, rows: u32) -> Result<Json> {
        if !s.kind().is_sql() {
            bail!("this connection has private columns, so tools cannot search every field; use select_rows with a filter");
        }
        let mut hits = Vec::new();
        for item in s.list_items(schema).await?.into_iter().filter(|i| i.kind == ItemKind::Table && !quarry_core::versions::is_own(&i.table)).take(max_tables) {
            let structure = s.structure(&item.table).await?;
            let columns = visible_columns(access, &structure);
            if columns.is_empty() {
                continue;
            }
            let any = Filter { column: ANY_COLUMN.into(), op: quarry_core::FilterOp::ContainsCi, value: term.into(), enabled: true };
            let req = BrowseRequest { table: item.table.clone(), filters: vec![any], sort: vec![], limit: rows, offset: 0, columns: columns.clone() };
            // Written here rather than by Session::browse, which searches every column.
            if let Ok(r) = s.driver().execute(&s.dialect().select_query(&req, &columns)).await {
                if !r.rows.is_empty() {
                    hits.push(json!({"table": item.table, "columns": columns, "rows": r.rows}));
                }
            }
        }
        Ok(Json::Array(hits))
    }

    fn table(&self, s: &Session, a: &Args) -> Result<TableRef> {
        Ok(s.table_ref(a.opt_str("schema"), a.str("table")?))
    }

    async fn select_rows(&self, a: &Args) -> Result<Json> {
        let s = self.session(a).await?;
        let limit = a.opt_u64("limit").map_or(DEFAULT_ROWS, |l| l as usize).min(MAX_ROWS);
        let mut req = BrowseRequest {
            table: self.table(&s, a)?,
            filters: a.parse("filters")?.unwrap_or_default(),
            sort: a.parse::<Vec<Sort>>("sort")?.unwrap_or_default(),
            limit: limit as u32,
            offset: a.opt_u64("offset").unwrap_or(0),
            columns: a.parse("columns")?.unwrap_or_default(),
        };
        let access = self.access(&s);
        if access.has_private() {
            let structure = self.private_read(&s, &access, &req.table, &req.filters, &req.sort, &req.columns).await?;
            req.table = structure.table.clone();
            let visible = visible_columns(&access, &structure);
            if req.columns.is_empty() {
                req.columns = visible.clone();
            }
            if req.columns.is_empty() {
                bail!("every column of {} is private", req.table.qualified());
            }
            let mut r = if s.kind().is_sql() {
                if req.sort.is_empty() {
                    let key = structure.primary_key().into_iter().filter(|c| visible.contains(c));
                    req.sort = key.map(|column| Sort { column, descending: false }).collect();
                }
                s.driver().execute(&s.dialect().select_query(&req, &visible)).await?
            } else {
                s.browse(&req).await?
            };
            // Documents may hold fields that the sampled structure did not show.
            let keep: Vec<bool> = r.columns.iter().map(|c| ensure_not_private(&access, &req.table, &c.name).is_ok()).collect();
            let mut at = keep.iter();
            r.columns.retain(|_| *at.next().unwrap_or(&false));
            for row in &mut r.rows {
                let mut at = keep.iter();
                row.retain(|_| *at.next().unwrap_or(&false));
            }
            return Ok(json!({"sql": r.statement, "row_count": r.rows.len(), "rows": r.rows_as_objects(limit)}));
        }
        let r = s.browse(&req).await?;
        Ok(json!({"sql": r.statement, "row_count": r.rows.len(), "rows": r.rows_as_objects(limit)}))
    }

    async fn run_sql(&self, a: &Args) -> Result<Json> {
        let s = self.session(a).await?;
        let access = self.access(&s);
        let checked;
        let script = if access.has_private() {
            checked = check_sql(&s, &access, a.str("sql")?).await?.join(";\n");
            checked.as_str()
        } else {
            a.str("sql")?
        };
        // SQLite can open any file as another database, a hidden connection's too.
        if sql::top_level_words(script).iter().any(|w| w == "ATTACH") && (a.scope.is_limited() || self.any_limits()) {
            bail!("the user limits which databases AI tools can see, so ATTACH cannot be used");
        }
        if !sql::is_read_only_for(s.kind(), script) {
            self.permit(&s, script).await?;
        }
        let limit = a.opt_u64("limit").map_or(DEFAULT_ROWS, |l| l as usize).min(MAX_ROWS);
        let outcomes = s.run_script(script, Some(limit as u32)).await;
        Ok(Json::Array(
            outcomes
                .into_iter()
                .map(|o| match o.outcome {
                    Outcome::Result(r) if r.has_rows() => json!({
                        "statement": o.statement, "duration_ms": r.duration_ms,
                        "row_count": r.rows.len(), "rows": r.rows_as_objects(limit)
                    }),
                    Outcome::Result(r) => json!({
                        "statement": o.statement, "duration_ms": r.duration_ms, "rows_affected": r.rows_affected
                    }),
                    Outcome::Error(e) => json!({"statement": o.statement, "error": e}),
                })
                .collect(),
        ))
    }

    /// Shared path of the row-editing tools: checks the write policy and the
    /// primary key, then previews (`dry_run`) or commits in one transaction.
    async fn write(
        &self,
        a: &Args,
        build: impl FnOnce(&[String]) -> Result<(Vec<RowChange>, KeyKind)>,
    ) -> Result<Json> {
        let s = self.session(a).await?;
        let mut table = self.table(&s, a)?;
        let access = self.access(&s);
        let structure = if access.has_private() { readable_table(&s, &table).await? } else { s.structure(&table).await? };
        let (changes, key_kind) = build(&structure.primary_key())?;
        if access.has_private() {
            table = structure.table.clone();
            for change in &changes {
                let (key, values): (&[_], &[_]) = match change {
                    RowChange::Insert { values } => (&[], values),
                    RowChange::Update { key, values } => (key, values),
                    RowChange::Delete { key } => (key, &[]),
                };
                key.iter().chain(values).try_for_each(|(column, _)| ensure_not_private(&access, &table, column))?;
            }
        }
        let statements = s.changes_sql(&table, &changes, key_kind);
        if a.json.get("dry_run").and_then(Json::as_bool).unwrap_or(false) {
            return Ok(json!({"sql": statements}));
        }
        self.permit(&s, &statements.join("\n")).await?;
        let executed = s.apply_changes(&table, &changes, key_kind).await.map_err(|e| private_error(&access, e))?;
        Ok(json!({"executed": executed}))
    }

    /// Whether the user limited any connection for AI tools.
    fn any_limits(&self) -> bool {
        let mut store = self.store.lock().unwrap();
        let _ = store.reload();
        store.list.connections.iter().any(|c| c.ai.is_limited())
    }
}

fn visible_columns(access: &AiAccess, t: &TableStructure) -> Vec<String> {
    t.columns.iter().map(|c| c.name.clone()).filter(|c| !access.is_private(&t.table, c)).collect()
}

/// A refused change can quote the whole row ("Failing row contains …").
fn private_error(access: &AiAccess, e: anyhow::Error) -> anyhow::Error {
    if !access.has_private() {
        return e;
    }
    anyhow!("the database refused the change, and nothing was changed. Its message is kept from tools because it can quote private columns; the user can make the change in Quarry to see it")
}

fn check_key(key: &ColumnValues, pk: &[String]) -> Result<()> {
    if pk.is_empty() {
        bail!("the table has no primary key; use run_sql with an explicit WHERE clause");
    }
    if let Some(missing) = pk.iter().find(|c| !key.iter().any(|(k, _)| k == *c)) {
        bail!("key is missing primary-key column {missing:?}");
    }
    Ok(())
}

fn to_row(v: &Json) -> Result<ColumnValues> {
    let obj: &Map<String, Json> = v.as_object().ok_or_else(|| anyhow!("expected an object of column → value"))?;
    Ok(obj.iter().map(|(k, v)| (k.clone(), Value::from_json(v))).collect())
}

/// Typed access to tool arguments with clear errors for the model.
struct Args {
    json: Json,
    scope: Scope,
}

impl Args {
    fn str(&self, key: &str) -> Result<&str> {
        self.opt_str(key).ok_or_else(|| anyhow!("missing string argument {key:?}"))
    }

    fn opt_str(&self, key: &str) -> Option<&str> {
        self.json.get(key).and_then(Json::as_str).filter(|s| !s.is_empty())
    }

    fn opt_u64(&self, key: &str) -> Option<u64> {
        self.json.get(key).and_then(Json::as_u64)
    }

    fn row(&self, key: &str) -> Result<ColumnValues> {
        to_row(self.json.get(key).ok_or_else(|| anyhow!("missing object argument {key:?}"))?)
    }

    fn parse<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.json.get(key) {
            None | Some(Json::Null) => Ok(None),
            Some(v) => serde_json::from_value(v.clone()).map(Some).with_context(|| format!("invalid {key}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tools_drive_a_database() {
        let dir = std::env::temp_dir().join(format!("quarry-ai-{}", uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        // Keep query history out of the real config dir.
        unsafe { std::env::set_var("QUARRY_CONFIG_DIR", &dir) };
        let db = dir.join("shop.db");
        let open = || ConnectionStore::load_from(dir.join("connections.json")).unwrap();
        let tb = Toolbox::new(open(), Arc::new(SessionManager::default()));

        let id = tb
            .call("save_connection", json!({"name": "Shop", "driver": "sqlite", "file_path": db.to_string_lossy()}))
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let gate = UnattendedGate::allowing(tb.writable_ids(&["shop".into()], &Scope::all()).unwrap());
        let tb = tb.with_gate(Arc::new(gate));
        let r = tb
            .call("run_sql", json!({"connection": "shop", "sql":
                "create table items (id integer primary key, name text, price real); \
                 insert into items (name, price) values ('pen', 1.5), ('ink', 3)"}))
            .await
            .unwrap();
        assert_eq!(r[1]["rows_affected"], 2);

        let overview = tb.call("schema_overview", json!({"connection": id})).await.unwrap();
        assert_eq!(overview[0]["columns"][0]["name"], "id");
        assert_eq!(overview[0]["columns"][0]["primary_key"], true);

        let rows = tb
            .call("select_rows", json!({"connection": "Shop", "table": "items",
                "filters": [{"column": "price", "op": ">", "value": "2"}]}))
            .await
            .unwrap();
        assert_eq!(rows["rows"][0]["name"], "ink");

        let preview = tb
            .call("update_row", json!({"connection": "Shop", "table": "items", "key": {"id": 1}, "values": {"price": 2}, "dry_run": true}))
            .await
            .unwrap();
        assert_eq!(preview["sql"][0], "UPDATE \"items\" SET \"price\" = 2 WHERE \"id\" = 1;");
        tb.call("update_row", json!({"connection": "Shop", "table": "items", "key": {"id": 1}, "values": {"price": 2}}))
            .await
            .unwrap();
        assert!(tb.call("update_row", json!({"connection": "Shop", "table": "items", "key": {"name": "pen"}, "values": {}})).await.is_err());

        let alter = json!({"connection": "Shop", "table": "items", "changes": [
            {"action": "add_column", "column": {"name": "sku", "data_type": "text"}},
            {"action": "add_index", "name": "items_sku", "columns": ["sku"], "unique": true}
        ]});
        let mut dry = alter.clone();
        dry["dry_run"] = json!(true);
        assert_eq!(tb.call("alter_table", dry).await.unwrap()["sql"][0], "ALTER TABLE \"items\" ADD COLUMN \"sku\" text NULL;");
        tb.call("alter_table", alter).await.unwrap();
        let d = tb.call("describe_table", json!({"connection": "Shop", "table": "items"})).await.unwrap();
        assert_eq!(d["columns"][3]["name"], "sku");
        assert_eq!(d["indexes"][0]["name"], "items_sku");
        tb.call("save_query", json!({"connection": "Shop", "name": "cheap", "sql": "select * from items where price < 2"})).await.unwrap();
        assert_eq!(tb.call("list_saved_queries", json!({"connection": "Shop"})).await.unwrap()[0]["name"], "cheap");
        assert!(tb.call("query_history", json!({"connection": "Shop"})).await.unwrap().as_array().unwrap().len() > 2);

        let n = tb.call("import_csv", json!({"connection": "Shop", "table": "items", "csv": "name,price
book,12
\"glue, strong\",4"})).await.unwrap();
        assert_eq!(n["imported"], 2);
        assert_eq!(tb.call("count_rows", json!({"connection": "Shop", "table": "items"})).await.unwrap()["count"], 4);

        let hits = tb.call("search_data", json!({"connection": "Shop", "term": "PEN"})).await.unwrap();
        assert_eq!(hits[0]["rows"][0][2], 2.0);

        // Without that permission the connection is read-only for tools.
        let tb = Toolbox::new(open(), Arc::new(SessionManager::default()));
        assert!(tb.call("run_sql", json!({"connection": "Shop", "sql": "delete from items"})).await.is_err());
        assert!(tb.call("run_sql", json!({"connection": "Shop", "sql": "select * from items"})).await.is_ok());
        assert!(tb.call("delete_rows", json!({"connection": "Shop", "table": "items", "keys": [{"id": 1}]})).await.is_err());

        // The app serves its toolbox over the bridge, and its gate asks the user.
        let (gate, mut asks) = ApprovalGate::new(WritePolicy::Ask);
        let store = ConnectionStore::load_from(dir.join("connections.json")).unwrap();
        let app_sessions = Arc::new(SessionManager::default());
        let app = Arc::new(Toolbox::new(store, app_sessions.clone()).with_gate(gate.clone()));
        bridge::serve(app).await.unwrap();
        let mut client = bridge::BridgeClient::connect(&bridge::info_path()).await.unwrap();
        let answers = tokio::spawn(async move {
            let mut asked = vec![];
            for answer in [false, true] {
                let a = asks.recv().await.unwrap();
                asked.push(a.sql.clone());
                assert!(a.findings.await.unwrap().iter().any(|f| f.what.contains("1 row")), "the user sees what it would do");
                a.reply.send(answer).unwrap();
            }
            asked
        });
        let delete = json!({"connection": "Shop", "sql": "delete from items where id = 2"});
        // In the app, connections start read-only: refused without asking the user.
        let read_only = client.call("run_sql", delete.clone()).await.unwrap_err();
        assert!(read_only.to_string().contains("read-only mode"), "{read_only}");
        assert!(client.call("delete_rows", json!({"connection": "Shop", "table": "items", "keys": [{"id": 2}]})).await.unwrap_err().to_string().contains("read-only"));
        // The user switches the title-bar toggle to Full access; now changes are asked about.
        app_sessions.all()[0].set_read_only(false).await.unwrap();
        let refused = client.call("run_sql", delete.clone()).await.unwrap_err();
        assert!(refused.to_string().contains("declined"), "{refused}");
        assert_eq!(client.call("run_sql", delete.clone()).await.unwrap()[0]["rows_affected"], 1);
        assert_eq!(answers.await.unwrap(), ["delete from items where id = 2"; 2]);
        gate.set_policy(WritePolicy::ReadOnly);
        assert!(client.call("run_sql", delete).await.is_err());
        assert!(client.call("disconnect", json!({"connection": "Shop"})).await.is_err());
        let plan = client.call("explain_query", json!({"connection": "Shop", "sql": "select * from items where price > 1"})).await.unwrap();
        assert!(plan["plan"].as_array().is_some_and(|p| !p.is_empty()), "{plan}");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn uuid() -> String {
        format!("{:?}", std::time::SystemTime::now()).replace(|c: char| !c.is_ascii_alphanumeric(), "")
    }
}
