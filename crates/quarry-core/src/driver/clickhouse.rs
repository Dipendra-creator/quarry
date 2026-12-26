//! ClickHouse over its HTTP interface.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use async_trait::async_trait;

use super::Driver;
use crate::model::{ConnectionConfig, DriverKind, SslMode};
use crate::query::{QueryResult, ResultColumn};
use crate::schema::{ColumnInfo, IndexInfo, Item, ItemKind, TableRef, TableStructure};
use crate::sql::Dialect;
use crate::value::Value;

pub struct ChDriver {
    http: reqwest::Client,
    url: String,
    user: String,
    password: String,
    database: Mutex<String>,
    /// SET and temporary tables live in it. The server takes one query of a
    /// session at a time.
    session: String,
    busy: tokio::sync::Mutex<()>,
    queries: AtomicU64,
    read_only: AtomicBool,
    /// The user may not change settings, so none are sent.
    plain: bool,
}

/// How values come back, so that none loses digits.
const SETTINGS: [(&str, &str); 7] = [
    ("wait_end_of_query", "1"),
    ("output_format_json_quote_64bit_integers", "1"),
    ("output_format_json_quote_decimals", "1"),
    ("output_format_json_quote_denormals", "1"),
    ("date_time_output_format", "simple"),
    // Dates as files hold them: with a T, a Z or a zone.
    ("date_time_input_format", "best_effort"),
    // A query that only reads ends when nobody waits for it any more.
    ("cancel_http_readonly_queries_on_client_close", "1"),
];
const FORMAT: &str = "JSONCompactEachRowWithNamesAndTypes";
const SYSTEM_DATABASES: [&str; 3] = ["system", "INFORMATION_SCHEMA", "information_schema"];

impl ChDriver {
    pub async fn connect(cfg: &ConnectionConfig, database: Option<&str>) -> Result<Self> {
        let port = cfg.port_or_default();
        let secure = match cfg.ssl_mode {
            SslMode::Disable => false,
            // The ports that ClickHouse and its cloud use for HTTPS.
            SslMode::Prefer => matches!(port, 8443 | 443),
            _ => true,
        };
        let verify = matches!(cfg.ssl_mode, SslMode::VerifyCa | SslMode::VerifyFull);
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .danger_accept_invalid_certs(!verify)
            .danger_accept_invalid_hostnames(cfg.ssl_mode != SslMode::VerifyFull)
            .build()?;
        let host = if cfg.host.contains(':') && !cfg.host.starts_with('[') { format!("[{}]", cfg.host) } else { cfg.host.clone() };
        let db = database.unwrap_or(&cfg.database);
        let mut me = Self {
            http,
            url: format!("http{}://{host}:{port}/", if secure { "s" } else { "" }),
            user: cfg.user.clone(),
            password: cfg.password.clone().unwrap_or_default(),
            database: Mutex::new(db.to_string()),
            session: ConnectionConfig::default().id,
            busy: Default::default(),
            queries: AtomicU64::default(),
            read_only: AtomicBool::new(false),
            plain: false,
        };
        if let Err(e) = me.send("SELECT 1", None, true).await {
            // 164: READONLY. Such a user can still look.
            if !e.to_string().contains("Code: 164") {
                return Err(e.context("could not connect to ClickHouse"));
            }
            me.plain = true;
            me.send("SELECT 1", None, true).await.context("could not connect to ClickHouse")?;
        }
        Ok(me)
    }

