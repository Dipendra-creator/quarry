//! "Backup database" and "Restore database" of the connections window.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::*;
use quarry_core::{ConnectionConfig, backup as core};

use crate::picker::{self, PickerItem};
use crate::prompt;
use crate::state::{AppState, db};

fn pick_connection(title: &'static str, window: &mut Window, cx: &mut App, then: impl Fn(ConnectionConfig, &mut Window, &mut App) + 'static) {
    let conns: Vec<ConnectionConfig> = AppState::get(cx).store.list.connections.clone();
    if conns.is_empty() {
        prompt::info(title, "Create a connection first.", window, cx);
        return;
    }
    let items = conns
        .iter()
        .map(|c| PickerItem { label: c.display_name(), detail: c.driver.label().into(), icon: IconName::Database })
        .collect();
    picker::open(title, "Search for connection...", items, window, cx, move |ix, window, cx| {
        if let Some(c) = AppState::get(cx).store.resolve(&conns[ix].id) {
            then(c, window, cx);
        }
    });
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(Into::into).unwrap_or_else(|| ".".into())
}

pub fn open_backup(window: &mut Window, cx: &mut App) {
    pick_connection("Backup database", window, cx, |config, window, cx| {
        let stem = if config.database.is_empty() { config.display_name() } else { config.database.clone() };
        let name = format!("{stem}.{}", core::extension(config.driver));
        let rx = cx.prompt_for_new_path(&home(), Some(&name));
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(path))) = rx.await else { return };
                let r = db(async move {
                    let notes = core::backup(&config, &path).await?;
                    let saved = format!("Saved to {}", path.display());
                    Ok(if notes.is_empty() { saved } else { format!("{saved}\n\n{}", notes.join("\n")) })
                })
                .await;
                let _ = cx.update(|window, cx| match r {
                    Ok(msg) => prompt::info("Backup finished", &msg, window, cx),
                    Err(e) => prompt::error("Backup failed", &format!("{e:#}"), window, cx),
                });
            })
            .detach();
    });
}

pub fn open_restore(window: &mut Window, cx: &mut App) {
    pick_connection("Restore database", window, cx, |config, window, cx| {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = rx.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                let r = db(async move { core::restore(config, path).await }).await;
                let _ = cx.update(|window, cx| match r {
                    Ok(msg) => prompt::info("Restore finished", &msg, window, cx),
                    Err(e) => prompt::error("Restore failed", &format!("{e:#}"), window, cx),
                });
            })
            .detach();
    });
}
