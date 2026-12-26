//! What a statement would do to a database in use: which rows it changes, what
//! it locks and for how long, and who it would wait for. Only reads.
//!
//! The rules follow the manuals of PostgreSQL, MySQL, MariaDB, SQL Server and
//! SQLite. What they do not cover is said, not guessed.

use std::time::Duration;

use serde::Serialize;
use sqlparser::ast::{AlterColumnOperation, AlterTable, AlterTableOperation, ColumnDef, CreateIndex, Delete, FromTable, ObjectName, ObjectType, Statement, TableFactor, TableWithJoins, Update};
use sqlparser::dialect::{Dialect as Grammar, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;

use crate::model::DriverKind;
use crate::schema::TableRef;
use crate::session::Session;
use crate::sql;
use crate::value::Value;

/// Rows above which work that locks a table is felt.
const MANY_ROWS: u64 = 100_000;
const MANY_BYTES: u64 = 100 << 20;
/// Rows from which a count could keep the connection busy, so it gets its own.
const COUNT_APART: u64 = 200_000;
const COUNT_SECONDS: u64 = 5;
/// Rows counted at most, to know how many a WHERE matches.
const COUNT_TO: u64 = 100_001;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Good to know.
    Info,
    /// Fine at a quiet hour.
    Care,
    /// Can stop an app that uses the table, or lose data.
    Danger,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Info => "Fine",
            Level::Care => "Take care",
            Level::Danger => "Risky",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub level: Level,
    /// The statement it is about.
    pub statement: String,
    pub what: String,
    /// Another way to the same end, as SQL or in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safer: Option<String>,
}

/// What the server knows of a table.
#[derive(Clone, Debug, Default)]
struct Facts {
    rows: Option<u64>,
    bytes: Option<u64>,
}

impl Facts {
    fn big(&self) -> bool {
        self.rows.is_none_or(|r| r >= MANY_ROWS) || self.bytes.is_some_and(|b| b >= MANY_BYTES)
    }

    fn text(&self) -> String {
        let rows = match self.rows {
            Some(1) => "1 row".to_string(),
            Some(r) => format!("about {}", crate::chart::count(r as u64, "row")),
            None => return "of unknown size".into(),
        };
        match self.bytes {
            Some(b) if b >= 1 << 20 => format!("{rows}, {} MB", crate::chart::full((b >> 20) as f64)),
            _ => rows,
        }
    }
}

/// How a change holds the table while it works.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// Nobody reads or writes until it is done.
    Everything,
    /// Reads go on; writes wait until it is done.
    Writes,
}

/// The table a SELECT reads, when it is the only one.
pub fn table_of(kind: DriverKind, statement: &str) -> Option<TableRef> {
    let mut parsed = Parser::parse_sql(grammar(kind).as_ref(), statement).ok()?;
    match (parsed.pop()?, parsed.is_empty()) {
        (Statement::Query(q), true) => match *q.body {
            sqlparser::ast::SetExpr::Select(s) => only_table(&s.from).and_then(table_ref),
            _ => None,
        },
        _ => None,
    }
}

struct Check<'a> {
    session: &'a Session,
    statement: String,
    version: (u32, u32, u32),
    out: Vec<Finding>,
}

fn version(text: &str) -> (u32, u32, u32) {
    let start = text.find(|c: char| c.is_ascii_digit()).unwrap_or(text.len());
    let mut parts = text[start..].split(|c: char| !c.is_ascii_digit()).map(|p| p.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next())
}

pub(crate) fn grammar(kind: DriverKind) -> Box<dyn Grammar> {
    match kind {
        DriverKind::MySql | DriverKind::MariaDb | DriverKind::TiDb => Box::new(MySqlDialect {}),
        DriverKind::SqlServer => Box::new(MsSqlDialect {}),
        DriverKind::Sqlite => Box::new(SQLiteDialect {}),
        _ => Box::new(PostgreSqlDialect {}),
    }
}

/// Looks at every statement of `script`. Reads give no findings.
pub async fn assess(session: &Session, script: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    if !session.kind().is_relational() {
        return out;
    }
    for s in sql::split_for(session.kind(), script) {
        if sql::is_read_only_for(session.kind(), &s.text) {
            continue;
        }
        let mut c = Check { session, statement: s.text.clone(), version: version(&session.server_version), out: vec![] };
        c.statement().await;
        c.out.sort_by_key(|f| std::cmp::Reverse(f.level));
        out.append(&mut c.out);
    }
    out
}

pub(crate) fn table_ref(name: &ObjectName) -> Option<TableRef> {
    let parts: Vec<String> = name.0.iter().filter_map(|p| p.as_ident()).map(|i| i.value.clone()).collect();
    match parts.as_slice() {
        [t] => Some(TableRef::new(None, t)),
        [.., s, t] => Some(TableRef::new(Some(s), t)),
        [] => None,
    }
}

fn only_table(from: &[TableWithJoins]) -> Option<&ObjectName> {
    match from {
        [TableWithJoins { relation: TableFactor::Table { name, .. }, joins }] if joins.is_empty() => Some(name),
        _ => None,
    }
}

