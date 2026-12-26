//! Putting results, tables and files into the workbench, a database of
//! Quarry's own where they can be joined (see `quarry_core::workbench`).

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::BorrowAppContext as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use quarry_core::chart::{count, full};
use quarry_core::newtable::{Sheet, read, table_name};
use quarry_core::workbench::{self, ID, MOST};
use quarry_core::{ConnectionConfig, QueryResult, Session};

use crate::prompt;
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, UI_TEXT};

/// The workbench among the saved connections, put there the first time.
/// `limited`: something goes in that AI tools must not see all of.
fn connection(limited: bool, cx: &mut App) -> Result<ConnectionConfig> {
    let there = AppState::get(cx).store.find(ID).cloned();
    let mut c = there.clone().unwrap_or_else(workbench::config);
    c.ai.hidden |= limited;
    if there.as_ref() != Some(&c) {
        cx.update_global::<AppState, _>(|s, _| s.store.upsert(c.clone()))?;
    }
    Ok(c)
}

/// Opens it, as from the list of connections.
pub fn open(window: &mut Window, cx: &mut App) {
    let config = match connection(false, cx) {
        Ok(c) => c,
        Err(e) => return prompt::error("Could not open the workbench", &format!("{e:#}"), window, cx),
    };
    let sessions = AppState::get(cx).sessions.clone();
    window
        .spawn(cx, async move |cx| {
            let r = db(async move {
                if !std::path::Path::new(&config.file_path).exists() {
                    std::fs::File::create(&config.file_path)?;
                }
                sessions.connect(config).await
            })
            .await;
            let _ = cx.update(|window, cx| match r {
                Ok(s) => {
                    crate::workspace::open_session(s, cx);
                    crate::workspace::reload_items(ID, cx);
                    crate::welcome::close(cx);
                }
                Err(e) => prompt::error("Could not open the workbench", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
}

/// Asks what the table is to be called, reads the rows and puts them in.
pub fn add(session: Arc<Session>, name: &str, what: String, rows: impl Future<Output = Result<QueryResult>> + Send + 'static, window: &mut Window, cx: &mut App) {
    // Tables of one name can be in several databases of a server.
    let at = if session.kind().is_file_based() { String::new() } else { format!(" ({})", session.database()) };
    let from = format!("{}{at}: {what}", session.config.display_name());
    let limited = AppState::get(cx).store.find(&session.config.id).unwrap_or(&session.config).ai.is_limited();
    let rows = std::cell::RefCell::new(Some(rows));
    let label = "The rows are copied into the workbench, a database on this computer where tables from anywhere can be joined. Name of the table there:";
    prompt::ask("Add to the workbench", label, &table_name(name), false, window, cx, move |name, window, cx| {
        let Some(rows) = rows.borrow_mut().take() else { return };
        let (from, name) = (from.clone(), name.clone());
        let read = async move { Ok(vec![(workbench::sheet(&name, rows.await?), from)]) };
        window.defer(cx, move |window, cx| put(read, limited, false, window, cx));
    });
}

/// Asks for data files, makes a table of each and opens the workbench.
pub fn open_files(window: &mut Window, cx: &mut App) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
    window
        .spawn(cx, async move |cx| {
            let picked = rx.await.ok().and_then(|r| r.ok()).flatten();
            // For trying it on a machine that has no file dialog.
            #[cfg(debug_assertions)]
            let picked = picked.or_else(|| std::env::var_os("QUARRY_TRY_FILE").map(|f| vec![PathBuf::from(f)]));
            let Some(paths) = picked else { return };
            let _ = cx.update(|window, cx| add_files(paths, window, cx));
        })
        .detach();
}

pub fn add_files(paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    let sheets = async move {
        tokio::task::spawn_blocking(move || {
            let mut out = vec![];
            for p in paths {
                let sheets = read(&p).map_err(|e| e.context(format!("{} cannot be read", p.display())))?;
                let several = sheets.len() > 1;
                out.extend(sheets.into_iter().map(|s| {
                    let from = if several { format!("{} ({})", p.display(), s.name) } else { p.display().to_string() };
                    (s, from)
                }));
            }
            Ok(out)
        })
        .await?
    };
    put(sheets, false, true, window, cx);
}

/// What became of it, in a dialog that is there from the start.
struct Adding {
    says: Option<Result<String, String>>,
}

fn put(sheets: impl Future<Output = Result<Vec<(Sheet, String)>>> + Send + 'static, limited: bool, then_open: bool, window: &mut Window, cx: &mut App) {
    let config = match connection(limited, cx) {
        Ok(c) => c,
        Err(e) => return prompt::error("Could not use the workbench", &format!("{e:#}"), window, cx),
    };
    let view = cx.new(|_| Adding { says: None });
    let shown = view.clone();
    window.open_dialog(cx, move |dialog, _, _| dialog.title("Workbench").w(px(460.)).child(shown.clone()));
    window
        .spawn(cx, async move |cx| {
            let r = db(async move {
                let mut lines = vec![];
                for (mut sheet, from) in sheets.await? {
                    let cut = sheet.rows.len() > MOST;
                    sheet.rows.truncate(MOST);
                    let name = workbench::add(&config, &sheet, &from).await?;
                    let rows = count(sheet.rows.len() as u64, "row");
                    lines.push(if cut { format!("{name}: the first {} rows. There are more, which were left out.", full(MOST as f64)) } else { format!("{name}: {rows}") });
                }
                Ok(lines)
            })
            .await;
            let _ = cx.update(|window, cx| {
                crate::workspace::reload_items(ID, cx);
                if then_open && r.is_ok() {
                    window.close_dialog(cx);
                    return open(window, cx);
                }
                view.update(cx, |v, cx| {
                    v.says = Some(match r {
                        Ok(lines) => Ok(lines.join("\n") + if limited { "\n\nThe connection it came from has limits for AI, so AI tools do not see the workbench." } else { "" }),
                        Err(e) => Err(format!("{e:#}")),
                    });
                    cx.notify();
                });
            });
        })
        .detach();
}

impl Render for Adding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let text = |t: String, color: Hsla| div().text_color(color).child(t);
        v_flex().gap(px(12.)).text_size(UI_TEXT).child(match &self.says {
            None => h_flex().gap(px(8.)).text_color(p.secondary_text).child(Spinner::new().small()).child("Copying the rows...").into_any_element(),
            Some(Err(e)) => text(e.clone(), p.danger).into_any_element(),
            Some(Ok(t)) => v_flex()
                .gap(px(12.))
                .child(text(t.clone(), p.text))
                .child(h_flex().justify_end().child(Button::new("wb-open").label("Open the workbench").small().primary().on_click(|_, window, cx| {
                    window.close_dialog(cx);
                    open(window, cx);
                })))
                .into_any_element(),
        })
    }
}