    /// Sends one statement; the answer's format, rows written and text.
    async fn send(&self, sql: &str, query_id: Option<&str>, read_only: bool) -> Result<(String, Option<u64>, String)> {
        let mut params: Vec<(&str, String)> = vec![("default_format", FORMAT.into())];
        let database = self.database.lock().unwrap().clone();
        if !database.is_empty() {
            params.push(("database", database));
        }
        if let Some(id) = query_id {
            params.extend([("query_id", id.to_string()), ("session_id", self.session.clone()), ("session_timeout", "3600".into())]);
        }
        if !self.plain {
            params.extend(SETTINGS.map(|(k, v)| (k, v.to_string())));
            // Settings can still change, data cannot.
            if read_only {
                params.push(("readonly", "2".into()));
            }
        }
        let url = reqwest::Url::parse_with_params(&self.url, &params).context("the host is not a valid address")?;
        let r = self
            .http
            .post(url)
            .header("X-ClickHouse-User", &self.user)
            .header("X-ClickHouse-Key", &self.password)
            .body(sql.to_string())
            .send()
            .await
            .map_err(|e| {
                // The address holds nothing secret, but it is long and says nothing.
                let e = e.without_url();
                let mut why: &dyn std::error::Error = &e;
                while let Some(deeper) = why.source() {
                    why = deeper;
                }
                anyhow!("{why}")
            })?;
        let header = |name: &str| r.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let ok = r.status().is_success();
        let format = header("X-ClickHouse-Format").unwrap_or_default();
        let written = header("X-ClickHouse-Summary").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v["written_rows"].as_str()?.parse().ok());
        let status = r.status();
        let text = String::from_utf8_lossy(&r.bytes().await.map_err(|e| anyhow!("the answer broke off: {}", e.without_url()))?).into_owned();
        if !ok {
            let text = text.trim();
            if text.is_empty() {
                bail!("the server answered {status}");
            }
            bail!("{}", text.split(" (version ").next().unwrap_or(text));
        }
        Ok((format, written, text))
    }

    /// Rows for Quarry's own use, outside the session.
    async fn rows(&self, sql: &str) -> Result<Vec<Vec<Value>>> {
        Ok(parse(sql, &self.send(sql, None, true).await?.2)?.rows)
    }

    async fn lines(&self, sql: &str) -> Result<Vec<String>> {
        Ok(self.rows(sql).await?.into_iter().filter_map(|r| r.into_iter().next()).map(|v| text(&v)).collect())
    }

    fn lit(&self, s: &str) -> String {
        Dialect(DriverKind::ClickHouse).string_literal(s)
    }
}

fn text(v: &Value) -> String {
    v.as_edit_text().unwrap_or_default()
}

/// Reads lines of JSON arrays: names, types, then rows.
fn parse(sql: &str, body: &str) -> Result<QueryResult> {
    let mut lines = body.lines().filter(|l| !l.is_empty());
    let mut result = QueryResult { statement: sql.to_string(), ..Default::default() };
    let (Some(names), Some(types)) = (lines.next(), lines.next()) else { return Ok(result) };
    let (names, types): (Vec<String>, Vec<String>) = (serde_json::from_str(names)?, serde_json::from_str(types)?);
    let plain: Vec<String> = types.iter().map(|t| inner(t).to_string()).collect();
    result.columns = names.into_iter().zip(types).map(|(name, type_name)| ResultColumn { name, type_name }).collect();
    for line in lines {
        let row: Vec<serde_json::Value> = serde_json::from_str(line).context("the answer could not be read")?;
        result.rows.push(row.into_iter().zip(&plain).map(|(v, t)| cell(v, t)).collect());
    }
    Ok(result)
}

/// The type without `Nullable(…)` and `LowCardinality(…)`.
fn inner(mut t: &str) -> &str {
    for wrap in ["LowCardinality(", "Nullable("] {
        t = t.strip_prefix(wrap).and_then(|t| t.strip_suffix(')')).unwrap_or(t);
    }
    t
}

fn cell(v: serde_json::Value, kind: &str) -> Value {
    use serde_json::Value as Json;
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(b),
        Json::Number(n) => n.as_i64().map(Value::Int).or_else(|| n.as_f64().map(Value::Float)).unwrap_or(Value::Text(n.to_string())),
        Json::String(s) if kind.starts_with("Int") || kind.starts_with("UInt") => s.parse().map(Value::Int).unwrap_or(Value::Text(s)),
        Json::String(s) if kind.starts_with("Float") => s.parse().map(Value::Float).unwrap_or(Value::Text(s)),
        Json::String(s) => Value::Text(s),
        // Arrays, maps and tuples.
        other => Value::Text(other.to_string()),
    }
}

/// `USE x`, which each request has to say again.
fn used_database(sql: &str) -> Option<String> {
    let rest = sql.trim().trim_end_matches(';').trim();
    let (word, name) = rest.split_once(char::is_whitespace)?;
    let name = name.trim();
    (word.eq_ignore_ascii_case("use") && !name.contains(char::is_whitespace)).then(|| name.trim_matches(['`', '"']).to_string())
}

#[async_trait]
impl Driver for ChDriver {
    fn kind(&self) -> DriverKind {
        DriverKind::ClickHouse
    }

    async fn server_version(&self) -> Result<String> {
        Ok(self.lines("SELECT version()").await?.pop().unwrap_or_default())
    }

