//! Editing the cells of a query's result, where Quarry can tell which row of
//! which table each one is (see `quarry_core::origin`).

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex};
use gpui_kit::*;
use quarry_core::chart::count;
use quarry_core::origin::{Origins, origins};
use quarry_core::{KeyKind, Outcome, RowChange, Session, TableRef, Value};

use crate::grid::{CellEditor, GridCommand, RowState};
use crate::query_editor::{QueryEditor, QueryEvent};
use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::{guard, prompt};

/// Whether a result can be edited.
#[derive(Clone, Default)]
pub enum Editing {
    /// Not asked yet: it takes a look at the tables.
    #[default]
    Unknown,
    /// Why not.
    No(String),
    Yes(Rc<Origins>),
}

/// An error when the connection has moved to another database or schema since
/// the result was read: a table of the same name there is not the same table.
async fn same_place(session: &Session, at: &str) -> Result<(), String> {
    let now = session.standing().await?;
    if now == at { Ok(()) } else { Err(format!("This result was read in {at}, and {now} is open now. Run the query again to change its rows.")) }
}

impl QueryEditor {
    /// Finds out whether the result in view can be edited, once.
    pub(crate) fn look_for_origins(&mut self, cx: &mut Context<Self>) {
        if self.session.read_only() || !self.session.kind().is_relational() {
            return;
        }
        let Some(tab) = self.results.get(self.active) else { return };
        let (Some(table), Editing::Unknown, Outcome::Result(r)) = (&tab.table, &tab.editing, &tab.outcome.outcome) else { return };
        let Some(at) = tab.at.clone() else { return };
        let (session, sql, columns) = (self.session.clone(), tab.outcome.source.clone(), r.columns.clone());
        let table = table.clone();
        cx.spawn(async move |this, cx| {
            let found = db(async move {
                if let Err(e) = same_place(&session, &at).await {
                    return Ok(Err(e));
                }
                Ok(origins(&session, &sql, &columns).await)
            })
            .await.unwrap_or_else(|e| Err(format!("{e:#}")));
            let _ = this.update(cx, |this, cx| {
                // The result may be gone by now, or the access.
                let read_only = this.session.read_only();
                let Some(tab) = this.results.iter_mut().find(|t| t.table.as_ref() == Some(&table)) else { return };
                if read_only {
                    return;
                }
                tab.editing = match found {
                    Ok(o) => {
                        table.update(cx, |t, cx| {
                            let d = t.delegate_mut();
                            d.editable = true;
                            d.whole_rows = false;
                            d.readonly_cols = (0..d.columns.len()).filter(|c| !o.can_edit(*c)).collect();
                            d.can_delete = o.only().is_some();
                            if let (Some(one), Some(origin)) = (o.only(), &mut d.origin) {
                                origin.table = one.table.clone();
                                // Copying as UPDATE needs the key under the names shown.
                                let named = one.key.iter().all(|(n, i)| d.columns[*i].name == *n);
                                origin.key = if named { one.key.iter().map(|k| k.0.clone()).collect() } else { vec![] };
                            }
                            cx.notify();
                        });
                        Editing::Yes(Rc::new(o))
                    }
                    Err(why) => Editing::No(why),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Follows the title bar's Read only / Full access toggle.
    pub fn refresh_access(&mut self, cx: &mut Context<Self>) {
        for tab in &mut self.results {
            tab.editing = Editing::Unknown;
            if let Some(t) = &tab.table {
                t.update(cx, |t, cx| {
                    t.delegate_mut().editable = false;
                    t.delegate_mut().editing = None;
                    cx.notify();
                });
            }
        }
        self.look_for_origins(cx);
        cx.notify();
    }

    pub fn has_changes(&self, cx: &App) -> bool {
        self.results.iter().any(|t| t.table.as_ref().is_some_and(|t| t.read(cx).delegate().has_changes()))
    }

    pub(crate) fn command(&mut self, cmd: GridCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.results.get(self.active).and_then(|t| t.table.clone()) else { return };
        match cmd {
            GridCommand::SetValue(v) => {
                let cells = table.read(cx).delegate().cells().into_iter().map(|(r, c)| (r, c, v.clone())).collect();
                self.stage(cells, cx);
            }
            GridCommand::Paste => self.paste(cx),
            GridCommand::EditCell(r, c) => self.edit_cell(r, c, window, cx),
            GridCommand::Delete => {
                table.update(cx, |t, cx| {
                    let d = t.delegate_mut();
                    if let Some(b) = d.block().filter(|_| d.can_delete) {
                        let all = b.rows().all(|r| d.rows[r].state == RowState::Deleted);
                        for r in b.rows().filter(|r| all || d.rows[*r].state == RowState::Normal).collect::<Vec<_>>() {
                            d.toggle_delete(r);
                        }
                    }
                    cx.notify();
                });
                cx.emit(QueryEvent::Changed);
                cx.notify();
            }
            // Sorting and arranging the grid does by itself; the rest is not offered here.
            _ => {}
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.results.get(self.active).and_then(|t| t.table.clone()) else { return };
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let cells = table.read(cx).delegate().pasted(&text);
        self.stage(cells, cx);
    }

    /// Stages new values in the result in view. Cells that have no row of
    /// their table, as after an outer join, are left alone.
    pub fn stage(&mut self, cells: Vec<(usize, usize, Value)>, cx: &mut Context<Self>) {
        self.type_all(cells, cx);
        self.show_selected(cx);
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub fn table_in_view(&self) -> Option<Entity<gpui_kit::component::table::TableState<crate::grid::GridDelegate>>> {
        self.results.get(self.active)?.table.clone()
    }

    /// Where the arrow keys go from cell to cell.
    pub fn focus_rows(&self, window: &mut Window, cx: &mut App) {
        if let Some(table) = self.results.get(self.active).and_then(|t| t.table.as_ref()) {
            window.focus(&table.focus_handle(cx), cx);
        }
    }

    /// Shows the selected row in the pane at the right as it is now. A click on
    /// another row ends an edit too, so it need not be the row that was edited.
    fn show_selected(&self, cx: &mut Context<Self>) {
        let table = self.results.get(self.active).and_then(|t| t.table.as_ref()).map(|t| t.read(cx));
        let row = table.and_then(|t| t.selected_cell().map(|c| c.0).or(t.selected_row()));
        let snap = row.and_then(|r| self.snapshot(r, cx));
        cx.emit(QueryEvent::RowSelected(snap));
    }

    /// Stages what is being typed in the pane at the right, which shows it already.
    pub fn type_in(&mut self, row: usize, col: usize, value: Value, cx: &mut Context<Self>) {
        self.type_all(vec![(row, col, value)], cx);
    }

    fn type_all(&mut self, cells: Vec<(usize, usize, Value)>, cx: &mut Context<Self>) {
        let Some(tab) = self.results.get(self.active) else { return };
        let (Some(table), Editing::Yes(origins)) = (&tab.table, &tab.editing) else { return };
        table.update(cx, |t, cx| {
            let d = t.delegate_mut();
            let fits: Vec<_> = cells.into_iter().filter(|(r, c, v)| d.rows.get(*r).is_some_and(|row| origins.changes(&row.original, &[(*c, v.clone())]).is_ok())).collect();
            d.stage(fits);
            cx.notify();
        });
        cx.emit(QueryEvent::Changed);
        cx.notify();
    }

    pub(crate) fn edit_cell(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.results.get(self.active) else { return };
        let (Some(table), Editing::Yes(origins)) = (tab.table.clone(), tab.editing.clone()) else { return };
        if let Some(Some(why)) = origins.why.get(col) {
            return prompt::info("Nothing to edit", why, window, cx);
        }
        let d = table.read(cx).delegate();
        let Some(r) = d.rows.get(row).filter(|r| d.can_edit(col) && r.state != RowState::Deleted) else { return };
        if let Err(why) = origins.changes(&r.original, &[(col, Value::Null)]) {
            return prompt::info("Nothing to edit", &why, window, cx);
        }
        if d.has_lines(row, col) {
            return crate::grid::show_value(&table, window, cx);
        }
        let current = r.value(col).as_edit_text().unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        self._subs.push(cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_edit(window, cx);
            }
        }));
        let focus = input.read(cx).focus_handle(cx);
        table.update(cx, |t, cx| {
            t.delegate_mut().editing = Some(CellEditor { row, col, input });
            cx.notify();
        });
        window.focus(&focus, cx);
    }

    fn finish_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut typed = None;
        for table in self.results.iter().filter_map(|t| t.table.clone()) {
            table.update(cx, |t, cx| {
                if let Some(ed) = t.delegate_mut().editing.take() {
                    // A click elsewhere has moved the focus already.
                    if ed.input.read(cx).focus_handle(cx).is_focused(window) {
                        window.focus(&self.focus, cx);
                    }
                    let text = ed.input.read(cx).value().to_string();
                    typed = t.delegate().typed(&ed, text).map(|v| (ed.row, ed.col, v));
                    cx.notify();
                }
            });
        }
        if let Some(cell) = typed {
            self.stage(vec![cell], cx);
        }
    }

    /// The staged edits, table by table.
    fn staged(&self, cx: &App) -> Result<Vec<(TableRef, Vec<RowChange>)>, String> {
        let mut out: Vec<(TableRef, Vec<RowChange>)> = vec![];
        let Some(tab) = self.results.get(self.active) else { return Ok(out) };
        let (Some(table), Editing::Yes(origins)) = (&tab.table, &tab.editing) else { return Ok(out) };
        for r in &table.read(cx).delegate().rows {
            let changes = match r.state {
                RowState::Deleted => vec![origins.delete(&r.original)?],
                _ if r.edits.is_empty() => continue,
                _ => {
                    let mut edits: Vec<(usize, Value)> = r.edits.iter().map(|(c, v)| (*c, v.clone())).collect();
                    edits.sort_by_key(|e| e.0);
                    origins.changes(&r.original, &edits)?
                }
            };
            for (table, change) in changes {
                match out.iter_mut().find(|o| o.0 == table) {
                    // A customer shown next to each of their orders is still one row.
                    Some(o) if o.1.contains(&change) => {}
                    Some(o) => o.1.push(change),
                    None => out.push((table, vec![change])),
                }
            }
        }
        Ok(out)
    }

    fn staged_sql(&self, cx: &App) -> Result<Vec<String>, String> {
        Ok(self.staged(cx)?.iter().flat_map(|(t, c)| self.session.changes_sql(t, c, KeyKind::PrimaryKey)).collect())
    }

    pub fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.staged_sql(cx).map(|s| s.join("\n")).unwrap_or_else(|e| e);
        let text = SharedString::from(if text.is_empty() { "No changes.".to_string() } else { text });
        window.open_dialog(cx, move |dialog, _, cx| {
            let box_ = div().id("preview").max_h(px(360.)).overflow_y_scroll().p(px(8.)).rounded(px(4.)).bg(cx.palette().window_secondary);
            dialog.title("Preview changes").w(px(640.)).child(box_.font_family(cx.palette().mono).text_size(UI_TEXT).child(text.clone()))
        });
    }

    pub fn discard(&mut self, cx: &mut Context<Self>) {
        for table in self.results.iter().filter_map(|t| t.table.clone()) {
            table.update(cx, |t, cx| {
                t.delegate_mut().discard();
                t.refresh(cx);
                cx.notify();
            });
        }
        cx.emit(QueryEvent::Changed);
        self.show_selected(cx);
        cx.notify();
    }

    /// Saves the edits of the result in view, and runs its query again.
    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_edit(window, cx);
        let (staged, sql) = match self.staged(cx).and_then(|s| Ok((s, self.staged_sql(cx)?))) {
            Ok((s, _)) if s.is_empty() => return,
            Ok((s, sql)) => (s, sql.join("\n")),
            Err(e) => return prompt::error("Could not save", &e, window, cx),
        };
        let Some(at) = self.results.get(self.active).and_then(|t| t.at.clone()) else { return };
        let this = cx.entity().downgrade();
        let session = self.session.clone();
        guard::guarded(&self.session, &sql, window, cx, move |window, cx| {
            let _ = this.update(cx, |_, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    let total = staged.len();
                    let r = db(async move {
                        let (mut done, mut run) = (vec![], vec![]);
                        if let Err(e) = same_place(&session, &at).await {
                            return Ok((run, done, Some(e)));
                        }
                        for (table, changes) in staged {
                            match session.apply_changes(&table, &changes, KeyKind::PrimaryKey).await {
                                Ok(sql) => run.extend(sql),
                                Err(e) => return Ok((run, done, Some(format!("{}: {e:#}", table.qualified())))),
                            }
                            done.push(table.qualified());
                        }
                        Ok((run, done, None))
                    })
                    .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        let (run, done, failed) = r.unwrap_or_else(|e| (vec![], vec![], Some(format!("{e:#}"))));
                        for s in run {
                            cx.emit(QueryEvent::Log(s));
                        }
                        match failed {
                            None => this.run_again(this.active, window, cx),
                            Some(e) if done.is_empty() => prompt::error("Could not save", &e, window, cx),
                            // Each table is a transaction of its own.
                            Some(e) => prompt::error("Not everything was saved", &format!("Saved: {} of {total} tables ({}).\nNot saved: {e}", done.len(), done.join(", ")), window, cx),
                        }
                    });
                })
                .detach();
            });
        });
    }

    /// Reads the results anew that show rows of `table` (of any, when `None`),
    /// after something outside them changed those. Results with unsaved edits
    /// stay, and so do those kept to compare with.
    pub fn rows_changed(&mut self, table: Option<&TableRef>, window: &mut Window, cx: &mut Context<Self>) {
        for i in 0..self.results.len() {
            let tab = &self.results[i];
            let shows = matches!(&tab.editing, Editing::Yes(o) if table.is_none_or(|t| o.shows(t)));
            let edited = tab.table.as_ref().is_some_and(|t| t.read(cx).delegate().has_changes());
            if shows && !edited && !tab.kept {
                self.run_again(i, window, cx);
            }
        }
    }

    /// Reads a result anew, in its place.
    fn run_again(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.results.get(index) else { return };
        let (Some(table), Some(at)) = (tab.table.clone(), tab.at.clone()) else { return };
        let (session, sql, limit) = (self.session.clone(), tab.outcome.source.clone(), self.limit);
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                // The same query elsewhere would show other rows.
                same_place(&session, &at).await.map_err(anyhow::Error::msg)?;
                Ok(session.run_script(&sql, limit).await)
            })
            .await;
            let _ = this.update_in(cx, |this, _, cx| {
                let Some(tab) = this.results.iter_mut().find(|t| t.table.as_ref() == Some(&table)) else { return };
                let Some(new) = r.ok().and_then(|mut all| all.pop()) else { return };
                if let Outcome::Result(r) = &new.outcome {
                    table.update(cx, |t, cx| {
                        t.delegate_mut().set_data(r.columns.clone(), r.rows.clone());
                        t.refresh(cx);
                        cx.notify();
                    });
                    tab.outcome = new;
                    tab.chart = None;
                    this.make_chart(cx);
                    if this.results.get(this.active).is_some_and(|t| t.table.as_ref() == Some(&table)) {
                        cx.emit(QueryEvent::RowSelected(None));
                    }
                    cx.emit(QueryEvent::Changed);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Says how many rows wait to be saved, with what to do about them.
    pub(crate) fn render_changes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let table = self.results.get(self.active)?.table.as_ref()?;
        let rows = table.read(cx).delegate().rows.iter().filter(|r| r.state != RowState::Normal || !r.edits.is_empty()).count();
        if rows == 0 {
            return None;
        }
        let p = cx.palette().clone();
        Some(
            h_flex()
                .h(px(34.))
                .px(px(10.))
                .gap(px(8.))
                .flex_shrink_0()
                .bg(p.warning.opacity(0.12))
                .border_t_1()
                .border_color(p.separator)
                .text_size(UI_TEXT)
                .text_color(p.text)
                .child(div().flex_1().min_w(px(0.)).truncate().child(format!("{} changed, not saved yet", count(rows as u64, "row"))))
                .child(Button::new("q-discard").label("Discard").xsmall().outline().on_click(cx.listener(|e, _, _, cx| e.discard(cx))))
                .child(Button::new("q-preview").label("Preview").xsmall().outline().on_click(cx.listener(|e, _, window, cx| e.preview(window, cx))))
                .child(Button::new("q-commit").label("Save").xsmall().primary().tooltip(crate::actions::with_key("Save the changed rows", "commit", cx)).on_click(cx.listener(|e, _, window, cx| e.commit(window, cx)))),
        )
    }
}
