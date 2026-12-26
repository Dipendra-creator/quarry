//! App-wide state shared by every window, and the bridge from GPUI tasks to
//! the Tokio runtime the database drivers run on.

use std::future::Future;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::{App, Global, WindowAppearance};
use quarry_ai::assistant::{AiEnv, AiSettings};
use quarry_ai::{Approval, ApprovalGate, Toolbox, bridge};
use quarry_core::session::SessionManager;
use quarry_core::store::{ConnectionStore, SavedQueries, config_dir};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::theme::Look;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Whatever the computer uses.
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn is_dark(self, cx: &App) -> bool {
        match self {
            Appearance::Light => false,
            Appearance::Dark => true,
            Appearance::System => matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub look: Look,
    pub appearance: Appearance,
    /// Size of the text in tables and in the SQL editor.
    pub text_size: u8,
    /// Row limit appended to SELECTs in the SQL editor; `None` = no limit.
    pub query_limit: Option<u32>,
    pub show_row_detail: bool,
    /// Open a connection with the tabs it had when it was closed.
    pub restore_tabs: bool,
    /// Look at what a change would lock or delete before it runs.
    pub check_risk: bool,
    pub ai: AiSettings,
    /// Look for a newer release on GitHub at launch.
    pub check_updates: bool,
    /// Unix time of the last update check.
    pub last_update_check: u64,
    /// Folders of SQL files, by the connection they are shown with.
    pub sql_folders: std::collections::BTreeMap<String, std::path::PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            look: Look::default(),
            appearance: Appearance::default(),
            text_size: 12,
            query_limit: Some(300),
            show_row_detail: true,
            restore_tabs: true,
            check_risk: true,
            ai: AiSettings::default(),
            check_updates: true,
            last_update_check: 0,
            sql_folders: Default::default(),
        }
    }
}

/// Sizes to pick from for tables and SQL.
pub const TEXT_SIZES: [u8; 7] = [11, 12, 13, 14, 16, 18, 20];

impl Settings {
    fn path() -> std::path::PathBuf {
        config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(config_dir());
        let _ = std::fs::write(Self::path(), serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

pub struct AppState {
    pub store: ConnectionStore,
    pub saved: SavedQueries,
    pub sessions: Arc<SessionManager>,
    pub settings: Settings,
    /// AI tools on the open sessions, used by the assistant and, through the
    /// bridge, by `quarry-mcp`.
    pub toolbox: Arc<Toolbox>,
    pub gate: Arc<ApprovalGate>,
}

impl Global for AppState {}

impl AppState {
    /// Returns the changes AI tools ask the user to approve.
    pub fn init(cx: &mut App) -> Result<UnboundedReceiver<Approval>> {
        let settings = Settings::load();
        let sessions = Arc::new(SessionManager::default());
        let (gate, approvals) = ApprovalGate::new(settings.ai.writes);
        let toolbox = Arc::new(Toolbox::new(ConnectionStore::load()?, sessions.clone()).with_gate(gate.clone()));
        // Without the bridge only the CLI backends and external agents lose access.
        if let Err(e) = quarry_core::runtime().block_on(bridge::serve(toolbox.clone())) {
            eprintln!("AI bridge not started: {e:#}");
        }
        cx.set_global(AppState { store: ConnectionStore::load()?, saved: SavedQueries::load()?, sessions, settings, toolbox, gate });
        Ok(approvals)
    }

    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }

    pub fn ai_env(&self) -> AiEnv {
        AiEnv { toolbox: self.toolbox.clone(), mcp_command: mcp_exe(), mcp_args: vec!["--attach".into(), bridge::info_path().to_string_lossy().into_owned()] }
    }
}

/// `quarry-mcp`, installed next to the app.
pub fn mcp_exe() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name(format!("quarry-mcp{}", std::env::consts::EXE_SUFFIX))
}

/// Runs a database future on the Tokio runtime; await it from a GPUI task.
pub fn db<T, F>(fut: F) -> impl Future<Output = Result<T>>
where
    T: Send + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
{
    let handle = quarry_core::runtime().spawn(fut);
    async move { handle.await? }
}