impl Check<'_> {
    fn add(&mut self, level: Level, what: impl Into<String>, safer: Option<String>) {
        self.out.push(Finding { level, statement: self.statement.clone(), what: what.into(), safer });
    }

    fn kind(&self) -> DriverKind {
        self.session.kind()
    }

    fn name(&self, t: &TableRef) -> String {
        self.session.dialect().table(t)
    }

    /// A changed schema stays changed on MySQL, whatever is open.
    fn no_way_back(&self) -> &'static str {
        let schema = !matches!(sql::first_keyword(&self.statement).to_uppercase().as_str(), "UPDATE" | "DELETE" | "WITH");
        let open = self.session.manual_commit() || self.session.transaction().is_some();
        if open && !(schema && self.kind().is_mysql()) {
            "You can roll it back until you commit."
        } else {
            "Quarry cannot undo it."
        }
    }

    async fn statement(&mut self) {
        let parsed = Parser::parse_sql(grammar(self.kind()).as_ref(), &self.statement).ok().and_then(|mut v| (v.len() == 1).then(|| v.remove(0)));
        let first = sql::first_keyword(&self.statement);
        match parsed {
            Some(Statement::Update(u)) => self.update(&u).await,
            Some(Statement::Delete(d)) => self.delete(&d).await,
            Some(Statement::AlterTable(a)) => self.alter(&a).await,
            Some(Statement::CreateIndex(i)) => self.create_index(&i).await,
            Some(Statement::Truncate(t)) => {
                for t in t.table_names.iter().filter_map(|t| table_ref(&t.name)) {
                    let f = self.facts(&t).await;
                    self.add(Level::Danger, format!("Deletes every row of {} ({}). {}", t.name, f.text(), self.no_way_back()), Some("Back the table up first.".into()));
                    self.waits(&t).await;
                }
            }
            Some(Statement::Drop { object_type, names, table, .. }) => self.drop(object_type, &names, table.as_ref()).await,
            Some(Statement::RenameTable(_)) => self.add(Level::Danger, "Apps that still use the old name fail as soon as this has run.", None),
            Some(Statement::Vacuum(v)) if v.full => self.add(Level::Danger, "VACUUM FULL writes the table anew. Nobody can read or write it until that is done.", Some("Plain VACUUM lets everyone work on.".into())),
            Some(Statement::Insert(_) | Statement::CreateTable(_) | Statement::CreateView { .. } | Statement::Set(_) | Statement::Vacuum(_)) => {}
            _ => match first.as_str() {
                "CLUSTER" | "REINDEX" if self.kind() == DriverKind::Postgres && !self.statement.to_uppercase().contains("CONCURRENTLY") => {
                    self.add(Level::Danger, format!("{first} keeps writes out of the table, and most reads too, until it is done."), (first == "REINDEX").then(|| "REINDEX ... CONCURRENTLY lets everyone work on.".into()))
                }
                "OPTIMIZE" => self.add(Level::Care, "Builds the table anew, which takes as long as the table is big.", None),
                "INSERT" | "CREATE" | "SET" | "USE" | "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "PRAGMA" | "COMMENT" | "GRANT" | "REVOKE" | "ANALYZE" | "VACUUM" => {}
                _ => self.add(Level::Care, "Quarry cannot read this kind of statement, so it cannot say what it would do.", None),
            },
        }
    }

    // ----- rows ------------------------------------------------------------

    async fn update(&mut self, u: &Update) {
        let table = only_table(std::slice::from_ref(&u.table)).and_then(table_ref);
        let from = u.table.to_string();
        let plain = u.from.is_none() && u.limit.is_none();
        self.rows("Changes", table, from, u.selection.as_ref().map(|s| s.to_string()), plain).await;
    }

    async fn delete(&mut self, d: &Delete) {
        let (FromTable::WithFromKeyword(from) | FromTable::WithoutKeyword(from)) = &d.from;
        let table = only_table(from).and_then(table_ref);
        let text = from.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", ");
        let plain = d.using.is_none() && d.tables.is_empty() && d.limit.is_none();
        self.rows("Deletes", table, text, d.selection.as_ref().map(|s| s.to_string()), plain).await;
    }

    /// `from`: the table as written, with its alias.
    async fn rows(&mut self, verb: &str, table: Option<TableRef>, from: String, filter: Option<String>, plain: bool) {
        let Some(table) = table.filter(|_| plain) else {
            return self.add(Level::Care, "It names more than one table or has a limit of its own, so Quarry did not count its rows.", None);
        };
        let facts = self.facts(&table).await;
        let Some(filter) = filter else {
            let what = format!("{verb} every row of {} ({}), because it has no WHERE. {}", table.name, facts.text(), self.no_way_back());
            return self.add(if facts.rows == Some(0) { Level::Info } else { Level::Danger }, what, Some("Add a WHERE, or back the table up first.".into()));
        };
        let matched = match facts.rows {
            Some(r) if r < COUNT_APART => self.count(self.session, &from, &filter).await,
            _ => self.count_apart(&from, &filter).await,
        };
        let of = facts.text();
        match matched {
            None => self.add(Level::Care, format!("Quarry could not count, in a few seconds, the rows it {} in {} ({of}).", verb.to_lowercase(), table.name), None),
            Some(0) => self.add(Level::Info, format!("Matches no row of {} now.", table.name), None),
            Some(n) if n >= COUNT_TO => self.add(
                Level::Danger,
                format!("{verb} more than {} rows of {} ({of}) in one go. {}", crate::chart::full((COUNT_TO - 1) as f64), table.name, self.hold_rows()),
                Some("Do it in parts, a few thousand rows at a time.".into()),
            ),
            Some(n) => {
                // Most of a table is seldom what was meant.
                let most = facts.rows.is_some_and(|r| r > 20 && n as f64 > r as f64 * 0.5);
                let level = if most { Level::Danger } else if n > 1000 { Level::Care } else { Level::Info };
                let note = if most { " That is more than half of the table." } else { "" };
                self.add(level, format!("{verb} {} {} of {} ({of}).{note}", crate::chart::full(n as f64), if n == 1 { "row" } else { "rows" }, table.name), None);
            }
        }
    }

    fn hold_rows(&self) -> &'static str {
        match self.kind() {
            DriverKind::Sqlite => "Nobody else can write to the file until it is done.",
            DriverKind::SqlServer => "SQL Server then locks the whole table until it is done.",
            _ => "Whoever changes one of those rows waits until it is done.",
        }
    }

    /// Rows that match, counted up to `COUNT_TO`.
    async fn count(&self, session: &Session, from: &str, filter: &str) -> Option<u64> {
        let sql = match self.kind() {
            // Without the hint it waits for whoever is changing the rows.
            DriverKind::SqlServer => format!("SELECT COUNT(*) FROM (SELECT TOP {COUNT_TO} 1 AS x FROM {from} WITH (NOLOCK) WHERE {filter}) q"),
            _ => format!("SELECT COUNT(*) FROM (SELECT 1 AS x FROM {from} WHERE {filter} LIMIT {COUNT_TO}) q"),
        };
        let r = session.read(&sql, None).await.ok()?;
        r.rows.first()?.first()?.display().parse::<f64>().ok().filter(|n| *n >= 0.).map(|n| n as u64)
    }

    /// Counts on a connection of its own that is given up after a few seconds,
    /// so that a table of any size is safe to ask about.
    async fn count_apart(&self, from: &str, filter: &str) -> Option<u64> {
        let config = crate::ConnectionConfig { database: self.session.database(), ..self.session.config.clone() };
        let count = async {
            let s = Session::connect(config).await.ok()?;
            if let Some(schema) = self.session.schema() {
                let _ = s.use_schema(&schema).await;
            }
            let stop = match self.kind() {
                DriverKind::Postgres | DriverKind::CockroachDb | DriverKind::YugabyteDb => format!("SET statement_timeout = '{COUNT_SECONDS}s'"),
                DriverKind::MySql | DriverKind::TiDb => format!("SET SESSION max_execution_time = {}", COUNT_SECONDS * 1000),
                DriverKind::MariaDb => format!("SET SESSION max_statement_time = {COUNT_SECONDS}"),
                _ => String::new(),
            };
            if !stop.is_empty() {
                s.driver().execute(&stop).await.ok()?;
            }
            self.count(&s, from, filter).await
        };
        tokio::time::timeout(Duration::from_secs(COUNT_SECONDS + 2), count).await.ok()?
    }

    // ----- the server's view -----------------------------------------------

    /// `'"public"."orders"'`, for the server's own lookups.
    fn text(&self, t: &TableRef) -> String {
        self.session.dialect().string_literal(&self.name(t))
    }

    async fn facts(&self, t: &TableRef) -> Facts {
        let d = self.session.dialect();
        let sql = match self.kind() {
            DriverKind::Postgres => format!("SELECT CASE WHEN reltuples < 0 THEN NULL ELSE reltuples::bigint END, pg_total_relation_size(oid) FROM pg_class WHERE oid = to_regclass({})", self.text(t)),
            DriverKind::MySql | DriverKind::MariaDb => format!(
                "SELECT table_rows, data_length + index_length FROM information_schema.tables WHERE table_name = {} AND table_schema = {}",
                d.string_literal(&t.name),
                t.schema.as_deref().map(|s| d.string_literal(s)).unwrap_or_else(|| "DATABASE()".into())
            ),
            DriverKind::SqlServer => format!(
                "SELECT SUM(CASE WHEN index_id IN (0, 1) THEN row_count ELSE 0 END), SUM(reserved_page_count) * 8192 FROM sys.dm_db_partition_stats WHERE object_id = OBJECT_ID({})",
                self.text(t)
            ),
            _ => String::new(),
        };
        let mut f = Facts::default();
        if !sql.is_empty() {
            if let Some(row) = self.session.read(&sql, None).await.ok().and_then(|r| r.rows.into_iter().next()) {
                let n = |v: Option<&Value>| v.and_then(|v| v.display().parse::<f64>().ok()).map(|n| n as u64);
                (f.rows, f.bytes) = (n(row.first()), n(row.get(1)));
            }
        }
        // An estimate can be missing or, for a small table, plainly wrong.
        if f.rows.is_none_or(|r| r < 10_000) {
            let from = self.name(t);
            f.rows = self.count(self.session, &from, "1 = 1").await.filter(|n| *n < COUNT_TO || f.rows.is_none()).or(f.rows);
        }
        f
    }

    /// Transactions that hold the table now. A change of its structure waits
    /// for them, and everyone who comes later waits behind the change.
    async fn waits(&mut self, t: &TableRef) {
        let sql = match self.kind() {
            DriverKind::Postgres => format!(
                "SELECT count(*), coalesce(max(extract(epoch FROM now() - a.xact_start))::bigint, 0) FROM pg_stat_activity a \
                 WHERE a.pid <> pg_backend_pid() AND a.xact_start IS NOT NULL AND EXISTS \
                 (SELECT 1 FROM pg_locks l WHERE l.pid = a.pid AND l.granted AND l.relation = to_regclass({}))",
                self.text(t)
            ),
            DriverKind::MySql => format!(
                "SELECT COUNT(DISTINCT x.trx_id), COALESCE(MAX(TIMESTAMPDIFF(SECOND, x.trx_started, NOW())), 0) FROM performance_schema.metadata_locks m \
                 JOIN performance_schema.threads h ON h.thread_id = m.owner_thread_id JOIN information_schema.innodb_trx x ON x.trx_mysql_thread_id = h.processlist_id \
                 WHERE m.object_type = 'TABLE' AND m.lock_status = 'GRANTED' AND m.object_name = {} AND m.object_schema = {} AND h.processlist_id <> CONNECTION_ID()",
                self.session.dialect().string_literal(&t.name),
                t.schema.as_deref().map(|s| self.session.dialect().string_literal(s)).unwrap_or_else(|| "DATABASE()".into())
            ),
            // Without a list of who holds which table: any open transaction may.
            DriverKind::MariaDb => "SELECT COUNT(*), COALESCE(MAX(TIMESTAMPDIFF(SECOND, trx_started, NOW())), 0) FROM information_schema.innodb_trx WHERE trx_mysql_thread_id <> CONNECTION_ID()".into(),
            DriverKind::SqlServer => format!(
                "SELECT COUNT(DISTINCT l.request_session_id), COALESCE(MAX(DATEDIFF(SECOND, a.transaction_begin_time, GETDATE())), 0) FROM sys.dm_tran_locks l \
                 JOIN sys.dm_tran_session_transactions s ON s.session_id = l.request_session_id JOIN sys.dm_tran_active_transactions a ON a.transaction_id = s.transaction_id \
                 WHERE l.resource_type = 'OBJECT' AND l.resource_database_id = DB_ID() AND l.resource_associated_entity_id = OBJECT_ID({}) AND l.request_session_id <> @@SPID",
                self.text(t)
            ),
            _ => return,
        };
        let Ok(r) = self.session.read(&sql, None).await else { return };
        let n = |i: usize| r.rows.first().and_then(|r| r.get(i)).and_then(|v| v.display().parse::<f64>().ok()).unwrap_or(0.) as u64;
        let (count, age) = (n(0), n(1));
        if count == 0 {
            return;
        }
        let who = if count == 1 { "Another transaction".to_string() } else { format!("{count} other transactions") };
        let which = if self.kind() == DriverKind::MariaDb { "may be using" } else { "is using" }.replace("is", if count == 1 { "is" } else { "are" });
        let what = format!(
            "{who} {which} {} right now, the oldest for {}. This change waits for {}, and everyone who then needs the table waits behind it.",
            t.name,
            duration(age),
            if count == 1 { "it" } else { "them" }
        );
        let give_up = match self.kind() {
            DriverKind::Postgres => "Run SET lock_timeout = '5s'; first, so that it gives up instead of holding everyone up.",
            DriverKind::MySql | DriverKind::MariaDb => "Run SET lock_wait_timeout = 5; first, so that it gives up instead of holding everyone up.",
            _ => "Run SET LOCK_TIMEOUT 5000; first, so that it gives up instead of holding everyone up.",
        };
        self.add(if age >= 5 { Level::Danger } else { Level::Care }, what, Some(give_up.into()));
    }

    // ----- structure -------------------------------------------------------

    /// Work that keeps others out for as long as the table is big.
    fn holds(&mut self, why: &str, hold: Hold, f: &Facts, safer: Option<String>) {
        let out = match (self.kind(), hold) {
            (DriverKind::Sqlite, _) => "Nobody else can write to the file",
            (_, Hold::Everything) => "Nobody can read or write the table",
            (_, Hold::Writes) => "The table can be read but not written",
        };
        let size = if f.big() { format!("{} until that is done, which takes a while: it has {}.", out, f.text()) } else { format!("{out} until that is done. It is small ({}), so that is short.", f.text()) };
        self.add(if f.big() { Level::Danger } else { Level::Care }, format!("{why} {size}"), if f.big() { safer } else { None });
    }

    async fn create_index(&mut self, i: &CreateIndex) {
        let Some(t) = table_ref(&i.table_name) else { return };
        let f = self.facts(&t).await;
        match self.kind() {
            DriverKind::Postgres if i.concurrently => self.add(Level::Info, "Everyone can work on while the index is built. If it fails, it leaves an invalid index behind that has to be dropped.", None),
            DriverKind::Postgres => {
                let again = replace_word(&self.statement, "INDEX", "INDEX CONCURRENTLY");
                self.holds("Reads the whole table to build the index.", Hold::Writes, &f, again);
                self.waits(&t).await;
            }
            DriverKind::MySql | DriverKind::MariaDb => {
                let upper = self.statement.to_uppercase();
                let online = self.kind() == DriverKind::MariaDb && self.version >= (11, 2, 0);
                if !online && (upper.contains("FULLTEXT") || upper.contains("SPATIAL")) {
                    self.holds("Reads the whole table to build the index.", Hold::Writes, &f, None);
                } else {
                    self.add(if f.big() { Level::Care } else { Level::Info }, format!("Everyone can work on while the index is built ({}), though the server is busier.", f.text()), None);
                }
                self.waits(&t).await;
            }
            DriverKind::SqlServer if self.statement.to_uppercase().replace(' ', "").contains("ONLINE=ON") => self.add(Level::Info, "Everyone can work on while the index is built. Only some editions of SQL Server can do that.", None),
            DriverKind::SqlServer => {
                let clustered = self.statement.to_uppercase().contains(" CLUSTERED");
                let safer = "WITH (ONLINE = ON) lets everyone work on, on editions that have it (Enterprise, Developer, Azure SQL).".to_string();
                self.holds("Reads the whole table to build the index.", if clustered { Hold::Everything } else { Hold::Writes }, &f, Some(safer));
                self.waits(&t).await;
            }
            DriverKind::Sqlite => self.holds("Reads the whole table to build the index.", Hold::Writes, &f, None),
            _ => self.other_engine(),
        }
        if i.unique {
            self.add(Level::Info, "It fails if two rows already hold the same value.", None);
        }
    }

    fn other_engine(&mut self) {
        let text = format!("Quarry does not know how {} locks a table for this, so ask its manual before you run it on a busy one.", self.kind().label());
        self.add(Level::Care, text, None);
    }

    async fn drop(&mut self, what: ObjectType, names: &[ObjectName], table: Option<&ObjectName>) {
        match what {
            ObjectType::Table => {
                for t in names.iter().filter_map(table_ref) {
                    let f = self.facts(&t).await;
                    self.add(Level::Danger, format!("Deletes the table {} and all it holds ({}). {}", t.name, f.text(), self.no_way_back()), Some("Back the table up first.".into()));
                    self.waits(&t).await;
                }
            }
            ObjectType::Database | ObjectType::Schema => self.add(Level::Danger, format!("Deletes everything in it. {}", self.no_way_back()), Some("Back it up first.".into())),
            ObjectType::Index => {
                let safer = (self.kind() == DriverKind::Postgres && !self.statement.to_uppercase().contains("CONCURRENTLY")).then(|| replace_word(&self.statement, "INDEX", "INDEX CONCURRENTLY")).flatten();
                self.add(Level::Care, "Queries that used the index can become slow.", safer);
                if let Some(t) = table.and_then(table_ref) {
                    self.waits(&t).await;
                }
            }
            ObjectType::View | ObjectType::MaterializedView => self.add(Level::Care, "Apps and views that use it fail afterwards.", None),
            _ => self.add(Level::Care, "Whatever uses it fails afterwards.", None),
        }
    }

    async fn alter(&mut self, a: &AlterTable) {
        let Some(t) = table_ref(&a.name) else { return };
        let f = self.facts(&t).await;
        for op in &a.operations {
            self.operation(&t, &f, op).await;
        }
        self.waits(&t).await;
    }

    async fn operation(&mut self, t: &TableRef, f: &Facts, op: &AlterTableOperation) {
        use AlterTableOperation as Op;
        let kind = self.kind();
        // What holds on every engine.
        match op {
            Op::DropColumn { column_names, .. } => {
                let names = column_names.iter().map(|n| n.value.as_str()).collect::<Vec<_>>().join(", ");
                self.add(Level::Danger, format!("Deletes the column {names} and all its values. {}", self.no_way_back()), Some("Back the table up first, and change the apps that use the column before.".into()));
            }
            Op::RenameColumn { .. } | Op::RenameTable { .. } => self.add(Level::Danger, "Apps that still use the old name fail as soon as this has run.", None),
            Op::ChangeColumn { old_name, new_name, .. } if old_name != new_name => self.add(Level::Danger, "Apps that still use the old name fail as soon as this has run.", None),
            _ => {}
        }
        match kind {
            DriverKind::Postgres => self.postgres(t, f, op).await,
            DriverKind::MySql | DriverKind::MariaDb => self.mysql(f, op),
            DriverKind::SqlServer => self.mssql(f, op),
            DriverKind::Sqlite => match op {
                Op::DropColumn { .. } => self.holds("Writes the whole table anew.", Hold::Writes, f, None),
                Op::AddColumn { .. } | Op::RenameColumn { .. } | Op::RenameTable { .. } => self.quick(),
                _ => self.unknown(op),
            },
            _ => self.other_engine(),
        }
    }

    fn quick(&mut self) {
        self.add(Level::Info, "Changes only the table's description, so it is done at once however big the table is.", None);
    }

    fn unknown(&mut self, op: &AlterTableOperation) {
        let text: String = op.to_string().chars().take(60).collect();
        self.add(Level::Care, format!("Quarry has no rule for \"{text}\", so it cannot say how long it locks the table."), None);
    }

    async fn postgres(&mut self, t: &TableRef, f: &Facts, op: &AlterTableOperation) {
        use AlterTableOperation as Op;
        let table = self.name(t);
        let quote = |n: &str| self.session.dialect().quote_ident(n);
        match op {
            Op::AddColumn { column_def, .. } => {
                let (rewrites, needs_default) = added(column_def, self.version >= (11, 0, 0));
                if rewrites {
                    self.holds("Writes the whole table anew to fill the column.", Hold::Everything, f, Some("Add the column with no default, fill it in parts, then set the default.".into()));
                } else {
                    self.quick();
                }
                if needs_default && f.rows != Some(0) {
                    self.add(Level::Danger, "It fails, because the rows that are there have no value for a NOT NULL column.", Some("Give the column a DEFAULT.".into()));
                }
            }
            Op::AlterColumn { column_name, op } => match op {
                AlterColumnOperation::SetNotNull => {
                    let c = quote(&column_name.value);
                    let safer = format!(
                        "ALTER TABLE {table} ADD CONSTRAINT not_null_check CHECK ({c} IS NOT NULL) NOT VALID;\nALTER TABLE {table} VALIDATE CONSTRAINT not_null_check;\nALTER TABLE {table} ALTER COLUMN {c} SET NOT NULL;\nALTER TABLE {table} DROP CONSTRAINT not_null_check;"
                    );
                    self.holds("Reads the whole table to look for NULLs.", Hold::Everything, f, (self.version >= (12, 0, 0)).then_some(safer));
                }
                AlterColumnOperation::SetDataType { data_type, using, .. } => {
                    let now = self.session.structure(t).await.ok().and_then(|s| s.columns.into_iter().find(|c| c.name == column_name.value)).map(|c| c.data_type);
                    if using.is_none() && now.is_some_and(|n| widens(&n, &data_type.to_string())) {
                        self.quick();
                    } else {
                        self.holds("Writes the whole table and its indexes anew.", Hold::Everything, f, Some("Add a new column, fill it in parts, then swap the names.".into()));
                    }
                }
                AlterColumnOperation::AddGenerated { .. } | AlterColumnOperation::DropNotNull | AlterColumnOperation::SetDefault { .. } | AlterColumnOperation::DropDefault => self.quick(),
                _ => self.unknown(&Op::AlterColumn { column_name: column_name.clone(), op: op.clone() }),
            },
            Op::AddConstraint { constraint, not_valid } => {
                let c = constraint.to_string();
                let upper = c.to_uppercase();
                if upper.contains("USING INDEX") {
                    self.quick();
                } else if upper.contains("PRIMARY KEY") || (upper.contains("UNIQUE") && !upper.contains("FOREIGN KEY")) {
                    self.holds("Reads the whole table to build an index.", Hold::Everything, f, Some(format!("CREATE UNIQUE INDEX CONCURRENTLY new_index ON {table} (...);\nALTER TABLE {table} ADD CONSTRAINT new_constraint {} USING INDEX new_index;", if upper.contains("PRIMARY KEY") { "PRIMARY KEY" } else { "UNIQUE" })));
                } else if *not_valid {
                    self.quick();
                } else if upper.contains("FOREIGN KEY") || upper.contains("CHECK") {
                    let hold = if upper.contains("FOREIGN KEY") { Hold::Writes } else { Hold::Everything };
                    self.holds("Reads the whole table to check the rows that are there.", hold, f, Some(format!("ALTER TABLE {table} ADD {c} NOT VALID;\nALTER TABLE {table} VALIDATE CONSTRAINT ...;")));
                } else {
                    self.unknown(op);
                }
            }
            Op::ValidateConstraint { .. } => self.add(Level::Info, "Everyone can work on while the rows are checked.", None),
            Op::DropConstraint { .. } | Op::DropColumn { .. } | Op::RenameColumn { .. } | Op::RenameTable { .. } | Op::RenameConstraint { .. } => self.quick(),
            _ => self.unknown(op),
        }
    }

    fn mysql(&mut self, f: &Facts, op: &AlterTableOperation) {
        use AlterTableOperation as Op;
        let maria = self.kind() == DriverKind::MariaDb;
        let v = self.version;
        let in_place = |c: &mut Self, why: &str| {
            c.add(if f.big() { Level::Care } else { Level::Info }, format!("{why} Everyone can work on meanwhile, though the server is busier ({}).", f.text()), None);
        };
        // MariaDB 11.2 and later copy a table while others write to it.
        let copies = |c: &mut Self, why: &str, safer: Option<String>| match maria && v >= (11, 2, 0) {
            true => in_place(c, why),
            false => c.holds(why, Hold::Writes, f, safer),
        };
        let tool = || Some("Tools such as gh-ost or pt-online-schema-change do this without keeping writes out.".to_string());
        match op {
            Op::AddColumn { column_def, column_position, .. } => {
                let text = column_def.to_string().to_uppercase();
                let instant = if maria { v >= (10, 4, 0) || v >= (10, 3, 2) && column_position.is_none() } else { v >= (8, 0, 29) || v >= (8, 0, 12) && column_position.is_none() };
                if text.contains("AUTO_INCREMENT") {
                    self.holds("Writes the whole table anew to number its rows.", Hold::Writes, f, tool());
                } else if text.contains(" STORED") || text.contains(" PERSISTENT") {
                    copies(self, "Writes the whole table anew to fill the column.", tool());
                } else if instant {
                    self.quick();
                } else {
                    in_place(self, "Writes the whole table anew.");
                }
            }
            Op::DropColumn { .. } if (maria && v >= (10, 4, 0)) || (!maria && v >= (8, 0, 29)) => self.quick(),
            Op::DropColumn { .. } => in_place(self, "Writes the whole table anew."),
            Op::ModifyColumn { .. } | Op::ChangeColumn { .. } => {
                copies(self, "Unless only the name, the default or a comment changes, it writes the whole table anew.", tool())
            }
            Op::AlterColumn { op: AlterColumnOperation::SetDefault { .. } | AlterColumnOperation::DropDefault, .. } => self.quick(),
            Op::AddConstraint { constraint, .. } => {
                let upper = constraint.to_string().to_uppercase();
                if upper.contains("FOREIGN KEY") || upper.contains("CHECK") {
                    copies(self, "Copies the table to check the rows that are there.", tool());
                } else if upper.contains("FULLTEXT") || upper.contains("SPATIAL") {
                    copies(self, "Reads the whole table to build the index.", None);
                } else {
                    in_place(self, if upper.contains("PRIMARY KEY") { "Writes the whole table anew, in the order of the new key." } else { "Reads the whole table to build the index." });
                }
            }
            Op::DropPrimaryKey { .. } => copies(self, "Writes the whole table anew.", None),
            Op::DropIndex { .. } | Op::DropForeignKey { .. } | Op::DropConstraint { .. } | Op::RenameColumn { .. } | Op::RenameTable { .. } => self.quick(),
            _ => self.unknown(op),
        }
    }

    fn mssql(&mut self, f: &Facts, op: &AlterTableOperation) {
        use AlterTableOperation as Op;
        match op {
            Op::AddColumn { column_def, .. } => {
                let (_, needs_default) = added(column_def, true);
                let text = column_def.to_string().to_uppercase();
                if needs_default && f.rows != Some(0) && !text.contains("IDENTITY") {
                    self.add(Level::Danger, "It fails, because the rows that are there have no value for a NOT NULL column.", Some("Give the column a DEFAULT.".into()));
                } else if text.contains("IDENTITY") || (text.contains("DEFAULT") && text.contains("NOT NULL")) {
                    self.holds("Editions other than Enterprise write a value into every row.", Hold::Everything, f, Some("Add the column as NULL, fill it in parts, then make it NOT NULL.".into()));
                } else {
                    self.quick();
                }
            }
            Op::AlterColumn { .. } => self.holds("Reads every row, and writes them anew when the type is stored in another way.", Hold::Everything, f, Some("Add a new column, fill it in parts, then swap the names.".into())),
            Op::AddConstraint { constraint, .. } => {
                let upper = constraint.to_string().to_uppercase();
                let why = if upper.contains("FOREIGN KEY") || upper.contains("CHECK") { "Reads the whole table to check the rows that are there." } else { "Reads the whole table to build an index." };
                self.holds(why, Hold::Everything, f, None);
            }
            Op::DropColumn { .. } | Op::DropConstraint { .. } => self.quick(),
            _ => self.unknown(op),
        }
    }
}

