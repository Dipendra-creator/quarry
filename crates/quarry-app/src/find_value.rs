//! "Find a value": a text or number, looked for in every column of every
//! table, for when it is not known where something is kept.

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::count;
use quarry_core::query::{Filter, FilterOp};
use quarry_core::schema::{Item, ItemKind};
use quarry_core::session::SearchHit;
use quarry_core::Session;

use crate::state::db;
use crate::theme::{MONO, PaletteExt as _, UI_TEXT};
use crate::widgets::{elapsed, icon, search_icon, tick};

/// Rows read of each table that has the value.
const ROWS: u32 = 20;

struct Hit {
    item: Item,
    /// Column and value, one for each that is different.
    cells: Vec<(String, String)>,
    rows: usize,
}

struct FindValue {
    session: Arc<Session>,
    input: Entity<InputState>,
    since: Option<Instant>,
    /// Each search has a number; an older one ends when it sees another.
    run: u64,
    term: String,
    done: usize,
    all: usize,
    hits: Vec<Hit>,
    failed: Vec<String>,
    open: std::rc::Rc<dyn Fn(Item, Vec<Filter>, &mut Window, &mut App)>,
    _sub: Subscription,
}

pub fn open(session: Arc<Session>, window: &mut Window, cx: &mut App, open: impl Fn(Item, Vec<Filter>, &mut Window, &mut App) + 'static) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("A name, an email, a number, a part of an id..."));
    let view = cx.new(|cx| {
        let _sub = cx.subscribe_in(&input, window, |v: &mut FindValue, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => v.search(window, cx),
            _ => cx.notify(),
        });
        FindValue { session, input: input.clone(), since: None, run: 0, term: String::new(), done: 0, all: 0, hits: vec![], failed: vec![], open: std::rc::Rc::new(open), _sub }
    });
    let focus = input.read(cx).focus_handle(cx);
    window.open_dialog(cx, move |dialog, _, _| {
        let v = view.clone();
        // Enter arrives here, not at the input.
        dialog.title("Find a value").w(px(760.)).child(view.clone()).on_ok(move |_, window, cx| {
            v.update(cx, |v, cx| v.search(window, cx));
            false
        })
    });
    window.focus(&focus, cx);
}

