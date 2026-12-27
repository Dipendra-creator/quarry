//! How the server runs a query, as steps to read: what each does, how much of
//! the work it is, and what stands out.

use anyhow::{Result, bail};
use serde_json::Value as Json;

use crate::model::DriverKind;
use crate::query::QueryResult;
use crate::session::Session;
use crate::value::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// As the engine names it: "Hash Join".
    pub name: String,
    /// The table or index it works on.
    pub on: String,
    /// The same in plain words.
    pub says: String,
    /// More of what the engine tells: conditions, keys, buffers.
    pub facts: Vec<(String, String)>,
    pub rows_expected: Option<f64>,
    /// Counted, all turns together.
    pub rows: Option<f64>,
    pub turns: Option<f64>,
    /// With the steps below it.
    pub ms: Option<f64>,
    /// In the engine's own unit, with the steps below it.
    pub cost: Option<f64>,
    /// Its part of all the work, 0 to 1, without the steps below it.
    pub share: Option<f64>,
    /// Something to look into.
    pub hint: Option<String>,
    pub below: Vec<Step>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// It ran, and was measured.
    pub measured: bool,
    pub ms: Option<f64>,
}

impl Plan {
    /// Steps from the top down, with how deep each is.
    pub fn list(&self) -> Vec<(usize, &Step)> {
        fn walk<'a>(steps: &'a [Step], depth: usize, out: &mut Vec<(usize, &'a Step)>) {
            for s in steps {
                out.push((depth, s));
                walk(&s.below, depth + 1, out);
            }
        }
        let mut out = vec![];
        walk(&self.steps, 0, &mut out);
        out
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (depth, s) in self.list() {
            let mut line = format!("{}{} {}", "  ".repeat(depth), s.name, s.on).trim_end().to_string();
            let mut add = |t: Option<String>| t.into_iter().for_each(|t| line += &format!("  [{t}]"));
            add(s.share.map(|v| format!("{:.0}%", v * 100.)));
            add(s.rows.map(|r| format!("{} rows", number(r))).or_else(|| s.rows_expected.map(|r| format!("about {} rows", number(r)))));
            add(s.ms.map(|ms| format!("{ms:.2} ms")));
            out += &line;
            out.push('\n');
            for (k, v) in &s.facts {
                out += &format!("{}    {k}: {v}\n", "  ".repeat(depth));
            }
            if let Some(h) = &s.hint {
                out += &format!("{}    ! {h}\n", "  ".repeat(depth));
            }
        }
        out
    }

    /// Fills in each step's share: of the time if it was measured, else of the
    /// cost the engine reckons with.
    fn weigh(&mut self) {
        fn own(s: &Step, of: fn(&Step) -> Option<f64>) -> f64 {
            // A step that does not say counts as the sum of those below it.
            fn whole(s: &Step, of: fn(&Step) -> Option<f64>) -> f64 {
                of(s).unwrap_or_else(|| s.below.iter().map(|b| whole(b, of)).sum())
            }
            (whole(s, of) - s.below.iter().map(|b| whole(b, of)).sum::<f64>()).max(0.)
        }
        fn set(steps: &mut [Step], of: fn(&Step) -> Option<f64>, all: f64) {
            for s in steps {
                s.share = Some(own(s, of) / all);
                set(&mut s.below, of, all);
            }
        }
        for of in [(|s: &Step| s.ms) as fn(&Step) -> Option<f64>, |s: &Step| s.cost] {
            let all: f64 = self.list().iter().map(|(_, s)| own(s, of)).sum();
            if all > 0. {
                set(&mut self.steps, of, all);
                break;
            }
        }
        if self.ms.is_none() {
            self.ms = self.steps.iter().filter_map(|s| s.ms).reduce(|a, b| a + b);
        }
    }
}