    async fn current_database(&self) -> Result<String> {
        Ok(self.lines("SELECT currentDatabase()").await?.pop().unwrap_or_default())
    }

    async fn list_databases(&self) -> Result<Vec<String>> {
        let mut all = self.lines("SELECT name FROM system.databases ORDER BY name").await?;
        // Its own come last.
        all.sort_by_key(|n| SYSTEM_DATABASES.contains(&n.as_str()));
        Ok(all)
    }

    async fn use_database(&self, name: &str) -> Result<()> {
        if self.rows(&format!("SELECT 1 FROM system.databases WHERE name = {}", self.lit(name))).await?.is_empty() {
            bail!("there is no database {name}");
        }
        *self.database.lock().unwrap() = name.to_string();
        Ok(())
    }

    async fn list_schemas(&self, _include_system: bool) -> Result<Vec<String>> {
        Ok(vec![])
    }

    async fn list_items(&self, schema: Option<&str>) -> Result<Vec<Item>> {
        let db = schema.map_or("currentDatabase()".to_string(), |s| self.lit(s));
        // A view's own storage is called .inner…
        let sql = format!("SELECT name, engine, comment FROM system.tables WHERE database = {db} AND NOT is_temporary AND name NOT LIKE '.inner%' ORDER BY name");
        let mut items: Vec<Item> = self
            .rows(&sql)
            .await?
            .iter()
            .map(|r| Item {
                table: TableRef::new(None, &text(&r[0])),
                kind: match text(&r[1]).as_str() {
                    "MaterializedView" => ItemKind::MaterializedView,
                    e if e.ends_with("View") => ItemKind::View,
                    _ => ItemKind::Table,
                },
                comment: Some(text(&r[2])).filter(|c| !c.is_empty()),
            })
            .collect();
        let functions = self.lines("SELECT name FROM system.functions WHERE origin = 'SQLUserDefined' ORDER BY name").await.unwrap_or_default();
        items.extend(functions.iter().map(|f| Item { table: TableRef::new(None, f), kind: ItemKind::Function, comment: None }));
        Ok(items)
    }

