//! Transactions that the user holds open, and stopping what is running.
//!
//! With manual commit on, the first statement that changes something opens a
//! transaction, and it stays open until Commit or Roll back. Everything that
//! runs meanwhile, saves in the grid included, becomes a part of it. The same
//! holds after a `BEGIN` typed in the editor.

use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Result, bail};
use chrono::{DateTime, Local};

use crate::model::DriverKind;
use crate::session::Session;
use crate::sql;
use crate::value::Value;

/// A transaction that is open on this connection.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenTransaction {
    pub since: DateTime<Local>,
    /// Statements in it that changed something.
    pub changes: u32,
    /// The newest saved change from before it.
    undo_mark: u64,
}

#[derive(Default)]
pub(crate) struct Tx {
    manual: bool,
    open: Option<OpenTransaction>,
}

impl Tx {
    pub(crate) fn new(manual: bool) -> Self {
        Self { manual, open: None }
    }
}

const POINT: &str = "quarry_step";

/// Statements that commit by themselves on MySQL, whatever is open.
const MYSQL_COMMITS: [&str; 8] = ["CREATE", "ALTER", "DROP", "TRUNCATE", "RENAME", "GRANT", "REVOKE", "LOCK"];

pub(crate) enum Edge {
    Begins,
    Ends { rolls_back: bool },
}

/// Whether a statement opens or ends a transaction.
pub(crate) fn edge(statement: &str) -> Option<Edge> {
    let words: Vec<String> = sql::top_level_words(statement).into_iter().take(3).map(|w| w.to_uppercase()).collect();
    let word = |i: usize| words.get(i).map(String::as_str).unwrap_or_default();
    match (word(0), word(1)) {
        ("START", "TRANSACTION") => Some(Edge::Begins),
        // T-SQL's BEGIN ... END is a block, SQLite and PostgreSQL's BEGIN is not.
        ("BEGIN", "" | "TRAN" | "TRANSACTION" | "WORK" | "ISOLATION" | "READ" | "IMMEDIATE" | "EXCLUSIVE" | "DEFERRED") => Some(Edge::Begins),
        ("COMMIT", next) if next != "PREPARED" => Some(Edge::Ends { rolls_back: false }),
        ("END", "" | "TRANSACTION" | "WORK") => Some(Edge::Ends { rolls_back: false }),
        ("ABORT", _) => Some(Edge::Ends { rolls_back: true }),
        ("ROLLBACK", "" | "WORK" | "AND") => Some(Edge::Ends { rolls_back: true }),
        ("ROLLBACK", "TRAN" | "TRANSACTION") if matches!(word(2), "" | "AND") => Some(Edge::Ends { rolls_back: true }),
        _ => None,
    }
}

impl Session {
    pub fn manual_commit(&self) -> bool {
        self.tx.lock().unwrap().manual
    }

    /// Turns manual commit on or off. Refuses to turn it off while something
    /// is open, since that would have to guess what to do with it.
    pub fn set_manual_commit(&self, on: bool) -> Result<()> {
        if !self.kind().is_relational() {
            bail!("{} has no transactions that Quarry can hold open", self.kind().label());
        }
        if !on {
            self.ensure_no_transaction()?;
        }
        self.tx.lock().unwrap().manual = on;
        Ok(())
    }

    pub fn transaction(&self) -> Option<OpenTransaction> {
        self.tx.lock().unwrap().open.clone()
    }

    pub fn ensure_no_transaction(&self) -> Result<()> {
        if self.transaction().is_some() {
            bail!("a transaction is open on {}. Commit it or roll it back first", self.config.display_name());
        }
        Ok(())
    }

    pub async fn commit(&self) -> Result<()> {
        self.end("COMMIT", false).await
    }

    pub async fn rollback(&self) -> Result<()> {
        self.end("ROLLBACK", true).await
    }

    async fn end(&self, statement: &str, rolls_back: bool) -> Result<()> {
        if self.transaction().is_none() {
            bail!("no transaction is open");
        }
        self.record_history(statement);
        self.driver().execute(statement).await?;
        self.closed(rolls_back);
        Ok(())
    }

    pub(crate) fn opened(&self) {
        let undo_mark = self.undo.lock().unwrap().newest();
        self.tx.lock().unwrap().open.get_or_insert(OpenTransaction { since: Local::now(), changes: 0, undo_mark });
    }

    /// The transaction is over. What it had saved cannot be undone when it
    /// never happened.
    pub(crate) fn closed(&self, rolled_back: bool) {
        let open = self.tx.lock().unwrap().open.take();
        if let Some(open) = open.filter(|_| rolled_back) {
            self.undo.lock().unwrap().forget_after(open.undo_mark);
        }
    }