/// "1,234", "12.3 million".
pub fn number(n: f64) -> String {
    if n >= 1e6 {
        let (v, unit) = if n >= 1e9 { (n / 1e9, "billion") } else { (n / 1e6, "million") };
        return format!("{} {unit}", format!("{v:.1}").trim_end_matches(".0"));
    }
    if n < 10. && n.fract() != 0. {
        return format!("{n:.1}").trim_end_matches(".0").to_string();
    }
    let digits = format!("{n:.0}");
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Session {
    /// The plan of one statement. `measure` runs it, so only reads can be.
    pub async fn plan(&self, statement: &str, measure: bool) -> Result<Plan> {
        let stmt = statement.trim().trim_end_matches(';').trim_end();
        let kind = self.kind();
        if measure && !crate::sql::is_read_only_for(kind, stmt) {
            bail!("Measuring runs the statement, so only a statement that reads can be measured. \"Show plan\" works for this one without running it.");
        }
        // A second statement would run, and so would one that brings its own ANALYZE.
        if kind.is_sql() && kind != DriverKind::SqlServer && !crate::sql::can_explain(kind, stmt) {
            bail!("Select one statement, such as a SELECT or an UPDATE, to see its plan.");
        }
        let run = async |sql: String| {
            let driver = self.driver();
            let run = self.stoppable(driver.execute(&sql));
            // An error would end an open transaction.
            if kind.is_postgres() && self.transaction().is_some() { self.step(run).await } else { run.await }
        };
        let mut plan = match kind {
            DriverKind::Postgres | DriverKind::YugabyteDb => {
                let r = run(format!("EXPLAIN (FORMAT JSON{}) {stmt}", if measure { ", ANALYZE, BUFFERS" } else { "" })).await?;
                postgres(&joined(&r))?
            }
            DriverKind::MySql => {
                let tree = run(format!("EXPLAIN {} {stmt}", if measure { "ANALYZE" } else { "FORMAT=TREE" })).await;
                match tree {
                    Ok(r) => mysql_tree(&joined(&r)),
                    // Before 8.0.16.
                    Err(_) if !measure => flat(&run(format!("EXPLAIN {stmt}")).await?),
                    Err(e) => return Err(e),
                }
            }
            DriverKind::MariaDb => flat(&run(format!("{} {stmt}", if measure { "ANALYZE" } else { "EXPLAIN" })).await?),
            DriverKind::TiDb => tidb(&run(format!("EXPLAIN {} {stmt}", if measure { "ANALYZE" } else { "" })).await?),
            DriverKind::CockroachDb => indented(&joined(&run(format!("EXPLAIN {} {stmt}", if measure { "ANALYZE" } else { "" })).await?)),
            DriverKind::Sqlite => sqlite(&run(format!("EXPLAIN QUERY PLAN {stmt}")).await?),
            DriverKind::SqlServer => match self.driver().plan_rows(stmt, measure).await? {
                Some(r) => mssql(&r),
                None => bail!("SQL Server gave no plan for this statement"),
            },
            DriverKind::ClickHouse if measure => bail!("ClickHouse does not say what each step took. \"Show plan\" shows the steps without running them."),
            DriverKind::ClickHouse => clickhouse(&joined(&run(format!("EXPLAIN json = 1, indexes = 1 {stmt}")).await?))?,
            DriverKind::Redis | DriverKind::MongoDb => bail!("{} has no plans to show here", kind.label()),
        };
        if plan.steps.is_empty() {
            bail!("the server gave no plan for this statement");
        }
        // SQLite has nothing to measure.
        plan.measured = measure && kind != DriverKind::Sqlite;
        plan.weigh();
        fn each(steps: &mut [Step], f: &impl Fn(&mut Step)) {
            for s in steps {
                f(s);
                each(&mut s.below, f);
            }
        }
        each(&mut plan.steps, &|s| {
            if s.says.is_empty() {
                s.says = plain(&s.name, &s.on);
            }
            // MySQL shows the condition as a step above the one that reads.
            if let (true, Some(kept), [scan]) = (s.name == "Filter", s.rows, &mut s.below[..]) {
                if let Some(all) = scan.rows.filter(|_| scan.name == "Table scan") {
                    let condition = s.facts.iter().filter(|(k, _)| k == "Filter").cloned();
                    let as_one = Step { rows: Some(kept), facts: condition.chain([("Rows left out".into(), number_exact(all - kept))]).collect(), name: scan.name.clone(), ..Default::default() };
                    scan.hint = hint(&as_one, kind);
                }
            }
            if s.hint.is_none() {
                s.hint = hint(s, kind);
            }
        });
        Ok(plan)
    }
}

fn text(v: &Value) -> String {
    v.as_edit_text().unwrap_or_default()
}

fn joined(r: &QueryResult) -> String {
    r.rows.iter().filter_map(|r| r.last()).map(text).collect::<Vec<_>>().join("\n")
}

fn hint(s: &Step, kind: DriverKind) -> Option<String> {
    let fact = |name: &str| s.facts.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let name = s.name.to_lowercase();
    let reads_all = ["seq scan", "table scan", "clustered index scan", "scan", "all", "full scan", "tablefullscan"].iter().any(|n| name == *n) || name.starts_with("table scan");
    let left_out = fact("Rows left out").and_then(|v| v.replace(',', "").parse::<f64>().ok());
    if let (Some(out), Some(kept)) = (left_out, s.rows) {
        if out > 1000. && out > kept * 10. {
            let by = fact("Filter").map(|f| if f.starts_with('(') { format!(" {f}") } else { format!(" ({f})") }).unwrap_or_default();
            return Some(format!("Reads {} rows to keep {}. An index for the condition{by} would save most of this.", number(out + kept), number(kept)));
        }
    }
    if fact("Sort Space Type") == Some("Disk") || fact("Hash Batches").and_then(|v| v.parse::<f64>().ok()).is_some_and(|b| b > 1.) {
        return Some("Did not fit in memory and used the disk. More work_mem, or fewer rows and columns, makes it faster.".into());
    }
    if let (Some(real), Some(guess)) = (s.rows, s.rows_expected) {
        let guess = guess * s.turns.unwrap_or(1.).max(1.);
        let (more, less) = (real.max(1.), guess.max(1.));
        if (more / less > 20. || less / more > 100.) && more.max(less) > 1000. {
            let what = if kind.is_postgres() { "ANALYZE on its tables" } else if kind.is_mysql() { "ANALYZE TABLE on its tables" } else { "UPDATE STATISTICS on its tables" };
            return Some(format!("The server expected {} rows and got {}, so it may have picked the wrong way. {what} gives it fresh numbers.", number(guess), number(real)));
        }
    }
    let rows = s.rows.or(s.rows_expected).unwrap_or(0.);
    if reads_all && s.turns.is_some_and(|t| t > 10.) && rows > 1000. {
        return Some(format!("Reads the whole table {} times. An index on the column it is joined by would help.", number(s.turns.unwrap_or(0.))));
    }
    if reads_all && s.share.is_some_and(|v| v > 0.3) && rows.max(left_out.unwrap_or(0.)) > 10_000. && fact("Filter").is_some() {
        return Some("Reads the whole table and then filters. An index for the condition may help.".into());
    }
    None
}

/// A step's name in plain words, where it is a common one.
fn plain(name: &str, on: &str) -> String {
    let n = name.to_lowercase();
    let the = if on.is_empty() { "the rows".to_string() } else { on.to_string() };
    let has = |w: &str| n.contains(w);
    if has("index only") || has("covering index") || n == "index" {
        format!("Reads {the} from an index alone")
    } else if has("bitmap heap") {
        format!("Fetches the rows found in the index from {the}")
    } else if has("bitmap index") {
        format!("Finds rows in the index {the}")
    } else if has("lookup") && (has("key") || has("rid")) {
        format!("Fetches the other columns from {the}, row by row")
    } else if has("index seek") || has("index lookup") || has("index range") || has("index scan") && !has("clustered") || has("index search") {
        format!("Finds rows of {the} with an index")
    } else if has("clustered index scan") || has("seq scan") || has("table scan") || has("fullscan") || n == "scan" {
        format!("Reads all of {the}")
    } else if has("nested loop") {
        "For each row of the first, looks up the second".into()
    } else if has("hash join") || has("hash match") && !has("aggregate") {
        "Joins the two with a hash table".into()
    } else if has("merge join") {
        "Joins the two, both in the same order".into()
    } else if n == "hash" {
        "Puts the rows in a hash table".into()
    } else if has("aggregate") || has("group") || has("agg") {
        "Groups the rows and works out totals".into()
    } else if has("sort") || has("top-n") || has("topn") {
        "Puts the rows in order".into()
    } else if has("limit") || n == "top" {
        "Stops when there are enough rows".into()
    } else if has("materialize") || has("spool") || has("temporary") {
        "Keeps rows aside to read them again".into()
    } else if has("gather") || has("parallelism") {
        "Collects rows from parallel workers".into()
    } else if has("append") || has("union") || has("concatenation") {
        "Puts several results together".into()
    } else if n.starts_with("filter") {
        "Leaves out rows that do not fit".into()
    } else {
        String::new()
    }
}

fn postgres(json: &str) -> Result<Plan> {
    let v: Json = serde_json::from_str(json)?;
    let top = &v[0];
    let steps = top.get("Plan").map(|p| pg_step(p, 1.)).into_iter().collect();
    let ms = top["Execution Time"].as_f64().map(|e| e + top["Planning Time"].as_f64().unwrap_or(0.));
    Ok(Plan { steps, measured: false, ms })
}

fn pg_step(p: &Json, workers: f64) -> Step {
    let s = |k: &str| p[k].as_str().unwrap_or_default().to_string();
    let n = |k: &str| p[k].as_f64();
    let node = s("Node Type");
    let mut name = match s("Join Type").as_str() {
        "" | "Inner" => node.clone(),
        // "Hash Left Join", as EXPLAIN writes it.
        join => match node.strip_suffix(" Join") {
            Some(kind) => format!("{kind} {join} Join"),
            None => format!("{node} {join} Join"),
        },
    };
    if node == "ModifyTable" {
        name = s("Operation");
    }
    let table = s("Relation Name");
    let alias = s("Alias");
    let mut on = if !table.is_empty() && !alias.is_empty() && alias != table { format!("{table} {alias}") } else if table.is_empty() { s("CTE Name") + &s("Function Name") } else { table };
    if on.is_empty() {
        on = s("Index Name");
    }
    let turns = n("Actual Loops");
    let mut facts = vec![];
    let list = |v: &Json| match v {
        Json::String(s) => Some(s.clone()),
        Json::Array(a) => Some(a.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(", ")),
        Json::Number(n) => Some(n.to_string()),
        _ => None,
    };
    for (key, label) in [
        ("Index Name", "Index"),
        ("Index Cond", "Index condition"),
        ("Hash Cond", "Joined by"),
        ("Merge Cond", "Joined by"),
        ("Join Filter", "Join filter"),
        ("Filter", "Filter"),
        ("Recheck Cond", "Recheck"),
        ("Group Key", "Grouped by"),
        ("Sort Key", "Sorted by"),
        ("Sort Method", "Sort method"),
        ("Sort Space Type", "Sort Space Type"),
        ("Workers Launched", "Workers"),
        ("Subplan Name", "Part of the query"),
    ] {
        if let Some(v) = p.get(key).and_then(list) {
            facts.push((label.to_string(), v));
        }
    }
    if n("Hash Batches").is_some_and(|b| b > 1.) {
        facts.push(("Hash Batches".into(), p["Hash Batches"].to_string()));
    }
    if let Some(out) = n("Rows Removed by Filter").filter(|r| *r > 0.) {
        facts.push(("Rows left out".into(), number_exact(out * turns.unwrap_or(1.))));
    }
    let (hit, read) = (n("Shared Hit Blocks").unwrap_or(0.), n("Shared Read Blocks").unwrap_or(0.));
    if hit + read > 0. {
        facts.push(("Pages".into(), format!("{} from memory, {} from disk", number(hit), number(read))));
    }
    let below_workers = if node.starts_with("Gather") { n("Workers Launched").unwrap_or(0.) + 1. } else { workers };
    Step {
        name,
        on,
        facts,
        rows_expected: n("Plan Rows"),
        rows: n("Actual Rows").map(|r| r * turns.unwrap_or(1.)),
        turns,
        // Per turn; parallel turns happen at the same time.
        ms: n("Actual Total Time").map(|t| t * (turns.unwrap_or(1.) / workers).max(if turns == Some(0.) { 0. } else { 1. })),
        cost: n("Total Cost"),
        below: p["Plans"].as_array().into_iter().flatten().map(|c| pg_step(c, below_workers)).collect(),
        ..Default::default()
    }
}

fn number_exact(n: f64) -> String {
    format!("{n:.0}")
}

/// Puts steps that come with their depth into a tree.
fn tree(list: Vec<(usize, Step)>) -> Vec<Step> {
    fn take(list: &mut std::iter::Peekable<std::vec::IntoIter<(usize, Step)>>, depth: usize) -> Vec<Step> {
        let mut out = vec![];
        while list.peek().is_some_and(|(d, _)| *d >= depth) {
            let (d, mut s) = list.next().unwrap();
            s.below = take(list, d + 1);
            out.push(s);
        }
        out
    }
    take(&mut list.into_iter().peekable(), 0)
}

/// The number after `key` in "(cost=1.5 rows=20)".
fn after(line: &str, key: &str) -> Option<f64> {
    let at = line.find(key)? + key.len();
    let end = line[at..].find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | 'e' | '+' | '-'))).map_or(line.len(), |e| at + e);
    let v = &line[at..end];
    // "1.5..20": the second is the one for all rows.
    v.rsplit("..").next()?.parse().ok()
}

