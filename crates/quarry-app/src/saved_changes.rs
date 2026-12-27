//! "Saved changes" (Ctrl+Alt+Z): what this connection has saved since it was
//! opened, with Undo for the rows that can be put back.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::Session;
use quarry_core::undo::{SavedChange, UndoState};

use crate::state::db;
use crate::theme::{MONO, PaletteExt as _, UI_TEXT};
use crate::widgets::{icon, placeholder};
use crate::workspace::ConnWorkspace;
use crate::guard;

struct SavedChanges {
    session: Arc<Session>,
    workspace: WeakEntity<ConnWorkspace>,
    running: Option<u64>,
    /// How the last undo ended.
    message: Option<Result<String, String>>,
}

pub fn open(session: Arc<Session>, workspace: WeakEntity<ConnWorkspace>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| SavedChanges { session, workspace, running: None, message: None });
    window.open_dialog(cx, move |dialog, _, _| dialog.title("Saved changes").w(px(720.)).child(view.clone()));
}

impl SavedChanges {
    fn undo(&mut self, c: SavedChange, window: &mut Window, cx: &mut Context<Self>) {
        let table = c.table.as_ref().map(|t| t.qualified()).unwrap_or_default();
        let this = cx.entity().downgrade();
        let session = self.session.clone();
        guard::guarded(&self.session.clone(), &format!("-- Undo \"{}\" in {table}\nUPDATE {table} …", c.what), window, cx, move |window, cx| {
            let _ = this.update(cx, |v, cx| {
                v.running = Some(c.id);
                cx.notify();
                cx.spawn_in(window, async move |this, cx| {
                    let r = db(async move { session.undo(c.id).await }).await;
                    let _ = this.update_in(cx, |v, window, cx| {
                        v.running = None;
                        v.message = Some(match r {
                            Ok(()) => Ok(format!("Undone: {} in {table}.", c.what)),
                            Err(e) => Err(format!("{e:#}")),
                        });
                        cx.notify();
                        let ws = v.workspace.clone();
                        let table = c.table.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = ws.update(cx, |w, cx| w.rows_changed(table.as_ref(), window, cx));
                        });
                    });
                })
                .detach();
            });
        });
    }
}

impl Render for SavedChanges {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let changes = self.session.saved_changes();
        let read_only = self.session.read_only();
        let empty = changes.is_empty();
        v_flex()
            .gap(px(10.))
            .child(div().text_size(px(11.)).text_color(p.secondary_text).child(
                "Rows saved in the grid, or by an AI tool's row edits, can be put back while this connection stays open. Quarry checks first that nobody has changed them since. Statements, imports and structure changes cannot be undone, nor can what a delete removed from other tables along with it (ON DELETE CASCADE) or what a trigger did elsewhere.",
            ))
            .when_some(self.message.clone(), |d, m| {
                let (text, color) = match m {
                    Ok(t) => (t, p.success),
                    Err(e) => (e, p.danger),
                };
                d.child(div().text_size(UI_TEXT).text_color(color).child(text))
            })
            .when(read_only && !empty, |d| {
                d.child(div().text_size(UI_TEXT).text_color(p.secondary_text).child("Switch to Full access to undo."))
            })
            .child(
                v_flex()
                    .id("saved-changes")
                    .h(px(340.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .when(empty, |d| d.child(placeholder("Nothing saved yet on this connection.", cx)))
                    .children(changes.into_iter().map(|c| {
                        let (id, state) = (c.id, c.state.clone());
                        let faded = state != UndoState::Ready;
                        h_flex()
                            .id(("change", id as usize))
                            .px(px(10.))
                            .py(px(7.))
                            .gap(px(10.))
                            .items_start()
                            .border_b_1()
                            .border_color(p.border)
                            .text_size(UI_TEXT)
                            .child(div().flex_shrink_0().font_family(MONO).text_color(p.secondary_text).child(c.at.format("%H:%M:%S").to_string()))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div().when(faded, |d| d.text_color(p.secondary_text)).child(match &c.table {
                                            Some(t) => format!("{}: {}", t.qualified(), c.what),
                                            None => c.what.clone(),
                                        }),
                                    )
                                    .when_some(if let UndoState::Impossible(why) = &state { Some(why.clone()) } else { None }, |d, why| {
                                        d.child(div().text_size(px(11.)).text_color(p.secondary_text).child(why))
                                    }),
                            )
                            .child(match state {
                                UndoState::Ready => Button::new(("undo", id as usize))
                                    .label("Undo")
                                    .icon(icon(IconName::Undo2, 12., p.icon))
                                    .small()
                                    .loading(self.running == Some(id))
                                    .disabled(read_only || self.running.is_some())
                                    .on_click(cx.listener(move |v, _, window, cx| v.undo(c.clone(), window, cx)))
                                    .into_any_element(),
                                UndoState::Undone => div().text_color(p.success).child("Undone").into_any_element(),
                                UndoState::Impossible(_) => div().text_color(p.secondary_text).child("Can't undo").into_any_element(),
                            })
                    })),
            )
    }
}