    /// With manual commit on, opens a transaction before the first change.
    pub(crate) async fn begin_if_manual(&self) -> Result<()> {
        if !self.manual_commit() || self.transaction().is_some() {
            return Ok(());
        }
        let begin = match self.kind().base() {
            DriverKind::MySql | DriverKind::MariaDb => "START TRANSACTION",
            DriverKind::SqlServer => "BEGIN TRANSACTION",
            _ => "BEGIN",
        };
        self.driver().execute(begin).await?;
        self.opened();
        Ok(())
    }

    /// Counts a change that ran; notes when it ended the transaction itself.
    pub(crate) fn changed(&self, statement: &str) {
        let commits = self.kind().is_mysql() && MYSQL_COMMITS.contains(&sql::first_keyword(statement).to_uppercase().as_str());
        if let Some(open) = &mut self.tx.lock().unwrap().open {
            open.changes += 1;
        }
        if commits {
            self.closed(false);
        }
    }

    /// Runs `work` so that a failure takes back only `work`, not all of the
    /// open transaction.
    pub(crate) async fn step<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let server = self.kind() == DriverKind::SqlServer;
        let point = if server { format!("SAVE TRANSACTION {POINT}") } else { format!("SAVEPOINT {POINT}") };
        self.driver().execute(&point).await?;
        match work.await {
            Ok(v) => {
                if !server {
                    // Gone when the work was a statement that commits.
                    let _ = self.driver().execute(&format!("RELEASE SAVEPOINT {POINT}")).await;
                }
                Ok(v)
            }
            Err(e) => {
                let back = if server { format!("ROLLBACK TRANSACTION {POINT}") } else { format!("ROLLBACK TO SAVEPOINT {POINT}") };
                if self.driver().execute(&back).await.is_err() {
                    // The server ended the whole transaction, as some errors do.
                    let _ = self.driver().execute("ROLLBACK").await;
                    self.closed(true);
                    return Err(e.context("the server rolled the whole transaction back"));
                }
                Err(e)
            }
        }
    }

    /// Statements that belong together: all of them happen or none does. In
    /// an open transaction they become a part of it.
    pub(crate) async fn batch(&self, statements: &[String]) -> Result<()> {
        self.begin_if_manual().await?;
        if self.transaction().is_none() {
            return self.driver().execute_batch(statements).await;
        }
        self.step(async {
            for s in statements {
                self.driver().execute(s).await.map_err(|e| e.context(s.clone()))?;
            }
            Ok(())
        })
        .await?;
        statements.iter().for_each(|s| self.changed(s));
        Ok(())
    }

    /// The same, reporting the values the database generated where it can.
    pub(crate) async fn batch_keys(&self, statements: &[(String, Option<String>)]) -> Result<Vec<Option<Value>>> {
        self.begin_if_manual().await?;
        if self.transaction().is_none() {
            return self.driver().execute_batch_keys(statements).await;
        }
        self.batch(&statements.iter().map(|s| s.0.clone()).collect::<Vec<_>>()).await?;
        Ok(vec![None; statements.len()])
    }

    /// Stops what is running. Where the server can stop one statement, the
    /// connection goes on as it was; elsewhere it is closed and opened again,
    /// and the answer is `true`.
    pub async fn stop(&self) -> Result<bool> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let driver = self.driver();
        if let Ok(Ok(true)) = tokio::time::timeout(Duration::from_secs(5), driver.cancel()).await {
            return Ok(false);
        }
        drop(driver);
        self.abandon.notify_waiters();
        self.reconnect().await?;
        Ok(true)
    }

    pub(crate) fn stopped_since(&self, start: u64) -> bool {
        self.stops.load(Ordering::SeqCst) != start
    }

    /// Waits for a query that [`Session::stop`] may end.
    pub(crate) async fn stoppable<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let start = self.stops.load(Ordering::SeqCst);
        let gone = self.abandon.notified();
        let r = tokio::select! {
            r = work => r,
            _ = gone => bail!("Stopped."),
        };
        match r {
            Err(_) if self.stopped_since(start) => bail!("Stopped."),
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_of_transactions() {
        let begins = |s: &str| matches!(edge(s), Some(Edge::Begins));
        let ends = |s: &str| match edge(s) {
            Some(Edge::Ends { rolls_back }) => Some(rolls_back),
            _ => None,
        };
        for s in ["begin", "BEGIN;", "start transaction read only", "/* x */ Begin Transaction", "begin immediate"] {
            assert!(begins(s), "{s}");
        }
        for s in ["BEGIN SELECT 1 END", "start slave", "select 'begin'", "ROLLBACK TO SAVEPOINT a", "ROLLBACK TRANSACTION a", "commit prepared 'x'"] {
            assert!(edge(s).is_none(), "{s}");
        }
        assert_eq!((ends("commit;"), ends("END"), ends("rollback"), ends("Rollback Transaction;")), (Some(false), Some(false), Some(true), Some(true)));
    }
}