/// MySQL's `-> Step  (cost=… rows=…) (actual time=… rows=… loops=…)`.
fn mysql_tree(all: &str) -> Plan {
    let mut list = vec![];
    for line in all.lines() {
        let Some(at) = line.find("-> ") else { continue };
        let body = &line[at + 3..];
        let cut = ["  (cost=", "  (actual", "  (never", " (cost=", " (actual", " (never"].iter().filter_map(|m| body.find(m)).min().unwrap_or(body.len());
        let (what, numbers) = body.split_at(cut);
        let (cost, actual) = numbers.split_once("(actual").map_or((numbers, None), |(c, a)| (c, Some(a)));
        let turns = actual.and_then(|a| after(a, "loops="));
        let (name, rest) = what.split_once(':').map_or((what, ""), |(n, r)| (n, r.trim()));
        let (name, on) = name.split_once(" on ").unwrap_or((name, ""));
        let mut facts = vec![];
        let on = match on.split_once(" using ") {
            Some((t, index)) => {
                let (index, cond) = index.split_once(" (").unwrap_or((index, ""));
                facts.push(("Index".to_string(), index.trim().to_string()));
                if !cond.is_empty() {
                    facts.push(("Index condition".to_string(), cond.trim_end().trim_end_matches(')').to_string()));
                }
                t
            }
            None => on,
        };
        if !rest.is_empty() {
            facts.push((if name == "Filter" { "Filter" } else { "Detail" }.to_string(), rest.to_string()));
        }
        let per_turn = |k: &str| actual.and_then(|a| after(a, k)).map(|v| v * turns.unwrap_or(1.));
        list.push((
            at / 4,
            Step { name: name.trim().into(), on: on.trim().into(), facts, rows_expected: after(cost, "rows="), rows: per_turn("rows="), turns, ms: per_turn("actual time=").or_else(|| per_turn(" time=")), cost: after(cost, "cost="), ..Default::default() },
        ));
    }
    Plan { steps: tree(list), ..Default::default() }
}