    async fn structure(&self, t: &TableRef) -> Result<TableStructure> {
        let (db, name) = (t.schema.as_deref().map_or("currentDatabase()".to_string(), |s| self.lit(s)), self.lit(&t.name));
        let at = format!("database = {db} AND table = {name}");
        let columns = self
            .rows(&format!("SELECT name, type, default_kind, default_expression, comment, is_in_sorting_key, is_in_partition_key FROM system.columns WHERE {at} ORDER BY position"))
            .await
            .with_context(|| format!("could not read columns of {}", t.qualified()))?
            .iter()
            .map(|r| {
                let data_type = text(&r[1]);
                let (kind, expression) = (text(&r[2]), text(&r[3]));
                let mut notes = vec![];
                if !matches!(kind.as_str(), "" | "DEFAULT") {
                    notes.push(format!("{} {expression}", kind.to_lowercase()));
                }
                if r[5] == Value::Int(1) {
                    notes.push("sorting key".into());
                }
                if r[6] == Value::Int(1) {
                    notes.push("partition key".into());
                }
                ColumnInfo {
                    name: text(&r[0]),
                    nullable: data_type.contains("Nullable("),
                    data_type,
                    default: Some(expression).filter(|_| kind == "DEFAULT"),
                    comment: Some(text(&r[4])).filter(|c| !c.is_empty()),
                    // Its primary key does not make a row unique, so it is not one to Quarry.
                    primary_key: false,
                    extra: Some(notes.join(", ")).filter(|n| !n.is_empty()),
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>();
        if columns.is_empty() {
            bail!("could not read columns of {}", t.qualified());
        }
        let mut indexes = vec![];
        for r in self.rows(&format!("SELECT sorting_key, primary_key FROM system.tables WHERE database = {db} AND name = {name}")).await? {
            let (sorting, primary) = (text(&r[0]), text(&r[1]));
            if !sorting.is_empty() {
                indexes.push(IndexInfo { name: "ORDER BY".into(), columns: vec![sorting], method: Some("sorting key".into()), ..Default::default() });
            }
            if !primary.is_empty() {
                indexes.push(IndexInfo { name: "PRIMARY KEY".into(), columns: vec![primary], method: Some("sparse, not unique".into()), ..Default::default() });
            }
        }
        for r in self.rows(&format!("SELECT name, expr, type_full FROM system.data_skipping_indices WHERE {at}")).await.unwrap_or_default() {
            indexes.push(IndexInfo { name: text(&r[0]), columns: vec![text(&r[1])], method: Some(text(&r[2])), ..Default::default() });
        }
        Ok(TableStructure { table: t.clone(), columns, indexes, foreign_keys: vec![] })
    }

    async fn ddl(&self, item: &Item) -> Result<String> {
        if item.kind == ItemKind::Function {
            let all = self.lines(&format!("SELECT create_query FROM system.functions WHERE name = {}", self.lit(item.name()))).await?;
            return all.into_iter().next().map(|s| format!("{s};")).context("the function is gone");
        }
        let all = self.lines(&format!("SHOW CREATE TABLE {}", Dialect(DriverKind::ClickHouse).table(&item.table))).await?;
        Ok(format!("{};", all.join("\n")))
    }

    async fn all_columns(&self, schema: Option<&str>) -> Result<Vec<(String, String, String)>> {
        let db = schema.map_or("currentDatabase()".to_string(), |s| self.lit(s));
        let rows = self.rows(&format!("SELECT table, name, type FROM system.columns WHERE database = {db} AND table NOT LIKE '.inner%' ORDER BY table, position")).await?;
        Ok(rows.iter().map(|r| (text(&r[0]), text(&r[1]), text(&r[2]))).collect())
    }

    async fn execute(&self, sql: &str) -> Result<QueryResult> {
        if let Some(name) = used_database(sql) {
            self.use_database(&name).await?;
            return Ok(QueryResult { statement: sql.to_string(), ..Default::default() });
        }
        let start = Instant::now();
        let (format, written, body) = match self.busy.try_lock() {
            // While a query runs, others that only read go beside it. They
            // miss what SET said, but do not have to wait.
            Err(_) if crate::sql::is_read_only_for(DriverKind::ClickHouse, sql) => self.send(sql, None, true).await?,
            turn => {
                let _turn = match turn {
                    Ok(t) => t,
                    Err(_) => self.busy.lock().await,
                };
                let id = format!("{}-{}", self.session, self.queries.fetch_add(1, Ordering::SeqCst) + 1);
                self.send(sql, Some(&id), self.read_only.load(Ordering::SeqCst)).await?
            }
        };
        let mut result = if format == FORMAT {
            parse(sql, &body)?
        } else if body.trim().is_empty() {
            QueryResult { statement: sql.to_string(), rows_affected: written.filter(|n| *n > 0), ..Default::default() }
        } else {
            // The query named a FORMAT of its own.
            QueryResult {
                statement: sql.to_string(),
                columns: vec![ResultColumn { name: if format.is_empty() { "Answer".into() } else { format }, type_name: "text".into() }],
                rows: vec![vec![Value::Text(body)]],
                ..Default::default()
            }
        };
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }

    async fn execute_batch(&self, statements: &[String]) -> Result<()> {
        // It has no transactions, so what ran before an error stays.
        for s in statements {
            self.execute(s).await.with_context(|| s.clone())?;
        }
        Ok(())
    }

    async fn set_read_only(&self, on: bool) -> Result<()> {
        self.read_only.store(on, Ordering::SeqCst);
        Ok(())
    }

    async fn cancel(&self) -> Result<bool> {
        if self.plain {
            return Ok(false);
        }
        let id = format!("{}-{}", self.session, self.queries.load(Ordering::SeqCst));
        self.send(&format!("KILL QUERY WHERE query_id = {}", self.lit(&id)), None, false).await.map(|_| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_values() {
        let r = parse("", "[\"a\",\"b\",\"c\",\"d\",\"e\"]\n[\"UInt64\",\"Nullable(String)\",\"Array(UInt8)\",\"LowCardinality(Nullable(Float64))\",\"Bool\"]\n[\"18446744073709551615\",null,[1,2],\"nan\",true]\n[\"5\",\"x\\ny\",[],1.5,false]\n").unwrap();
        assert_eq!(r.rows[0][..3], [Value::Text("18446744073709551615".into()), Value::Null, Value::Text("[1,2]".into())]);
        assert!(matches!(r.rows[0][3], Value::Float(f) if f.is_nan()) && r.rows[0][4] == Value::Bool(true));
        assert_eq!(r.rows[1][..2], [Value::Int(5), Value::Text("x\ny".into())]);
        assert_eq!((used_database("use `my db`;"), used_database("USE logs ;"), used_database("USER x")), (None, Some("logs".into()), None));
    }
}
