//! Examines a database: what makes it slow, what can break, and which queries
//! take the most time. Only reads; what it suggests is for a person to run.

use anyhow::Result;
use serde::Serialize;

use crate::chart::{count, full};
use crate::model::DriverKind;
use crate::risk::{Level, duration};
use crate::schema::{ItemKind, TableRef, TableStructure};
use crate::session::Session;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Problem {
    pub level: Level,
    pub title: String,
    /// Why it matters.
    pub why: String,
    /// The tables, indexes or sessions it is about.
    pub about: Vec<String>,
    /// SQL that solves it, to read before running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlowQuery {
    pub sql: String,
    pub calls: u64,
    /// All its runs together.
    pub total_ms: f64,
    pub mean_ms: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub problems: Vec<Problem>,
    pub slow: Vec<SlowQuery>,
    /// What was looked at and is fine.
    pub fine: Vec<String>,
    /// What could not be looked at, and why.
    pub skipped: Vec<String>,
    pub tables: usize,
}

struct Exam<'a> {
    s: &'a Session,
    r: Report,
}

/// `schema`: the one to examine, for engines that have them.
pub async fn examine(s: &Session, schema: Option<&str>) -> Result<Report> {
    let mut e = Exam { s, r: Report::default() };
    let mut tables = Vec::new();
    for item in s.list_items(schema).await?.into_iter().filter(|i| i.kind == ItemKind::Table && !crate::versions::is_own(&i.table)) {
        tables.push(s.structure(&item.table).await?);
    }
    e.r.tables = tables.len();
    e.structure(&tables);
    match s.kind() {
        DriverKind::Postgres => e.postgres(schema).await,
        DriverKind::MySql | DriverKind::MariaDb => e.mysql(&tables).await,
        DriverKind::SqlServer => e.mssql().await,
        DriverKind::Sqlite => e.sqlite().await,
        k => e.r.skipped.push(format!("Quarry knows no server checks for {}, so only the structure was examined.", k.label())),
    }
    e.r.problems.sort_by_key(|p| std::cmp::Reverse(p.level));
    Ok(e.r)
}

type Rows = Vec<Vec<String>>;