fn column<'a>(r: &'a QueryResult, name: &str) -> impl Fn(&[Value]) -> Option<String> + 'a {
    let at = r.columns.iter().position(|c| c.name.eq_ignore_ascii_case(name));
    move |row| at.and_then(|i| row.get(i)).filter(|v| !v.is_null()).map(text).filter(|s| !s.is_empty())
}

/// MariaDB's and old MySQL's table: a line for each table, in the order it is
/// read.
fn flat(r: &QueryResult) -> Plan {
    let (table, kind, key, rows, real, extra, select, refers) = (column(r, "table"), column(r, "type"), column(r, "key"), column(r, "rows"), column(r, "r_rows"), column(r, "Extra"), column(r, "select_type"), column(r, "ref"));
    let kept = column(r, "r_filtered");
    let num = |v: Option<String>| v.and_then(|v| v.parse::<f64>().ok());
    let steps = r
        .rows
        .iter()
        .map(|row| {
            let how = kind(row).unwrap_or_default();
            let on = table(row).unwrap_or_default();
            let how = how.to_lowercase();
            let name = match how.as_str() {
                "all" => "Table scan",
                "index" => "Covering index scan",
                "range" => "Index range scan",
                "ref" | "eq_ref" | "const" | "ref_or_null" | "system" => "Index lookup",
                "" => "Step",
                other => other,
            };
            let mut facts = vec![];
            let mut add = |k: &str, v: Option<String>| facts.extend(v.map(|v| (k.to_string(), v)));
            add("Index", key(row));
            add("Compared with", refers(row));
            add("Kind of query", select(row).filter(|s| s != "SIMPLE"));
            add("Detail", extra(row));
            // It counts the rows before the condition.
            let kept = num(kept(row)).unwrap_or(100.) / 100.;
            let read = num(real(row));
            add("Rows left out", read.filter(|_| kept < 1.).map(|r| number_exact(r * (1. - kept))));
            Step { name: name.to_string(), on, facts, rows_expected: num(rows(row)), rows: read.map(|r| r * kept), ..Default::default() }
        })
        .collect();
    Plan { steps, ..Default::default() }
}