/// Whether adding a column writes every row on PostgreSQL, and whether it
/// needs a default to succeed. `fast`: a constant default is kept aside.
fn added(c: &ColumnDef, fast: bool) -> (bool, bool) {
    let data_type = c.data_type.to_string().to_uppercase();
    let options: Vec<String> = c.options.iter().map(|o| o.option.to_string()).collect();
    let find = |word: &str| options.iter().find(|o| o.to_uppercase().starts_with(word));
    let numbered = data_type.contains("SERIAL") || options.iter().any(|o| o.to_uppercase().contains("IDENTITY") || o.to_uppercase().contains("AUTO_INCREMENT"));
    let stored = options.iter().any(|o| o.to_uppercase().contains("STORED"));
    let default = find("DEFAULT").map(|d| d[7..].trim().to_string());
    let changing = default.as_ref().is_some_and(|d| {
        let u = d.to_uppercase();
        let fixed = ["NOW()", "CURRENT_TIMESTAMP", "CURRENT_DATE", "CURRENT_TIME", "LOCALTIMESTAMP", "TRANSACTION_TIMESTAMP()", "CURRENT_USER"];
        u.contains('(') && !fixed.contains(&u.as_str())
    });
    let rewrites = numbered || stored || changing || (default.is_some() && !fast);
    let required = find("NOT NULL").is_some() || find("PRIMARY KEY").is_some();
    (rewrites, required && default.is_none() && !numbered && !stored)
}

