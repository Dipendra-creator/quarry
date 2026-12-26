//! Right pane: every field of the selected row, editable for tables.
//! Fields are multi-line and grow with their value,
//! so long text, JSON and line breaks are shown whole.

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit::assets::IconName;
use quarry_core::links::{COUNT_TO, Linked};
use quarry_core::{Filter, TableRef, Value};

use crate::data_view::{CellSink, RowSnapshot};
use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::widgets::{icon, placeholder, search_icon};

/// Tallest a field grows before it scrolls.
const MAX_ROWS: usize = 12;

struct Field {
    col: usize,
    name: String,
    type_name: String,
    original: Value,
    editable: bool,
    input: Entity<TextareaState>,
}

/// Rows of a table that belong to the one shown, to be opened.
pub struct OpenLinked(pub TableRef, pub Vec<Filter>);

impl EventEmitter<OpenLinked> for RowDetail {}

pub struct RowDetail {
    snapshot: Option<RowSnapshot>,
    source: Option<CellSink>,
    fields: Vec<Field>,
    search: Entity<InputState>,
    /// Rows of other tables that point to this one are looked for.
    show_linked: bool,
    /// Found tables, and how many rows each has once they are counted.
    linked: Option<Result<Vec<(Linked, Option<u64>)>, String>>,
    /// Which look they belong to; an earlier one's answers are dropped.
    looks: u64,
    _subs: Vec<Subscription>,
}

/// Rows a field needs for `text` in the default pane width: its lines, with
/// long lines counted as wrapped, capped at [`MAX_ROWS`] (longer values scroll).
fn rows_for(text: &str) -> usize {
    const CHARS_PER_ROW: usize = 40;
    text.lines().map(|l| l.chars().count().div_ceil(CHARS_PER_ROW).max(1)).sum::<usize>().clamp(1, MAX_ROWS)
}

/// Text a field starts with: the value as is, JSON indented when it is read-only.
fn field_text(v: &Value, type_name: &str, editable: bool) -> String {
    let text = v.as_edit_text().unwrap_or_default();
    let looks_json = type_name.to_ascii_lowercase().contains("json") || text.trim_start().starts_with(['{', '[']);
    if !editable && looks_json {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            if json.is_object() || json.is_array() {
                return serde_json::to_string_pretty(&json).unwrap_or(text);
            }
        }
    }
    text
}

impl RowDetail {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search for field..."));
        let sub = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        Self { snapshot: None, source: None, fields: vec![], search, show_linked: false, linked: None, looks: 0, _subs: vec![sub] }
    }

    pub fn set_row(&mut self, snapshot: Option<RowSnapshot>, source: Option<CellSink>, window: &mut Window, cx: &mut Context<Self>) {
        self._subs.truncate(1);
        self.fields.clear();
        if let Some(s) = &snapshot {
            for (col, (c, v)) in s.columns.iter().zip(&s.values).enumerate() {
                let text = field_text(v, &c.type_name, s.editable);
                let rows = rows_for(&text);
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx).rows(rows).placeholder(if v.is_null() { "NULL" } else { "" }).default_value(text)
                });
                let editable = s.editable && !s.readonly.contains(&col);
                if editable {
                    // Enter makes a new line in a multi-line field; leaving it applies the edit.
                    self._subs.push(cx.subscribe_in(&input, window, move |this, input, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::Blur) {
                            this.commit_field(col, input.read(cx).value().to_string(), cx);
                        }
                    }));
                }
                self.fields.push(Field { col, name: c.name.clone(), type_name: c.type_name.clone(), original: v.clone(), editable, input });
            }
        }
        self.snapshot = snapshot;
        self.source = source;
        self.look_for_linked(cx);
        cx.notify();
    }

    fn look_for_linked(&mut self, cx: &mut Context<Self>) {
        self.linked = None;
        self.looks += 1;
        let look = self.looks;
        let Some(s) = self.snapshot.as_ref().filter(|_| self.show_linked) else { return };
        let Some((session, table)) = s.of.clone() else { return };
        let (columns, values): (Vec<String>, Vec<Value>) = (s.columns.iter().map(|c| c.name.clone()).collect(), s.values.clone());
        cx.spawn(async move |this, cx| {
            let of = session.clone();
            let found = db(async move { of.linked(&table, &columns, &values).await }).await.map_err(|e| format!("{e:#}"));
            let tables = found.as_ref().map(|f| f.clone()).unwrap_or_default();
            let here = this.update(cx, |this, cx| {
                let still = this.looks == look;
                if still {
                    this.linked = Some(found.map(|f| f.into_iter().map(|l| (l, None)).collect()));
                    cx.notify();
                }
                still
            });
            if !here.unwrap_or(false) {
                return;
            }
            for (i, l) in tables.into_iter().enumerate() {
                let session = session.clone();
                let n = db(async move { session.count_some(&l.link.table, &l.filters).await }).await;
                let here = this.update(cx, |this, cx| {
                    let still = this.looks == look;
                    if let (true, Some(Ok(all))) = (still, &mut this.linked) {
                        all[i].1 = n.ok();
                        cx.notify();
                    }
                    still
                });
                if !here.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The rows of other tables that point to this one, table by table.
    fn render_linked(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.snapshot.as_ref()?.of.as_ref()?;
        let p = cx.palette().clone();
        let note = |text: String| div().px(px(8.)).pb(px(8.)).text_size(UI_TEXT).text_color(p.secondary_text).child(text).into_any_element();
        let body = match &self.linked {
            _ if !self.show_linked => vec![],
            None => vec![note("Looking...".into())],
            Some(Err(e)) => vec![note(e.clone())],
            Some(Ok(all)) if all.is_empty() => vec![note("No foreign key points to this row.".into())],
            Some(Ok(all)) => all
                .iter()
                .enumerate()
                .map(|(i, (l, n))| {
                    let (table, filters) = (l.link.table.clone(), l.filters.clone());
                    let none = *n == Some(0);
                    let count = match n {
                        None => "...".to_string(),
                        Some(n) if *n > COUNT_TO => format!("over {}", quarry_core::chart::full(COUNT_TO as f64)),
                        Some(n) => quarry_core::chart::full(*n as f64),
                    };
                    h_flex()
                        .id(("linked", i))
                        .h(px(26.))
                        .px(px(8.))
                        .gap(px(6.))
                        .text_size(UI_TEXT)
                        .when(none, |d| d.opacity(0.55))
                        .when(!none, |d| d.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenLinked(table.clone(), filters.clone())))))
                        .child(icon(IconName::Table, 12., p.icon))
                        .child(div().flex_shrink_0().text_color(p.text).child(l.link.table.name.clone()))
                        .child(div().flex_1().min_w(px(0.)).truncate().text_color(p.secondary_text).child(l.link.columns.join(", ")))
                        .child(div().flex_shrink_0().child(count))
                        .into_any_element()
                })
                .collect(),
        };
        Some(
            v_flex()
                .flex_shrink_0()
                .border_t_1()
                .border_color(p.separator)
                .child(
                    h_flex()
                        .id("linked-title")
                        .h(px(30.))
                        .px(px(8.))
                        .gap(px(6.))
                        .text_size(UI_TEXT)
                        .cursor_pointer()
                        .child(icon(if self.show_linked { IconName::ChevronDown } else { IconName::ChevronRight }, 11., p.icon))
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(p.text).child("Rows that point here"))
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.show_linked = !r.show_linked;
                            r.look_for_linked(cx);
                            cx.notify();
                        })),
                )
                .child(div().id("linked-list").max_h(px(230.)).overflow_y_scroll().children(body)),
        )
    }

    fn commit_field(&mut self, col: usize, text: String, cx: &mut Context<Self>) {
        let (Some(snap), Some(source)) = (&self.snapshot, &self.source) else { return };
        let Some(field) = self.fields.iter().find(|f| f.col == col) else { return };
        let value = match &field.original {
            Value::Null if text.is_empty() => return,
            v if v.display() == text => return,
            _ => Value::Text(text),
        };
        let row = snap.row;
        let source = source.clone();
        cx.defer(move |cx| source(row, col, value, cx));
    }
}