impl FindValue {
    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let term = self.input.read(cx).value().trim().to_string();
        if term.is_empty() || self.since.is_some() {
            return;
        }
        self.run += 1;
        (self.done, self.all) = (0, 0);
        self.hits.clear();
        self.failed.clear();
        self.term = term.clone();
        self.since = Some(Instant::now());
        tick(cx, |v: &Self| v.since.is_some());
        let (run, session) = (self.run, self.session.clone());
        cx.spawn_in(window, async move |this, cx| {
            let s = session.clone();
            let items = db(async move { s.list_items(None).await }).await;
            let items: Vec<Item> = match items {
                Ok(i) => i.into_iter().filter(|i| matches!(i.kind, ItemKind::Table | ItemKind::Collection) && !quarry_core::versions::is_own(&i.table)).collect(),
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        v.failed.push(format!("{e:#}"));
                        v.since = None;
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |v, _| v.all = items.len());
            for item in items {
                let (s, table, text) = (session.clone(), item.table.clone(), term.clone());
                let r = db(async move { s.search_in(&table, &text, ROWS).await }).await;
                let go_on = this.update(cx, |v, cx| {
                    if v.run != run || v.since.is_none() {
                        return false;
                    }
                    v.done += 1;
                    match r {
                        Ok(Some(hit)) => v.hits.push(shorten(item, hit, &term)),
                        Ok(None) => {}
                        Err(e) => v.failed.push(format!("{}: {e:#}", item.name())),
                    }
                    cx.notify();
                    true
                });
                if !go_on.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| {
                v.since = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.since = None;
        self.run += 1;
        let session = self.session.clone();
        cx.spawn(async move |_, _| db(async move { session.stop().await }).await).detach();
        cx.notify();
    }
}

/// The cells of a hit that hold the term.
fn shorten(item: Item, hit: SearchHit, term: &str) -> Hit {
    let term = term.to_lowercase();
    let mut cells: Vec<(String, String)> = vec![];
    for r in &hit.rows {
        for (name, v) in hit.columns.iter().zip(r) {
            let text = v.display();
            if text.to_lowercase().contains(&term) {
                let cell = (name.clone(), text);
                if !cells.contains(&cell) {
                    cells.push(cell);
                }
            }
        }
    }
    Hit { item, cells, rows: hit.rows.len() }
}

/// The part of a long text around the term.
fn around(text: &str, term: &str) -> String {
    let line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let at = line.to_lowercase().find(&term.to_lowercase()).map(|b| line.to_lowercase()[..b].chars().count()).unwrap_or(0);
    let start = at.saturating_sub(30);
    let cut: String = line.chars().skip(start).take(110).collect();
    let more = line.chars().count() > start + 110;
    format!("{}{}{}", if start > 0 { "…" } else { "" }, cut, if more { "…" } else { "" })
}

impl Render for FindValue {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let what = if self.session.kind().is_sql() { "table" } else { "collection" };
        let status = match self.since {
            Some(t) => format!("{} of {}, {}", self.done, count(self.all as u64, what), elapsed(t)),
            None if self.term.is_empty() => format!("Looks in every {what} here. On a big database this can take minutes; it only reads."),
            None if self.done < self.all => format!("Stopped after {} of {}", self.done, count(self.all as u64, what)),
            None if self.hits.is_empty() => format!("\"{}\" is in none of the {}", self.term, count(self.all as u64, what)),
            None => format!("Found in {} of {}", self.hits.len(), count(self.all as u64, what)),
        };
        v_flex()
            .gap(px(10.))
            .text_size(UI_TEXT)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_1().child(Input::new(&self.input).prefix(search_icon(cx))))
                    .child(match self.since {
                        Some(_) => Button::new("fv-stop").icon(IconName::Square).label("Stop").danger().on_click(cx.listener(|v, _, _, cx| v.stop(cx))),
                        None => Button::new("fv-go").label("Find").primary().disabled(self.input.read(cx).value().trim().is_empty()).on_click(cx.listener(|v, _, window, cx| v.search(window, cx))),
                    }),
            )
            .child(div().text_color(p.secondary_text).child(status))
            .child(v_flex().id("fv-hits").max_h(px(420.)).overflow_y_scroll().gap(px(10.)).children(self.hits.iter().enumerate().map(|(i, h)| {
                let title = if h.rows as u32 >= ROWS { format!("{} rows or more", h.rows) } else { count(h.rows as u64, "row") };
                let row = |n: usize, (column, text): &(String, String)| {
                    let (column, term, open, item) = (column.clone(), self.term.clone(), self.open.clone(), h.item.clone());
                    h_flex()
                        .id(("fv", i * 1000 + n))
                        .flex_shrink_0()
                        .h(px(24.))
                        .px(px(8.))
                        .gap(px(10.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(p.hover))
                        .child(div().w(px(150.)).flex_shrink_0().truncate().text_color(p.secondary_text).child(column.clone()))
                        .child(div().flex_1().min_w(px(0.)).truncate().font_family(MONO).child(around(text, &term)))
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let filter = Filter { column: column.clone(), op: FilterOp::ContainsCi, value: term.clone(), enabled: true };
                            let (open, item) = (open.clone(), item.clone());
                            window.defer(cx, move |window, cx| open(item, vec![filter], window, cx));
                        })
                };
                v_flex()
                    .flex_shrink_0()
                    .child(
                        h_flex()
                            .h(px(26.))
                            .gap(px(6.))
                            .child(icon(IconName::Table, 13., p.accent))
                            .child(div().font_weight(FontWeight::MEDIUM).child(h.item.name().to_string()))
                            .child(div().text_color(p.secondary_text).child(title)),
                    )
                    .children(h.cells.iter().take(6).enumerate().map(|(n, c)| row(n, c)))
                    .when(h.cells.len() > 6, |d| d.child(div().px(px(8.)).text_color(p.secondary_text).child(format!("and {} more", h.cells.len() - 6))))
            })))
            .children((!self.failed.is_empty()).then(|| div().text_color(p.danger).text_size(px(11.)).child(format!("Could not look in: {}", self.failed.join("; ").chars().take(400).collect::<String>()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_part_around_the_term() {
        assert_eq!(around("short text", "TEXT"), "short text");
        let long = format!("{}needle{}", "a".repeat(100), "b".repeat(200));
        let cut = around(&long, "needle");
        assert!(cut.starts_with('…') && cut.ends_with('…') && cut.contains("needle") && cut.chars().count() == 112);
        assert_eq!(around("x\ny", "y"), "x y");
    }
}