/// varchar(20) → varchar(50) or text: PostgreSQL keeps the rows as they are.
fn widens(now: &str, then: &str) -> bool {
    let split = |t: &str| {
        let t = t.trim().to_lowercase().replace("character varying", "varchar");
        let (name, rest) = t.split_once('(').map(|(n, r)| (n.trim().to_string(), r.trim_end_matches(')').to_string())).unwrap_or((t.clone(), String::new()));
        (name, rest)
    };
    let ((a, x), (b, y)) = (split(now), split(then));
    match (a.as_str(), b.as_str()) {
        ("varchar", "text") => true,
        ("text", "varchar") => y.is_empty(),
        ("varchar", "varchar") => y.is_empty() || matches!((x.parse::<u32>(), y.parse::<u32>()), (Ok(x), Ok(y)) if y >= x),
        ("numeric", "numeric") => {
            // Only more digits before the point.
            let parts = |s: &str| s.split(',').map(|p| p.trim().parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
            let (x, y) = (parts(&x), parts(&y));
            x.len() == y.len() && x.get(1) == y.get(1) && y.first() >= x.first()
        }
        _ => a == b && x == y,
    }
}

/// The statement with one keyword replaced, where it stands as a word.
fn replace_word(statement: &str, word: &str, with: &str) -> Option<String> {
    let upper = statement.to_ascii_uppercase();
    let at = upper.match_indices(word).map(|(i, _)| i).find(|i| {
        let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace());
        edge(upper[..*i].chars().last()) && edge(upper[i + word.len()..].chars().next())
    })?;
    // In the same case as the word it replaces.
    let with = if statement[at..at + word.len()] == word.to_ascii_lowercase() { with.to_ascii_lowercase() } else { with.into() };
    Some(format!("{}{with}{}", &statement[..at], &statement[at + word.len()..]))
}

