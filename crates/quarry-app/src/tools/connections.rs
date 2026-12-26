//! Moving connections: export to, and import from, one locked file.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::store::ConnectionStore;
use quarry_core::transfer::{self, Imported};

use super::{hint, outcome, section};
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::widgets::hline;

pub struct MoveConnections {
    /// Connections left out of the file.
    left_out: HashSet<String>,
    passwords: bool,
    passphrase: Entity<InputState>,
    again: Entity<InputState>,
    exporting: bool,
    exported: Option<Result<String, String>>,
    file: Option<PathBuf>,
    open_passphrase: Entity<InputState>,
    importing: bool,
    imported: Option<Result<String, String>>,
    _subs: Vec<Subscription>,
}

fn secret(placeholder: &'static str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(true))
}

fn summary(r: &Imported) -> String {
    let mut out = vec![match r.added.len() {
        0 => "No connection was added.".to_string(),
        1 => format!("Added {}.", r.added[0]),
        n => format!("Added {n} connections: {}.", r.added.join(", ")),
    }];
    if !r.skipped.is_empty() {
        out.push(format!("Already here, left as they are: {}.", r.skipped.join(", ")));
    }
    if !r.without_password.is_empty() {
        out.push(format!("The file has no password for {}. Edit them to enter it.", r.without_password.join(", ")));
    }
    if !r.key_files.is_empty() {
        out.push(format!("SSH key files are never in the file. Copy them here yourself: {}.", r.key_files.join(", ")));
    }
    if !r.database_files.is_empty() {
        out.push(format!("SQLite databases are files of their own. Copy them here yourself: {}.", r.database_files.join(", ")));
    }
    out.join("\n")
}

impl MoveConnections {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe_global::<AppState>(|_, cx| cx.notify())];
        Self {
            left_out: HashSet::new(),
            passwords: true,
            passphrase: secret("At least 8 characters", window, cx),
            again: secret("The same passphrase again", window, cx),
            exporting: false,
            exported: None,
            file: None,
            open_passphrase: secret("The passphrase it was made with", window, cx),
            importing: false,
            imported: None,
            _subs: subs,
        }
    }

    fn chosen(&self, cx: &App) -> Vec<String> {
        let list = &AppState::get(cx).store.list.connections;
        list.iter().map(|c| c.id.clone()).filter(|id| !self.left_out.contains(id)).collect()
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.chosen(cx);
        let pass = self.passphrase.read(cx).value().to_string();
        let problem = if ids.is_empty() {
            Some("Choose at least one connection.".to_string())
        } else if pass.chars().count() < transfer::MIN_PASSPHRASE {
            Some(format!("Use a passphrase of at least {} characters.", transfer::MIN_PASSPHRASE))
        } else if pass != self.again.read(cx).value().as_ref() {
            Some("The two passphrases differ.".into())
        } else {
            None
        };
        if let Some(e) = problem {
            self.exported = Some(Err(e));
            return cx.notify();
        }
        let passwords = self.passwords;
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some(&format!("connections.{}", transfer::EXTENSION)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let _ = this.update(cx, |v, cx| {
                (v.exporting, v.exported) = (true, None);
                cx.notify();
            });
            let (to, n) = (path.clone(), ids.len());
            let r = db(async move {
                tokio::task::spawn_blocking(move || transfer::export_to(&ConnectionStore::load()?, &ids, passwords, &pass, &to)).await?
            })
            .await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.exporting = false;
                v.exported = Some(match r {
                    Ok(()) => {
                        for f in [&v.passphrase, &v.again] {
                            f.update(cx, |f, cx| f.set_value("", window, cx));
                        }
                        Ok(format!(
                            "{n} connection{} saved to {}. Quarry cannot recover the passphrase, so keep it, and send it apart from the file.",
                            if n == 1 { "" } else { "s" },
                            path.display()
                        ))
                    }
                    Err(e) => Err(format!("{e:#}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |v, cx| {
                (v.file, v.imported) = (paths.into_iter().next(), None);
                cx.notify();
            });
        })
        .detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.file.clone() else {
            self.imported = Some(Err("Choose the file first.".into()));
            return cx.notify();
        };
        let pass = self.open_passphrase.read(cx).value().to_string();
        (self.importing, self.imported) = (true, None);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                tokio::task::spawn_blocking(move || {
                    let bytes = std::fs::read(&path)?;
                    transfer::import(&mut ConnectionStore::load()?, &bytes, &pass)
                })
                .await?
            })
            .await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.importing = false;
                v.imported = Some(match r {
                    Ok(done) => {
                        v.open_passphrase.update(cx, |f, cx| f.set_value("", window, cx));
                        Ok(summary(&done))
                    }
                    Err(e) => Err(format!("{e:#}")),
                });
                // Some may have been added before an error, too.
                cx.update_global::<AppState, _>(|s, _| {
                    let _ = s.store.reload();
                });
                cx.notify();
            });
        })
        .detach();
    }
}