impl Exam<'_> {
    /// Adds a problem when there is something it is about, else a good word.
    fn check(&mut self, level: Level, title: &str, why: &str, about: Vec<String>, fix: Vec<String>, fine: &str) {
        if about.is_empty() {
            return self.r.fine.push(fine.into());
        }
        // An index can be both unused and there twice, but be dropped only once.
        let known = |f: &String| self.r.problems.iter().filter_map(|p| p.fix.as_ref()).any(|x| x.lines().any(|l| l == f));
        let fix: Vec<String> = fix.into_iter().filter(|f| !known(f)).collect();
        self.r.problems.push(Problem { level, title: title.into(), why: why.into(), about, fix: (!fix.is_empty()).then(|| fix.join("\n")) });
    }

    /// Rows of a query as text; `None`, with a note, when it may not be read.
    async fn rows(&mut self, what: &str, sql: &str) -> Option<Rows> {
        match self.s.read(sql, None).await {
            Ok(r) => Some(r.rows.into_iter().map(|r| r.iter().map(|v| v.display()).collect()).collect()),
            Err(e) => {
                let why = format!("{e:#}").lines().next().unwrap_or_default().chars().take(160).collect::<String>();
                self.r.skipped.push(format!("{what}: {why}"));
                None
            }
        }
    }

    fn ident(&self, n: &str) -> String {
        self.s.dialect().quote_ident(n)
    }

    fn table(&self, schema: &str, name: &str) -> String {
        self.s.dialect().table(&TableRef::new(Some(schema), name))
    }

    /// What the structure alone shows, on every engine.
    fn structure(&mut self, tables: &[TableStructure]) {
        let d = self.s.dialect();
        let postgres = self.s.kind() == DriverKind::Postgres;
        let concurrently = if postgres { "CONCURRENTLY " } else { "" };

        let keyless: Vec<String> = tables.iter().filter(|t| !t.columns.iter().any(|c| c.primary_key)).map(|t| t.table.qualified()).collect();
        self.check(
            Level::Care,
            "Tables without a primary key",
            "Nothing tells two equal rows apart. Changes and replication are slower, and Quarry cannot undo changes to them.",
            keyless,
            vec![],
            "Every table has a primary key.",
        );

        let (mut about, mut fix) = (vec![], vec![]);
        for t in tables {
            for fk in &t.foreign_keys {
                let covered = t.indexes.iter().any(|i| i.columns.len() >= fk.columns.len() && fk.columns.iter().all(|c| i.columns[..fk.columns.len()].contains(c)))
                    || (fk.columns.len() == 1 && t.columns.iter().filter(|c| c.primary_key).map(|c| &c.name).eq([&fk.columns[0]]));
                if !covered {
                    about.push(format!("{} ({}) to {}", t.table.qualified(), fk.columns.join(", "), fk.ref_table));
                    let cols = fk.columns.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ");
                    fix.push(format!("CREATE INDEX {concurrently}{} ON {} ({cols});", d.quote_ident(&format!("{}_{}_idx", t.table.name, fk.columns.join("_"))), d.table(&t.table)));
                }
            }
        }
        let why = "Deleting or changing a row of the table it points to reads this whole table, and joins are slower.";
        self.check(Level::Care, "Links between tables without an index", why, about, fix, "Every link between tables has an index.");

        let (mut same, mut fix_same, mut part, mut fix_part) = (vec![], vec![], vec![], vec![]);
        for t in tables {
            let plain: Vec<_> = t.indexes.iter().filter(|i| !i.columns.is_empty() && !i.definition.as_deref().is_some_and(|d| d.to_uppercase().contains(" WHERE ") || d.to_uppercase().contains(" INCLUDE "))).collect();
            for (n, a) in plain.iter().enumerate() {
                if a.primary || a.name.starts_with("sqlite_autoindex") {
                    continue;
                }
                let drop = || match self.s.kind() {
                    DriverKind::MySql | DriverKind::MariaDb | DriverKind::SqlServer => format!("DROP INDEX {} ON {};", d.quote_ident(&a.name), d.table(&t.table)),
                    _ => format!("DROP INDEX {concurrently}{};", d.table(&TableRef::new(t.table.schema.as_deref(), &a.name))),
                };
                let twin = plain.iter().enumerate().find(|(m, b)| *m != n && b.columns == a.columns && b.method == a.method && (b.primary || b.unique >= a.unique) && (b.primary || b.unique > a.unique || *m < n));
                if let Some((_, b)) = twin {
                    same.push(format!("{}: {} is the same as {}", t.table.qualified(), a.name, b.name));
                    fix_same.push(drop());
                } else if let Some(b) = plain.iter().find(|b| !a.unique && b.method == a.method && b.columns.len() > a.columns.len() && b.columns.starts_with(&a.columns)) {
                    part.push(format!("{}: {} is the start of {}", t.table.qualified(), a.name, b.name));
                    fix_part.push(drop());
                }
            }
        }
        self.check(Level::Care, "Indexes that are there twice", "Each one makes every write slower and takes room, and the second brings nothing.", same, fix_same, "No index is there twice.");
        if !part.is_empty() {
            self.check(Level::Info, "Indexes that a longer one covers", "The longer index usually serves the same queries. Drop the short one only if its queries stay fast.", part, fix_part, "");
        }
    }

    fn slow(&mut self, rows: Option<Rows>) {
        for r in rows.unwrap_or_default() {
            let n = |i: usize| r.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
            let sql = r.first().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
            if about_the_server(&sql) {
                continue;
            }
            if self.r.slow.len() == 15 {
                break;
            }
            self.r.slow.push(SlowQuery { sql, calls: n(1) as u64, total_ms: n(2), mean_ms: n(3) });
        }
    }

    /// `rows`: name, highest number used, highest possible.
    fn running_out(&mut self, rows: Option<Rows>, wider: &str) {
        let Some(rows) = rows else { return };
        let about = rows
            .iter()
            .filter_map(|r| {
                let (now, max) = (r[1].parse::<f64>().ok()?, r[2].parse::<f64>().ok()?);
                (max > 0. && now / max > 0.7).then(|| format!("{}: {:.0}% used ({} of {})", r[0], now / max * 100., full(now), full(max)))
            })
            .collect();
        let why = format!("When the numbers run out, no row can be added any more. {wider}");
        self.check(Level::Danger, "Row numbers are running out", &why, about, vec![], "No table is close to running out of row numbers.");
    }

    async fn postgres(&mut self, schema: Option<&str>) {
        let in_schema = self.s.dialect().string_literal(schema.unwrap_or("public"));

        if let Some(rows) = self.rows("Broken indexes", &format!("SELECT n.nspname, c.relname FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE NOT i.indisvalid AND n.nspname = {in_schema}")).await {
            let fix = rows.iter().map(|r| format!("REINDEX INDEX CONCURRENTLY {};", self.table(&r[0], &r[1]))).collect();
            self.check(Level::Danger, "Broken indexes", "They were left unfinished. They slow writes down and serve no query.", rows.iter().map(|r| r[1].clone()).collect(), fix, "No index is broken.");
        }

        let sql = format!(
            "SELECT s.relname, s.indexrelname, pg_relation_size(s.indexrelid) FROM pg_stat_user_indexes s JOIN pg_index i ON i.indexrelid = s.indexrelid \
             WHERE s.idx_scan = 0 AND NOT i.indisunique AND i.indisvalid AND s.schemaname = {in_schema} AND pg_relation_size(s.indexrelid) > 1048576 \
             AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = s.indexrelid) ORDER BY 3 DESC LIMIT 30"
        );
        if let Some(rows) = self.rows("Unused indexes", &sql).await {
            let about = rows.iter().map(|r| format!("{}: {} ({})", r[0], r[1], mb(&r[2]))).collect();
            let name = schema.unwrap_or("public").to_string();
            let fix = rows.iter().map(|r| format!("DROP INDEX CONCURRENTLY {};", self.table(&name, &r[1]))).collect();
            self.check(Level::Info, "Indexes that no query has used", "They make every write slower. The count starts when the server's statistics were last reset, and a replica counts for itself, so make sure before you drop one.", about, fix, "Every index above 1 MB has been used.");
        }

        let sql = format!(
            "SELECT relname, seq_scan, seq_tup_read / seq_scan, n_live_tup FROM pg_stat_user_tables WHERE schemaname = {in_schema} AND seq_scan > 50 AND n_live_tup > 10000 \
             AND seq_scan > coalesce(idx_scan, 0) ORDER BY seq_tup_read DESC LIMIT 60"
        );
        if let Some(rows) = self.rows("Whole-table reads", &sql).await {
            let about = rows.iter().map(|r| format!("{}: read whole {} times, {} rows each", r[0], num(&r[1]), num(&r[2]))).collect();
            self.check(Level::Care, "Big tables that are read whole again and again", "A query with a WHERE on them has no index to use. The slow queries below can show which one.", about, vec![], "No big table is mostly read whole.");
        }

        let sql = format!(
            "SELECT relname, n_dead_tup, n_live_tup, coalesce(greatest(last_vacuum, last_autovacuum)::date::text, 'never') FROM pg_stat_user_tables \
             WHERE schemaname = {in_schema} AND n_dead_tup > 10000 AND n_dead_tup > n_live_tup * 0.2 ORDER BY n_dead_tup DESC LIMIT 60"
        );
        if let Some(rows) = self.rows("Dead rows", &sql).await {
            let about = rows.iter().map(|r| format!("{}: {} dead beside {} live rows, last cleaned: {}", r[0], num(&r[1]), num(&r[2]), r[3])).collect();
            let name = schema.unwrap_or("public").to_string();
            let fix = rows.iter().map(|r| format!("VACUUM (ANALYZE) {};", self.table(&name, &r[0]))).collect();
            self.check(Level::Care, "Tables full of dead rows", "Changed and deleted rows leave dead ones behind, which every read has to pass.", about, fix, "No table is full of dead rows.");
        }

        let rows = self
            .rows(
                "Row numbers",
                &format!(
                    "SELECT d.refobjid::regclass::text, s.last_value, least(s.max_value, CASE a.atttypid WHEN 'int2'::regtype THEN 32767 WHEN 'int4'::regtype THEN 2147483647 ELSE 9223372036854775807 END) \
                     FROM pg_sequences s JOIN pg_class c ON c.relname = s.sequencename AND c.relnamespace = quote_ident(s.schemaname)::regnamespace \
                     JOIN pg_depend d ON d.objid = c.oid AND d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') \
                     JOIN pg_attribute a ON a.attrelid = d.refobjid AND a.attnum = d.refobjsubid WHERE s.schemaname = {in_schema} AND s.last_value IS NOT NULL"
                ),
            )
            .await;
        self.running_out(rows, "Change the column to bigint in good time: that writes the whole table anew.");

        if let Some(rows) = self
            .rows(
                "Open transactions",
                "SELECT pid, coalesce(usename::text, ''), coalesce(application_name, ''), state, extract(epoch FROM now() - xact_start)::bigint FROM pg_stat_activity \
                 WHERE xact_start < now() - interval '5 minutes' AND pid <> pg_backend_pid() AND backend_type = 'client backend' ORDER BY xact_start LIMIT 15",
            )
            .await
        {
            let about = rows.iter().map(|r| format!("process {}, {} {}: {}, for {}", r[0], r[1], r[2], r[3], duration(r[4].parse().unwrap_or(0)))).collect();
            self.check(Level::Danger, "Transactions left open", "They keep locks, and dead rows cannot be cleaned while they are open. Usually an app forgot to commit.", about, vec![], "No transaction has been open for long.");
        }

        if let Some(rows) = self.rows("Connections", "SELECT count(*), current_setting('max_connections')::int FROM pg_stat_activity WHERE backend_type = 'client backend'").await {
            self.connections(&rows);
        }
        if let Some(rows) = self.rows("Transaction numbers", "SELECT datname, age(datfrozenxid) FROM pg_database WHERE age(datfrozenxid) > 1000000000").await {
            let about = rows.iter().map(|r| format!("{}: {} of 2,000,000,000", r[0], num(&r[1]))).collect();
            self.check(Level::Danger, "Transaction numbers are running out", "PostgreSQL stops taking writes when they do. Autovacuum is not keeping up.", about, vec!["VACUUM (FREEZE);".into()], "Transaction numbers are far from running out.");
        }

        let sql = "SELECT n.nspname FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace WHERE e.extname = 'pg_stat_statements'";
        let home = self.rows("Slow queries", sql).await.and_then(|r| r.into_iter().next()?.into_iter().next());
        if let Some(home) = home {
            let counts = self.table(&home, "pg_stat_statements");
            let time = if self.s.server_version.trim_start_matches(|c: char| !c.is_ascii_digit()).split('.').next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) >= 13 { "exec_time" } else { "time" };
            let rows = self
                .rows(
                    "Slow queries",
                    &format!("SELECT query, calls, total_{time}, mean_{time} FROM {counts} WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) ORDER BY total_{time} DESC LIMIT 500"),
                )
                .await;
            self.slow(rows);
        } else {
            self.r.skipped.push("Slow queries: the server does not keep count of them. Add pg_stat_statements to shared_preload_libraries, restart, then run CREATE EXTENSION pg_stat_statements;".into());
        }
    }

    fn connections(&mut self, rows: &Rows) {
        let n = |i: usize| rows.first().and_then(|r| r.get(i)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
        let (now, max) = (n(0), n(1));
        let about = if max > 0. && now / max > 0.8 { vec![format!("{} of {} are taken", full(now), full(max))] } else { vec![] };
        self.check(Level::Danger, "Connections are running out", "New ones are refused when they do, and apps stop. Look for an app that opens too many, or use a pool.", about, vec![], "There are enough free connections.");
    }

    async fn mysql(&mut self, tables: &[TableStructure]) {
        let maria = self.s.kind() == DriverKind::MariaDb;
        if let Some(rows) = self.rows("Storage engines", "SELECT table_name, engine FROM information_schema.tables WHERE table_schema = DATABASE() AND table_type = 'BASE TABLE' AND engine <> 'InnoDB'").await {
            let fix = rows.iter().map(|r| format!("ALTER TABLE {} ENGINE = InnoDB;", self.ident(&r[0]))).collect();
            self.check(Level::Care, "Tables that are not InnoDB", "They have no transactions, lock as a whole for every write, and can break in a crash.", rows.iter().map(|r| format!("{}: {}", r[0], r[1])).collect(), fix, "Every table is InnoDB.");
        }
        if let Some(rows) = self.rows("Character sets", "SELECT DISTINCT table_name FROM information_schema.columns WHERE table_schema = DATABASE() AND character_set_name IN ('utf8', 'utf8mb3') ORDER BY 1").await {
            let fix = rows.iter().map(|r| format!("ALTER TABLE {} CONVERT TO CHARACTER SET utf8mb4;", self.ident(&r[0]))).collect();
            self.check(Level::Info, "Tables with the old utf8", "It cannot hold emoji and some languages' letters; saving them fails.", rows.into_iter().map(|r| r[0].clone()).collect(), fix, "No table uses the old utf8.");
        }
        let rows = self
            .rows(
                "Row numbers",
                "SELECT t.table_name, t.auto_increment, CASE c.data_type WHEN 'tinyint' THEN 127 WHEN 'smallint' THEN 32767 WHEN 'mediumint' THEN 8388607 WHEN 'int' THEN 2147483647 ELSE 9223372036854775807 END \
                 * CASE WHEN c.column_type LIKE '%unsigned%' THEN 2 ELSE 1 END FROM information_schema.tables t JOIN information_schema.columns c ON c.table_schema = t.table_schema AND c.table_name = t.table_name \
                 AND c.extra LIKE '%auto_increment%' WHERE t.table_schema = DATABASE() AND t.auto_increment IS NOT NULL",
            )
            .await;
        self.running_out(rows, "Change the column to bigint in good time.");
        if let Some(rows) = self.rows("Open transactions", "SELECT trx_mysql_thread_id, TIMESTAMPDIFF(SECOND, trx_started, NOW()) FROM information_schema.innodb_trx WHERE trx_started < NOW() - INTERVAL 5 MINUTE").await {
            let about = rows.iter().map(|r| format!("process {}, for {}", r[0], duration(r[1].parse().unwrap_or(0)))).collect();
            self.check(Level::Danger, "Transactions left open", "They keep locks and old versions of rows. Usually an app forgot to commit.", about, vec![], "No transaction has been open for long.");
        }
        // A digest table that is switched off is empty, or missing.
        let sql = "SELECT digest_text, count_star, sum_timer_wait / 1e9, avg_timer_wait / 1e9 FROM performance_schema.events_statements_summary_by_digest \
                   WHERE schema_name = DATABASE() AND digest_text IS NOT NULL ORDER BY sum_timer_wait DESC LIMIT 500";
        let rows = self.rows("Slow queries", sql).await;
        if rows.as_ref().is_some_and(|r| r.is_empty()) {
            self.r.skipped.push(if maria { "Slow queries: the server does not keep count of them. Set performance_schema=ON in its configuration and restart it." } else { "Slow queries: the server has counted none in this database." }.into());
        }
        self.slow(rows);
        if !maria {
            if let Some(rows) = self.rows("Unused indexes", "SELECT object_name, index_name FROM sys.schema_unused_indexes WHERE object_schema = DATABASE()").await {
                // The server refuses to drop an index that a link needs.
                let linked = |r: &Vec<String>| {
                    let Some(t) = tables.iter().find(|t| t.table.name == r[0]) else { return false };
                    t.indexes.iter().filter(|i| i.name == r[1]).any(|i| i.unique || t.foreign_keys.iter().any(|f| i.columns.starts_with(&f.columns)))
                };
                let rows: Rows = rows.into_iter().filter(|r| !linked(r)).take(30).collect();
                let fix = rows.iter().map(|r| format!("DROP INDEX {} ON {};", self.ident(&r[1]), self.ident(&r[0]))).collect();
                self.check(Level::Info, "Indexes that no query has used", "They make every write slower. The count starts when the server was started, so make sure before you drop one.", rows.iter().map(|r| format!("{}: {}", r[0], r[1])).collect(), fix, "Every index has been used.");
            }
        }
        let sql = if maria { "SELECT COUNT(*), @@max_connections FROM information_schema.processlist" } else { "SELECT COUNT(*), @@max_connections FROM performance_schema.threads WHERE type = 'FOREGROUND'" };
        if let Some(rows) = self.rows("Connections", sql).await {
            self.connections(&rows);
        }
    }

    async fn mssql(&mut self) {
        let sql = "SELECT TOP 10 OBJECT_NAME(d.object_id), COALESCE(d.equality_columns, ''), COALESCE(d.inequality_columns, ''), COALESCE(d.included_columns, ''), s.user_seeks, CAST(s.avg_user_impact AS int), d.statement \
                   FROM sys.dm_db_missing_index_details d JOIN sys.dm_db_missing_index_groups g ON g.index_handle = d.index_handle JOIN sys.dm_db_missing_index_group_stats s ON s.group_handle = g.index_group_handle \
                   WHERE d.database_id = DB_ID() ORDER BY s.user_seeks * s.avg_total_user_cost * s.avg_user_impact DESC";
        if let Some(rows) = self.rows("Missing indexes", sql).await {
            let keys = |r: &Vec<String>| [&r[1], &r[2]].into_iter().filter(|c| !c.is_empty()).cloned().collect::<Vec<_>>().join(", ");
            let fix = rows
                .iter()
                .enumerate()
                .map(|(i, r)| format!("CREATE INDEX {} ON {} ({}){};", self.ident(&format!("{}_{}_idx", r[0], i + 1)), r[6], keys(r), if r[3].is_empty() { String::new() } else { format!(" INCLUDE ({})", r[3]) }))
                .collect();
            let about = rows.iter().map(|r| format!("{} ({}): asked for {} times, the queries would cost {}% less", r[0], keys(r), num(&r[4]), r[5])).collect();
            self.check(Level::Care, "Indexes that SQL Server misses", "The server noted them while it ran queries. Similar ones can often be one index.", about, fix, "SQL Server misses no index.");
        }
        let sql = "SELECT OBJECT_NAME(i.object_id), i.name, u.user_updates FROM sys.indexes i JOIN sys.dm_db_index_usage_stats u ON u.object_id = i.object_id AND u.index_id = i.index_id AND u.database_id = DB_ID() \
                   WHERE i.index_id > 1 AND i.is_unique = 0 AND u.user_seeks + u.user_scans + u.user_lookups = 0 AND u.user_updates > 1000";
        if let Some(rows) = self.rows("Unused indexes", sql).await {
            let fix = rows.iter().map(|r| format!("DROP INDEX {} ON {};", self.ident(&r[1]), self.ident(&r[0]))).collect();
            self.check(Level::Info, "Indexes that no query has used", "They make every write slower. The count starts when the server was started, so make sure before you drop one.", rows.iter().map(|r| format!("{}: {}, written {} times", r[0], r[1], num(&r[2]))).collect(), fix, "No index is written often and never read.");
        }
        if let Some(rows) = self.rows("Untrusted links", "SELECT SCHEMA_NAME(schema_id), OBJECT_NAME(parent_object_id), name FROM sys.foreign_keys WHERE is_not_trusted = 1 OR is_disabled = 1").await {
            let fix = rows.iter().map(|r| format!("ALTER TABLE {} WITH CHECK CHECK CONSTRAINT {};", self.table(&r[0], &r[1]), self.ident(&r[2]))).collect();
            self.check(Level::Care, "Links that are not enforced", "Rows may point to nothing, and the server cannot use the link to make queries faster.", rows.iter().map(|r| format!("{}: {}", r[1], r[2])).collect(), fix, "Every link between tables is enforced.");
        }
        let rows = self
            .rows(
                "Row numbers",
                "SELECT OBJECT_NAME(c.object_id), CAST(c.last_value AS bigint), CASE t.name WHEN 'tinyint' THEN 255 WHEN 'smallint' THEN 32767 WHEN 'int' THEN 2147483647 ELSE 9223372036854775807 END \
                 FROM sys.identity_columns c JOIN sys.types t ON t.user_type_id = c.user_type_id WHERE c.last_value IS NOT NULL",
            )
            .await;
        self.running_out(rows, "Change the column to bigint in good time.");
        let sql = "SELECT s.session_id, s.login_name, DATEDIFF(SECOND, a.transaction_begin_time, GETDATE()) FROM sys.dm_tran_session_transactions t JOIN sys.dm_tran_active_transactions a ON a.transaction_id = t.transaction_id \
                   JOIN sys.dm_exec_sessions s ON s.session_id = t.session_id WHERE a.transaction_begin_time < DATEADD(MINUTE, -5, GETDATE()) AND s.session_id <> @@SPID";
        if let Some(rows) = self.rows("Open transactions", sql).await {
            let about = rows.iter().map(|r| format!("session {}, {}, for {}", r[0], r[1], duration(r[2].parse().unwrap_or(0)))).collect();
            self.check(Level::Danger, "Transactions left open", "They keep locks, and the log cannot be cleared. Usually an app forgot to commit.", about, vec![], "No transaction has been open for long.");
        }
        let sql = "SELECT TOP 500 SUBSTRING(t.text, s.statement_start_offset / 2 + 1, (CASE s.statement_end_offset WHEN -1 THEN DATALENGTH(t.text) ELSE s.statement_end_offset END - s.statement_start_offset) / 2 + 1), \
                   s.execution_count, s.total_elapsed_time / 1000.0, s.total_elapsed_time / 1000.0 / s.execution_count FROM sys.dm_exec_query_stats s CROSS APPLY sys.dm_exec_sql_text(s.sql_handle) t \
                   WHERE (t.dbid = DB_ID() OR t.dbid IS NULL) AND t.text NOT LIKE N'%sys.%' ORDER BY s.total_elapsed_time DESC";
        let rows = self.rows("Slow queries", sql).await;
        self.slow(rows);
    }

    async fn sqlite(&mut self) {
        if let Some(rows) = self.rows("Damage", "PRAGMA quick_check(20)").await {
            let bad: Vec<String> = rows.into_iter().map(|r| r[0].clone()).filter(|r| r != "ok").collect();
            self.check(Level::Danger, "The file is damaged", "Take a copy of it now, then restore a backup or rescue what can be read.", bad, vec![], "The file is not damaged.");
        }
        if let Some(rows) = self.rows("Broken links", "SELECT \"table\", parent, COUNT(*) FROM pragma_foreign_key_check GROUP BY 1, 2").await {
            self.check(Level::Danger, "Rows that point to nothing", "SQLite enforces links between tables only when an app asks it to, with PRAGMA foreign_keys = ON.", rows.iter().map(|r| format!("{} to {}: {}", r[0], r[1], count(r[2].parse().unwrap_or(0), "row"))).collect(), vec![], "Every link points to a row.");
        }
        if let Some(rows) = self.rows("Free room", "SELECT (SELECT freelist_count FROM pragma_freelist_count), (SELECT page_count FROM pragma_page_count), (SELECT page_size FROM pragma_page_size)").await {
            let n = |i: usize| rows[0][i].parse::<f64>().unwrap_or(0.);
            let empty = n(0) * n(2);
            let about = if n(0) > n(1) * 0.25 && empty > 1_048_576. { vec![format!("{} of {} are empty", mb(&empty.to_string()), mb(&(n(1) * n(2)).to_string()))] } else { vec![] };
            self.check(Level::Info, "The file holds much empty room", "Deleted rows leave it behind. VACUUM writes the file anew without it, and nobody can write meanwhile.", about, vec!["VACUUM;".into()], "The file holds little empty room.");
        }
        if let Some(rows) = self.rows("Statistics", "SELECT COUNT(*) FROM sqlite_master WHERE name = 'sqlite_stat1'").await {
            let indexed = self.rows("Statistics", "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index'").await.is_some_and(|r| r[0][0] != "0");
            let about = if rows[0][0] == "0" && indexed { vec!["this file".to_string()] } else { vec![] };
            self.check(Level::Info, "SQLite does not know its tables' sizes", "It then guesses which index to use. ANALYZE counts once.", about, vec!["ANALYZE;".into()], "SQLite knows its tables' sizes.");
        }
        self.r.skipped.push("Slow queries: SQLite does not keep count of them.".into());
    }
}

