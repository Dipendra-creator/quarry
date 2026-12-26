//! One query on several databases: those of a server, the schemas of a
//! database (one per customer, as some keep them) or other connections. The
//! answers come back as one result that says which row is from where.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use futures_util::{StreamExt as _, stream};
use tokio::sync::Notify;

use crate::model::{ConnectionConfig, DriverKind};
use crate::query::{QueryResult, ResultColumn};
use crate::session::Session;
use crate::sql;
use crate::value::Value;

/// Asked at the same time.
const TOGETHER: usize = 6;

#[derive(Clone, Debug)]
pub struct Place {
    pub name: String,
    pub config: ConnectionConfig,
    pub schema: Option<String>,
}

impl Session {
    /// Another database of the same server, through the same SSH tunnel.
    pub fn place(&self, database: &str) -> Place {
        let mut config = self.connected_with();
        config.database = database.to_string();
        Place { name: database.to_string(), config, schema: None }
    }

    /// A schema of the database that is open.
    pub fn place_in(&self, schema: &str) -> Place {
        Place { name: schema.to_string(), schema: Some(schema.to_string()), ..self.place(&self.database()) }
    }
}

/// Whether `sql` is one statement that only reads; anything else would be
/// hard to take back in so many places.
pub fn check(kind: DriverKind, sql: &str) -> Result<()> {
    match sql::split_for(kind, sql).as_slice() {
        [one] if sql::is_read_only_for(kind, &one.text) => Ok(()),
        [_] => bail!("Only a query that just reads can run on several databases at once."),
        [] => bail!("There is no query."),
        _ => bail!("Select one statement. Several databases can answer one at a time."),
    }
}

/// A run that can be stopped.
#[derive(Default)]
pub struct Run {
    stopped: AtomicBool,
    stop: Notify,
    open: Mutex<Vec<Arc<Session>>>,
}

pub struct Answer {
    pub result: QueryResult,
    /// Those that gave no rows but an error, and which.
    pub failed: Vec<(String, String)>,
}

impl Run {
    pub async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.stop.notify_waiters();
        let open = std::mem::take(&mut *self.open.lock().unwrap());
        for s in open {
            let _ = s.driver().cancel().await;
        }
    }

    async fn one(&self, place: &Place, sql: &str, limit: Option<u32>) -> Result<QueryResult> {
        let work = async {
            let s = Session::connect(place.config.clone()).await?;
            self.open.lock().unwrap().push(s.clone());
            if let Some(schema) = &place.schema {
                s.use_schema(schema).await?;
            }
            let r = s.driver().execute(&sql::apply_auto_limit_for(s.kind(), sql, limit)).await;
            self.open.lock().unwrap().retain(|o| !Arc::ptr_eq(o, &s));
            r
        };
        let stop = self.stop.notified();
        if self.stopped.load(Ordering::SeqCst) {
            bail!("Stopped.");
        }
        tokio::select! {
            r = work => r,
            _ = stop => bail!("Stopped."),
        }
    }

    /// `limit` is for each place. Columns are matched by name, so a table that
    /// has one more somewhere still fits.
    pub async fn ask(&self, places: &[Place], sql: &str, limit: Option<u32>) -> Result<Answer> {
        let Some(first) = places.first() else { bail!("No database is chosen.") };
        check(first.config.driver, sql)?;
        let started = std::time::Instant::now();
        let jobs: Vec<_> = places.iter().map(|p| self.one(p, sql, limit)).collect();
        let answers: Vec<_> = stream::iter(jobs).buffered(TOGETHER).collect().await;
        let mut all = vec![];
        let mut failed = vec![];
        for (p, a) in places.iter().zip(answers) {
            match a {
                Ok(r) => all.push((p.name.clone(), r)),
                Err(e) => failed.push((p.name.clone(), format!("{e:#}"))),
            }
        }
        let mut result = merge(all);
        result.statement = sql.to_string();
        result.duration_ms = started.elapsed().as_millis() as u64;
        Ok(Answer { result, failed })
    }
}

fn merge(answers: Vec<(String, QueryResult)>) -> QueryResult {
    let mut columns: Vec<ResultColumn> = vec![];
    // Where each answer's columns go; two of one name stay two.
    let mut places = vec![];
    for (_, r) in &answers {
        let mut taken = vec![];
        for c in &r.columns {
            let at = (0..columns.len()).find(|i| columns[*i].name == c.name && !taken.contains(i)).unwrap_or_else(|| {
                columns.push(c.clone());
                columns.len() - 1
            });
            taken.push(at);
        }
        places.push(taken);
    }
    let wide = columns.len();
    let mut name = "database".to_string();
    while columns.iter().any(|c| c.name == name) {
        name.insert(0, '_');
    }
    let mut rows = vec![];
    for ((from, r), taken) in answers.into_iter().zip(places) {
        for row in r.rows {
            let mut out = vec![Value::Null; wide + 1];
            out[0] = Value::Text(from.clone());
            for (v, at) in row.into_iter().zip(&taken) {
                out[at + 1] = v;
            }
            rows.push(out);
        }
    }
    if !columns.is_empty() {
        columns.insert(0, ResultColumn { name, type_name: String::new() });
    }
    QueryResult { columns, rows, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges() {
        let r = |columns: &[&str], rows: &[&[i64]]| QueryResult {
            columns: columns.iter().map(|c| ResultColumn { name: c.to_string(), type_name: String::new() }).collect(),
            rows: rows.iter().map(|r| r.iter().map(|n| Value::Int(*n)).collect()).collect(),
            ..Default::default()
        };
        let m = merge(vec![("a".into(), r(&["id", "n"], &[&[1, 2]])), ("b".into(), r(&["n", "extra"], &[&[3, 4]])), ("c".into(), r(&["id", "id"], &[&[5, 6]]))]);
        assert_eq!(m.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["database", "id", "n", "extra", "id"]);
        let (i, t, n) = (Value::Int, |s: &str| Value::Text(s.into()), Value::Null);
        assert_eq!(m.rows, vec![
            vec![t("a"), i(1), i(2), n.clone(), n.clone()],
            vec![t("b"), n.clone(), i(3), i(4), n.clone()],
            vec![t("c"), i(5), n.clone(), n.clone(), i(6)],
        ]);
        assert_eq!(merge(vec![("a".into(), r(&["database"], &[]))]).columns[0].name, "_database");
    }
}