fn tidb(r: &QueryResult) -> Plan {
    let (id, guess, real, on, info, run) = (column(r, "id"), column(r, "estRows"), column(r, "actRows"), column(r, "access object"), column(r, "operator info"), column(r, "execution info"));
    let list = r.rows.iter().map(|row| {
        let id = id(row).unwrap_or_default();
        let name = id.trim_start_matches(|c: char| !c.is_alphanumeric());
        let depth = (id.chars().count() - name.chars().count()) / 2;
        let name = name.split(['(', ' ']).next().unwrap_or(name);
        let name = name.rsplit_once('_').filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit())).map_or(name, |(n, _)| n).to_string();
        let num = |v: Option<String>| v.and_then(|v| v.parse().ok());
        let facts = info(row).map(|v| ("Detail".to_string(), v)).into_iter().collect();
        let ms = run(row).and_then(|r| go_time(r.split("time:").nth(1)?.split([',', ' ', '}']).next()?));
        let on = on(row).unwrap_or_default().trim_start_matches("table:").to_string();
        (depth, Step { name, on, facts, rows_expected: num(guess(row)), rows: num(real(row)), ms, ..Default::default() })
    });
    Plan { steps: tree(list.collect()), ..Default::default() }
}

/// "1.2ms", "350.4µs", "2.01s".
fn go_time(t: &str) -> Option<f64> {
    for (unit, times) in [("ms", 1.), ("µs", 0.001), ("us", 0.001), ("ns", 0.000001), ("s", 1000.)] {
        if let Some(n) = t.strip_suffix(unit) {
            return n.parse::<f64>().ok().map(|n| n * times);
        }
    }
    None
}