pub(crate) fn duration(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} seconds"),
        120..=7199 => format!("{} minutes", seconds / 60),
        _ => format!("{} hours", seconds / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(sql: &str) -> ColumnDef {
        let s = Parser::parse_sql(&PostgreSqlDialect {}, &format!("ALTER TABLE t ADD COLUMN {sql}")).unwrap().remove(0);
        let Statement::AlterTable(a) = s else { panic!() };
        let AlterTableOperation::AddColumn { column_def, .. } = &a.operations[0] else { panic!() };
        column_def.clone()
    }

    #[test]
    fn the_only_table() {
        let of = |s: &str| table_of(DriverKind::Postgres, s).map(|t| t.name);
        assert_eq!(of("select a, count(*) from shop.orders o where x = 1 group by a;").as_deref(), Some("orders"));
        for s in ["select 1", "select * from a, b", "select * from a join b on true", "select * from (select 1) t", "update a set x = 1", "nonsense"] {
            assert_eq!(of(s), None, "{s}");
        }
    }

    #[test]
    fn added_columns() {
        for (sql, fast, want) in [
            ("a int", true, (false, false)),
            ("a int default 3 not null", true, (false, false)),
            ("a int default 3", false, (true, false)),
            ("a int not null", true, (false, true)),
            ("a timestamptz default now()", true, (false, false)),
            ("a uuid default gen_random_uuid()", true, (true, false)),
            ("a bigserial", true, (true, false)),
            ("a int generated always as (b * 2) stored", true, (true, false)),
        ] {
            assert_eq!(added(&column(sql), fast), want, "{sql}");
        }
    }

    #[test]
    fn types_that_keep_the_rows() {
        for (a, b, want) in [
            ("varchar(20)", "VARCHAR(50)", true),
            ("character varying(20)", "text", true),
            ("varchar(50)", "varchar(20)", false),
            ("numeric(10,2)", "NUMERIC(12,2)", true),
            ("numeric(10,2)", "numeric(12,3)", false),
            ("integer", "bigint", false),
        ] {
            assert_eq!(widens(a, b), want, "{a} -> {b}");
        }
    }

    #[test]
    fn small_things() {
        assert_eq!(version("8.0.36-28"), (8, 0, 36));
        assert_eq!(version("PostgreSQL 17.12"), (17, 12, 0));
        assert_eq!(version("10.11.6-MariaDB"), (10, 11, 6));
        assert_eq!(replace_word("create index my_index on t (a)", "INDEX", "INDEX CONCURRENTLY").as_deref(), Some("create index concurrently my_index on t (a)"));
        assert_eq!(duration(61), "61 seconds");
        assert_eq!(duration(600), "10 minutes");
    }
}