fn num(s: &str) -> String {
    s.parse::<f64>().map(|n| full(n.round())).unwrap_or_else(|_| s.into())
}

fn mb(bytes: &str) -> String {
    let n = bytes.parse::<f64>().unwrap_or(0.) / 1_048_576.;
    if n >= 1024. { format!("{:.1} GB", n / 1024.) } else { format!("{n:.0} MB") }
}

/// 1.2 s, 340 ms
pub fn milliseconds(ms: f64) -> String {
    match ms {
        m if m >= 120_000. => duration((m / 1000.) as u64),
        m if m >= 1000. => format!("{:.1} s", m / 1000.),
        m if m >= 10. => format!("{m:.0} ms"),
        m => format!("{m:.2} ms"),
    }
}

impl Report {
    /// The report as Markdown, to keep or to send on.
    pub fn markdown(&self, name: &str, when: &str) -> String {
        let mut out = format!("# Report on {name}\n\n{when}. {} examined by Quarry, which only read.\n", count(self.tables as u64, "table"));
        if self.problems.is_empty() {
            out.push_str("\nNo problems found.\n");
        }
        for p in &self.problems {
            out.push_str(&format!("\n## {} ({})\n\n{}\n\n", p.title, p.level.label().to_lowercase(), p.why));
            p.about.iter().for_each(|a| out.push_str(&format!("- {a}\n")));
            if let Some(f) = &p.fix {
                out.push_str(&format!("\n```sql\n{f}\n```\n"));
            }
        }
        if !self.slow.is_empty() {
            out.push_str("\n## Queries that take the most time\n\n| In all | Each | Runs | Query |\n|---|---|---|---|\n");
            for q in &self.slow {
                let sql: String = q.sql.chars().take(300).collect::<String>().replace('|', "\\|");
                out.push_str(&format!("| {} | {} | {} | `{}` |\n", milliseconds(q.total_ms), milliseconds(q.mean_ms), full(q.calls as f64), sql.replace('`', "'")));
            }
        }
        for (title, list) in [("Fine", &self.fine), ("Not examined", &self.skipped)] {
            if !list.is_empty() {
                out.push_str(&format!("\n## {title}\n\n"));
                list.iter().for_each(|l| out.push_str(&format!("- {l}\n")));
            }
        }
        out
    }
}

