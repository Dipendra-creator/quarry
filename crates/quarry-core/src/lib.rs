//! Quarry core: everything a database client does, without any UI.
//!
//! The GPUI app and the AI tool layer (`quarry-ai`) are both thin clients of
//! [`session::Session`], so every feature is reachable programmatically.

pub mod address;
pub mod alter;
pub mod backup;
pub mod changes;
pub mod commands;
pub mod chart;
pub mod choices;
pub mod clip;
pub mod clone;
pub mod compare;
pub mod copy;
pub mod driver;
pub mod diagram;
pub mod doctor;
pub mod dump;
pub mod everywhere;
pub mod export;
pub mod hint;
pub mod import;
pub mod links;
pub mod looks;
pub mod madeup;
pub mod model;
pub mod mongo_shell;
pub mod newtable;
pub mod origin;
pub mod plan;
pub mod profile;
pub mod query;
pub mod risk;
pub mod schema;
pub mod session;
pub mod shell_env;
pub mod sql;
pub mod sqlfiles;
pub mod ssh;
pub mod ssh_config;
pub mod store;
pub mod tabs;
pub mod testcopy;
pub mod testing;
pub mod transaction;
pub mod transfer;
pub mod triggers;
pub mod types;
pub mod undo;
pub mod users;
pub mod value;
pub mod versions;
pub mod workbench;

pub use changes::{KeyKind, RowChange};
pub use model::{AiAccess, ConnTag, ConnectionConfig, ConnectionGroup, DriverKind, SafeMode, SslMode};
pub use query::{BrowseRequest, Filter, FilterOp, QueryResult, ResultColumn, Sort};
pub use schema::{ColumnInfo, ForeignKeyInfo, IndexInfo, Item, ItemKind, TableRef, TableStructure};
pub use session::{Outcome, Session, SessionManager, StatementOutcome};
pub use value::Value;

/// Shared Tokio runtime for database I/O, for hosts (like the GPUI app)
/// that do not run on Tokio themselves.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("quarry-db")
            .build()
            .expect("failed to start the database runtime")
    })
}
