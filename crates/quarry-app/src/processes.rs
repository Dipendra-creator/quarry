//! Running server sessions (Ctrl+.), with cancel and kill.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use quarry_core::{QueryResult, Session, Value};

use crate::grid::GridDelegate;
use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::{guard, prompt};

pub struct ProcessList {
    session: Arc<Session>,
    table: Entity<TableState<GridDelegate>>,
    status: String,
    /// Who holds up others: the session, how many wait, and what it is doing.
    holding: Vec<(String, usize, String)>,
    /// Reads the list again every few seconds.
    live: bool,
}

/// Seconds between two looks at the list.
const EVERY: u64 = 3;

pub fn open(session: Arc<Session>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let table = cx.new(|cx| TableState::new(GridDelegate::new(), window, cx).row_selectable(true));
        let mut v = ProcessList { session, table, status: "Loading...".into(), holding: vec![], live: false };
        v.refresh(window, cx);
        v
    });
    window.open_dialog(cx, move |dialog, _, _| dialog.title("Processes").w(px(900.)).child(view.clone()));
}

impl ProcessList {
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { Ok((session.processes().await?, session.lock_waits().await)) }).await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok((mut result, waits)) => {
                        this.status = result.summary();
                        this.holding = holding(&result, &waits);
                        if !waits.is_empty() {
                            result.columns.insert(1, quarry_core::ResultColumn { name: "waits_for".into(), type_name: String::new() });
                            for r in &mut result.rows {
                                let id = r[0].display();
                                let on: Vec<&str> = waits.iter().filter(|w| w.0 == id).map(|w| w.1.as_str()).collect();
                                r.insert(1, if on.is_empty() { Value::Null } else { on.join(", ").into() });
                            }
                        }
                        // The row that was selected stays so, wherever it is now.
                        let chosen = this.selected_id(cx);
                        let row = chosen.and_then(|id| result.rows.iter().position(|r| r[0].display() == id));
                        this.table.update(cx, |t, cx| {
                            t.delegate_mut().set_data(result.columns, result.rows);
                            t.refresh(cx);
                            match row {
                                Some(r) => t.set_selected_row(r, cx),
                                None => t.clear_selection(cx),
                            }
                        });
                    }
                    Err(e) => this.status = format!("{e:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_live(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.live = on;
        cx.notify();
        if !on {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let more = this.update_in(cx, |this, window, cx| {
                    if this.live {
                        this.refresh(window, cx);
                    }
                    this.live
                });
                if !more.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_secs(EVERY)).await;
            }
        })
        .detach();
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            if let Some(r) = t.delegate().rows.iter().position(|r| r.value(0).display() == id) {
                t.set_selected_row(r, cx);
                t.scroll_to_row(r, cx);
            }
        });
        cx.notify();
    }

    /// The selected session's id: a number, or CockroachDB's hex id.
    fn selected_id(&self, cx: &App) -> Option<String> {
        let t = self.table.read(cx);
        let row = t.selected_row().or(t.selected_cell().map(|(r, _)| r))?;
        match t.delegate().rows.get(row)?.value(0) {
            Value::Null => None,
            v => Some(v.display().to_string()).filter(|s| !s.trim().is_empty()),
        }
    }

    fn kill(&mut self, cancel_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id(cx) else {
            return prompt::info("Processes", "Select a process first.", window, cx);
        };
        let session = self.session.clone();
        let this = cx.entity().downgrade();
        let what = if cancel_only { "cancel the running query of" } else { "kill" };
        guard::guarded(&self.session.clone(), &format!("-- {what} process {id}\nKILL {id}"), window, cx, move |window, cx| {
            let id = id.clone();
            let _ = this.update(cx, |_, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    let r = db(async move { session.kill(&id, cancel_only).await }).await;
                    let _ = this.update_in(cx, |this, window, cx| match r {
                        Ok(()) => this.refresh(window, cx),
                        Err(e) => prompt::error("Failed", &format!("{e:#}"), window, cx),
                    });
                })
                .detach();
            });
        });
    }
}