fn labeled(label: &'static str, control: impl IntoElement) -> Div {
    h_flex().gap(px(10.)).child(div().w(px(120.)).flex_shrink_0().text_size(UI_TEXT).child(label)).child(div().flex_1().min_w(px(0.)).child(control))
}

impl Render for MoveConnections {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let list = AppState::get(cx).store.list.connections.clone();
        let chosen = list.len() - list.iter().filter(|c| self.left_out.contains(&c.id)).count();
        let asked = list.iter().filter(|c| !self.left_out.contains(&c.id) && !c.save_password && !c.driver.is_file_based()).count();
        v_flex()
            .id("move-connections")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(20.))
            .gap(px(10.))
            .child(section("SAVE A LOCKED FILE ON THIS COMPUTER", cx))
            .child(
                v_flex()
                    .id("export-list")
                    .max_h(px(180.))
                    .flex_shrink_0()
                    .overflow_y_scroll()
                    .p(px(8.))
                    .gap(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .when(list.is_empty(), |d| d.child(hint("No connections yet.", cx)))
                    .children(list.into_iter().map(|c| {
                        let id = c.id.clone();
                        Checkbox::new(SharedString::from(format!("x-{id}")))
                            .label(format!("{}  ({})", c.display_name(), c.driver.label()))
                            .checked(!self.left_out.contains(&id))
                            .on_click(cx.listener(move |v, on: &bool, _, cx| {
                                if *on { v.left_out.remove(&id) } else { v.left_out.insert(id.clone()) };
                                cx.notify();
                            }))
                    })),
            )
            .child(labeled(
                "Saved passwords",
                h_flex()
                    .gap(px(8.))
                    .child(Switch::new("with-passwords").checked(self.passwords).on_click(cx.listener(|v, on: &bool, _, cx| {
                        v.passwords = *on;
                        cx.notify();
                    })))
                    .child(hint(
                        if self.passwords {
                            "The file will hold the saved passwords, SSH passwords and key passphrases too, locked like the rest. Anyone with the file and the passphrase can use them."
                        } else {
                            "The file will hold no passwords. You enter them again on the other computer."
                        },
                        cx,
                    )),
            ))
            .when(self.passwords && asked > 0, |d| {
                d.child(labeled("", hint(format!("{asked} of them ask for their password every time, so there is none to put in."), cx)))
            })
            .child(labeled("Passphrase", Input::new(&self.passphrase).mask_toggle()))
            .child(labeled("Again", Input::new(&self.again).mask_toggle()))
            .child(labeled(
                "",
                h_flex().gap(px(10.)).child(
                    Button::new("export")
                        .label(format!("Save {chosen} connection{}...", if chosen == 1 { "" } else { "s" }))
                        .primary()
                        .small()
                        .loading(self.exporting)
                        .disabled(self.exporting || chosen == 0)
                        .on_click(cx.listener(|v, _, window, cx| v.export(window, cx))),
                ),
            ))
            .children(self.exported.as_ref().map(|r| labeled("", outcome(r, cx))))
            .child(hint(
                "The file is a standard age file (age-encryption.org) locked with your passphrase. SSH private key files, SQLite databases, saved queries and AI keys are not in it.",
                cx,
            ))
            .child(div().py(px(8.)).child(hline(cx)))
            .child(section("OPEN A LOCKED FILE FROM ANOTHER COMPUTER", cx))
            .child(labeled(
                "File",
                h_flex()
                    .gap(px(10.))
                    .child(Button::new("pick").label("Choose file...").small().outline().on_click(cx.listener(|v, _, window, cx| v.pick(window, cx))))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(UI_TEXT)
                            .text_color(p.secondary_text)
                            .child(self.file.as_ref().map(|f| f.display().to_string()).unwrap_or_else(|| "No file chosen".into())),
                    ),
            ))
            .child(labeled("Passphrase", Input::new(&self.open_passphrase).mask_toggle()))
            .child(labeled(
                "",
                h_flex().child(
                    Button::new("import")
                        .label("Add its connections")
                        .primary()
                        .small()
                        .loading(self.importing)
                        .disabled(self.importing)
                        .on_click(cx.listener(|v, _, window, cx| v.import(window, cx))),
                ),
            ))
            .children(self.imported.as_ref().map(|r| labeled("", outcome(r, cx))))
            .child(hint("Connections that are already here stay as they are.", cx))
    }
}