impl Render for RowDetail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        if self.snapshot.is_none() {
            return v_flex().size_full().bg(p.window_secondary).child(placeholder("No row selected", cx));
        }
        let q = self.search.read(cx).value().to_lowercase();
        v_flex()
            .size_full()
            .bg(p.window_secondary)
            .child(div().p(px(8.)).child(Input::new(&self.search).prefix(search_icon(cx)).cleanable(true).xsmall()))
            .child(
                v_flex()
                    .id("fields")
                    .flex_1()
                    .px(px(8.))
                    .pb(px(8.))
                    .gap(px(10.))
                    .overflow_y_scroll()
                    .children(self.fields.iter().filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q)).map(|f| {
                        let null = f.original.is_null() && f.input.read(cx).value().is_empty();
                        v_flex()
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .text_size(UI_TEXT)
                                    .child(div().min_w(px(0.)).truncate().text_color(p.text).font_weight(FontWeight::MEDIUM).child(f.name.clone()))
                                    .when(!f.type_name.is_empty(), |d| d.child(div().flex_shrink_0().text_color(p.secondary_text).child(f.type_name.clone())))
                                    .when(null, |d| d.child(div().ml_auto().text_size(px(10.)).italic().text_color(p.null_value).child("NULL"))),
                            )
                            // Read-only fields stay selectable so values can be copied.
                            .child(Textarea::new(&f.input).xsmall().readonly(!f.editable))
                    })),
            )
            .children(self.render_linked(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn json_is_indented_only_when_read_only() {
        let v = Value::Text(r#"{"a":[1,2]}"#.into());
        assert_eq!(field_text(&v, "jsonb", false), "{\n  \"a\": [\n    1,\n    2\n  ]\n}");
        assert_eq!(field_text(&v, "jsonb", true), r#"{"a":[1,2]}"#);
        assert_eq!(field_text(&Value::Text("{not json".into()), "text", false), "{not json");
        assert_eq!(field_text(&Value::Null, "text", false), "");
    }

    #[::core::prelude::v1::test]
    fn rows_follow_lines_and_length() {
        assert_eq!(rows_for(""), 1);
        assert_eq!(rows_for("short"), 1);
        assert_eq!(rows_for("one\ntwo"), 2);
        assert_eq!(rows_for(&"x".repeat(100)), 3);
        assert_eq!(rows_for(&"line\n".repeat(50)), MAX_ROWS);
    }
}