fn sqlite(r: &QueryResult) -> Plan {
    let mut steps: Vec<(i64, i64, Step)> = r
        .rows
        .iter()
        .map(|row| {
            let n = |i: usize| if let Some(Value::Int(n)) = row.get(i) { *n } else { 0 };
            let detail = row.last().map(text).unwrap_or_default();
            let mut s = Step { name: detail.clone(), ..Default::default() };
            for (start, name) in [("SCAN ", "Scan"), ("SEARCH ", "Index search")] {
                if let Some(rest) = detail.strip_prefix(start) {
                    let (on, how) = rest.split_once(" USING ").unwrap_or((rest, ""));
                    s.name = name.into();
                    s.on = on.trim_start_matches("TABLE ").into();
                    if !how.is_empty() {
                        s.facts.push(("Uses".into(), how.to_string()));
                        if name == "Scan" {
                            s.says = format!("Reads all of {} in the order of an index", s.on);
                        }
                    }
                    if how.starts_with("AUTOMATIC") {
                        s.hint = Some("SQLite builds this index again for every run. A real index on the column would save that.".into());
                    }
                }
            }
            if let Some(what) = detail.strip_prefix("USE TEMP B-TREE FOR ") {
                s.name = "Temporary sort".into();
                s.facts.push(("For".into(), what.to_lowercase()));
                s.says = "Puts the rows in order, as no index has them so".into();
            }
            (n(0), n(1), s)
        })
        .collect();
    // From the last up, so that each is whole before it goes under its parent.
    let mut out: Vec<Step> = vec![];
    while let Some((_, parent, mut s)) = steps.pop() {
        s.below.reverse();
        match steps.iter_mut().rev().find(|(i, ..)| *i == parent) {
            Some((.., p)) => p.below.push(s),
            None => out.push(s),
        }
    }
    out.reverse();
    Plan { steps: out, ..Default::default() }
}