/// The sessions at the head of a queue: others wait for them, they for nobody.
fn holding(list: &QueryResult, waits: &[(String, String)]) -> Vec<(String, usize, String)> {
    let mut heads: Vec<&String> = waits.iter().map(|w| &w.1).filter(|b| !waits.iter().any(|w| w.0 == **b)).collect();
    heads.sort();
    heads.dedup();
    heads
        .into_iter()
        .map(|id| {
            // Everyone behind it, also those who wait for one that waits.
            let mut behind: Vec<&String> = vec![id];
            let mut i = 0;
            while i < behind.len() {
                behind.extend(waits.iter().filter(|w| w.1 == *behind[i]).map(|w| &w.0).filter(|w| !behind.contains(w)).collect::<std::collections::BTreeSet<_>>());
                i += 1;
            }
            let row = list.rows.iter().find(|r| r[0].display() == *id);
            let field = |names: &[&str]| {
                let at = list.columns.iter().position(|c| names.iter().any(|n| c.name.eq_ignore_ascii_case(n)))?;
                row?.get(at).filter(|v| !v.is_null()).map(|v| v.display())
            };
            let doing = [field(&["state", "status", "command"]), field(&["query", "info"])].into_iter().flatten().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(": ");
            (id.clone(), behind.len() - 1, doing.split_whitespace().collect::<Vec<_>>().join(" "))
        })
        .collect()
}

impl Render for ProcessList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let read_only = self.session.read_only();
        v_flex()
            .gap(px(8.))
            .children(self.holding.iter().enumerate().map(|(i, (id, n, doing))| {
                let chosen = id.clone();
                h_flex()
                    .px(px(10.))
                    .py(px(6.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .bg(p.warning.opacity(0.12))
                    .text_size(UI_TEXT)
                    .child(crate::widgets::icon(gpui_kit::assets::IconName::Lock, 12., p.warning))
                    .child(div().flex_shrink_0().child(format!("{} for process {id}", if *n == 1 { "1 process waits".to_string() } else { format!("{n} processes wait") })))
                    .child(div().flex_1().min_w(px(0.)).truncate().text_color(p.secondary_text).child(doing.clone()))
                    .child(Button::new(("p-holder", i)).label("Select it").xsmall().outline().on_click(cx.listener(move |v, _, _, cx| v.select(&chosen, cx))))
            }))
            .child(div().h(px(380.)).child(DataTable::new(&self.table).stripe(true).xsmall()))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(UI_TEXT).text_color(p.secondary_text).child(self.status.clone()))
                    .child(Checkbox::new("p-live").label(format!("Every {EVERY} seconds")).checked(self.live).on_click(cx.listener(|v, on: &bool, window, cx| v.set_live(*on, window, cx))))
                    .child(Button::new("p-refresh").label("Refresh").small().on_click(cx.listener(|v, _, window, cx| v.refresh(window, cx))))
                    // Stopping other sessions changes the server: full access only.
                    .child(Button::new("p-cancel").label("Cancel Query").small().disabled(read_only).on_click(cx.listener(|v, _, window, cx| v.kill(true, window, cx))))
                    .child(Button::new("p-kill").label("Kill Process").small().danger().disabled(read_only).on_click(cx.listener(|v, _, window, cx| v.kill(false, window, cx)))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn finds_who_holds_up_others() {
        let columns = ["pid", "state", "query"].iter().map(|n| quarry_core::ResultColumn { name: n.to_string(), ..Default::default() }).collect();
        let list = QueryResult { columns, rows: vec![vec![Value::Int(1), "idle in transaction".into(), "update t\n set a = 1".into()], vec![Value::Int(2), "active".into(), Value::Null]], ..Default::default() };
        let w = |a: &str, b: &str| (a.to_string(), b.to_string());
        // 3 waits for 2 and for 1, and 2 for 1.
        assert_eq!(holding(&list, &[w("2", "1"), w("3", "2"), w("3", "1")]), [("1".to_string(), 2, "idle in transaction: update t set a = 1".to_string())]);
        assert!(holding(&list, &[]).is_empty());
        // One that is not in the list, as when it has just gone.
        assert_eq!(holding(&list, &[w("2", "9")]), [("9".to_string(), 1, String::new())]);
    }
}