/// Quarry's own look at the catalog, or another client's: not a query to
/// make faster, so not in the list of slow ones.
fn about_the_server(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase().replace(['`', '"', '[', ']'], "").replace(" . ", ".");
    let catalog = |t: &str| ["pg_", "information_schema.", "performance_schema.", "sys."].iter().any(|s| t.trim_start_matches(['(', ' ']).starts_with(s));
    sql.starts_with("show ") || ["from ", "join "].iter().any(|word| sql.split(word).skip(1).any(catalog))
}

/// "once", "3 times".
pub fn times(n: u64) -> String {
    if n == 1 { "once".into() } else { format!("{} times", full(n as f64)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_queries_are_not_slow_queries() {
        assert!(about_the_server("SELECT a FROM pg_catalog.pg_class c JOIN t ON x"));
        assert!(about_the_server("SELECT `a` FROM `information_schema` . `tables` WHERE ?"));
        assert!(about_the_server("select 1 from x join sys.indexes i on 1 = 1"));
        assert!(!about_the_server("SELECT * FROM orders WHERE note = 'pg_class'"));
        assert!(!about_the_server("SELECT * FROM system_events JOIN pages p ON p.id = 1"));
        assert_eq!((times(1), times(1200)), ("once".into(), "1,200 times".into()));
    }
}