/// SQL Server's SHOWPLAN_ALL, or STATISTICS PROFILE when it ran.
fn mssql(r: &QueryResult) -> Plan {
    let (node, parent, op, logical, arg, guess, cost, real, turns, each) = (
        column(r, "NodeId"),
        column(r, "Parent"),
        column(r, "PhysicalOp"),
        column(r, "LogicalOp"),
        column(r, "Argument"),
        column(r, "EstimateRows"),
        column(r, "TotalSubtreeCost"),
        column(r, "Rows"),
        column(r, "Executes"),
        column(r, "EstimateExecutions"),
    );
    let num = |v: Option<String>| v.and_then(|v| v.parse::<f64>().ok());
    let mut steps: Vec<(String, String, Step)> = r
        .rows
        .iter()
        .filter(|row| op(row).is_some())
        .map(|row| {
            let name = op(row).unwrap_or_default();
            let argument = arg(row).unwrap_or_default();
            let mut facts = vec![];
            if let Some(l) = logical(row).filter(|l| *l != name) {
                facts.push(("Does".to_string(), l));
            }
            // OBJECT:([db].[dbo].[orders].[pk_orders] AS [o]), SEEK:(…)
            let on = argument.split("OBJECT:(").nth(1).and_then(|t| t.split(')').next()).unwrap_or_default().replace(['[', ']'], "");
            let on = on.split(" AS ").next().unwrap_or_default().split('.').skip(2).collect::<Vec<_>>().join(".");
            if !argument.is_empty() {
                facts.push(("Detail".to_string(), argument));
            }
            let s = Step { name, on, facts, rows_expected: num(guess(row)).map(|g| g * num(each(row)).unwrap_or(1.)), rows: num(real(row)), turns: num(turns(row)), cost: num(cost(row)), ..Default::default() };
            (node(row).unwrap_or_default(), parent(row).unwrap_or_default(), s)
        })
        .collect();
    let mut out: Vec<Step> = vec![];
    while let Some((_, parent, mut s)) = steps.pop() {
        s.below.reverse();
        match steps.iter_mut().rev().find(|(i, ..)| *i == parent) {
            Some((.., p)) => p.below.push(s),
            None => out.push(s),
        }
    }
    out.reverse();
    Plan { steps: out, ..Default::default() }
}

/// ClickHouse's JSON, with how much of the table its keys leave to read.
fn clickhouse(json: &str) -> Result<Plan> {
    fn step(p: &Json) -> Step {
        let name = p["Node Type"].as_str().unwrap_or_default().to_string();
        let about = p["Description"].as_str().unwrap_or_default().to_string();
        let reads = name.starts_with("ReadFrom");
        let mut facts = vec![];
        let mut hint = None;
        for i in p["Indexes"].as_array().into_iter().flatten() {
            let n = |k: &str| i[k].as_u64();
            let text = |k: &str| i[k].as_str().unwrap_or_default().to_string();
            let kind = [text("Type"), text("Name")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
            let mut says = text("Condition");
            if let (Some(all), Some(left)) = (n("Initial Granules"), n("Selected Granules")) {
                says = format!("{says}, reads {left} of {all} granules").trim_start_matches(", ").to_string();
                if kind == "PrimaryKey" && all == left && all > 100 {
                    hint = Some("Reads every part of the table, as the condition is not on the first columns of its ORDER BY.".to_string());
                }
            }
            facts.push((kind, says));
        }
        if !reads && !about.is_empty() {
            facts.push(("Detail".into(), about.clone()));
        }
        let says = match name.as_str() {
            "Expression" => "Works out the columns".into(),
            _ if reads => format!("Reads {about}"),
            _ => String::new(),
        };
        Step { says, on: if reads { about } else { String::new() }, name, facts, hint, below: p["Plans"].as_array().into_iter().flatten().map(step).collect(), ..Default::default() }
    }
    let v: Json = serde_json::from_str(json)?;
    Ok(Plan { steps: v.as_array().into_iter().flatten().filter_map(|q| q.get("Plan")).map(step).collect(), ..Default::default() })
}

/// CockroachDB's "└── • scan" lines, with facts under each.
fn indented(all: &str) -> Plan {
    let mut list: Vec<(usize, Step)> = vec![];
    let mut ms = None;
    for line in all.lines() {
        if let Some((before, name)) = line.split_once('•') {
            list.push((before.chars().count() / 4, Step { name: name.trim().to_string(), ..Default::default() }));
        } else if let Some((key, value)) = line.trim_matches(|c: char| c.is_whitespace() || "│├└─".contains(c)).split_once(": ") {
            let (key, value) = (key.trim(), value.trim());
            let first = value.split_whitespace().next().unwrap_or_default().replace(',', "");
            let Some((_, s)) = list.last_mut() else {
                if key == "execution time" {
                    ms = go_time(value);
                }
                continue;
            };
            match key {
                "table" => s.on = value.to_string(),
                "estimated row count" => s.rows_expected = first.parse().ok(),
                "actual row count" => s.rows = first.parse().ok(),
                _ => s.facts.push((if key == "filter" { "Filter".into() } else { key.to_string() }, value.to_string())),
            }
        }
    }
    Plan { steps: tree(list), ms, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_well() {
        assert_eq!([number(1234567.), number(4000.), number(0.5), number(2e9), number(12.7)], ["1.2 million", "4,000", "0.5", "2 billion", "13"]);
        assert_eq!((go_time("350.4µs"), go_time("2s")), (Some(0.3504), Some(2000.)));
    }

    #[test]
    fn mysql_text_becomes_steps() {
        let mut p = mysql_tree("-> Limit: 5 row(s)  (cost=10.5 rows=5) (actual time=0.1..0.5 rows=5 loops=1)\n    -> Nested loop inner join  (cost=10.5 rows=20) (actual time=0.1..0.4 rows=5 loops=1)\n        -> Table scan on o  (cost=2 rows=20) (actual time=0.05..0.1 rows=5 loops=1)\n        -> Single-row index lookup on c using PRIMARY (id=o.c_id)  (cost=0.25 rows=1) (actual time=0.01..0.02 rows=1 loops=5)\n");
        p.weigh();
        let list = p.list();
        assert_eq!(list.iter().map(|(d, s)| (*d, s.name.as_str(), s.on.as_str())).collect::<Vec<_>>(), [(0, "Limit", ""), (1, "Nested loop inner join", ""), (2, "Table scan", "o"), (2, "Single-row index lookup", "c")]);
        assert_eq!((list[3].1.rows, list[3].1.turns), (Some(5.), Some(5.)));
        assert_eq!(list[3].1.facts, [("Index".to_string(), "PRIMARY".to_string()), ("Index condition".into(), "id=o.c_id".into())]);
        let shares: f64 = list.iter().filter_map(|(_, s)| s.share).sum();
        assert!((shares - 1.).abs() < 1e-9 && (p.ms.unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn cockroach_text_becomes_steps() {
        let p = indented("distribution: local\nexecution time: 2ms\n\n• filter\n│ estimated row count: 1\n│ filter: a = 1\n│\n└── • scan\n      actual row count: 1,200\n      table: t@t_pkey\n      spans: FULL SCAN\n");
        let list = p.list();
        assert_eq!((list.len(), list[1].0, list[1].1.on.as_str(), list[1].1.rows, p.ms), (2, 1, "t@t_pkey", Some(1200.), Some(2.)));
    }
}
