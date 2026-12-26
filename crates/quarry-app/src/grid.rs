//! Data grid shared by table data, query results and structure views, with
//! the staged-edit state: edited rows are yellow, new ones green, deleted ones red.
//! The library selects one cell, row or column; the block of cells that is
//! dragged or extended with Shift is kept here.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::changes::{KeyKind, RowChange, row_key};
use quarry_core::clip::{self, Cells, CopyFormat};
use quarry_core::query::compare_values;
use quarry_core::schema::TableRef;
use quarry_core::sql::Dialect;
use quarry_core::{DriverKind, ResultColumn, Value};

use crate::actions::{CopyCells, ExtendDown, ExtendLeft, ExtendRight, ExtendUp, SelectAllCells, ViewValue};
use crate::theme::{PaletteExt as _, UI_TEXT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Normal,
    Inserted,
    Deleted,
}

#[derive(Clone, Debug)]
pub struct GridRow {
    pub original: Vec<Value>,
    pub edits: HashMap<usize, Value>,
    pub state: RowState,
    /// Where the row was before it was sorted here.
    place: usize,
}

impl GridRow {
    pub fn new(values: Vec<Value>) -> Self {
        Self { original: values, edits: HashMap::new(), state: RowState::Normal, place: 0 }
    }

    pub fn value(&self, col: usize) -> &Value {
        self.edits.get(&col).unwrap_or(&self.original[col])
    }

    pub fn current(&self) -> Vec<Value> {
        (0..self.original.len()).map(|c| self.value(c).clone()).collect()
    }
}

/// Grid actions the owning view performs (context menu, header sort).
pub enum GridCommand {
    /// The arrows of a column were clicked.
    Sort(usize),
    /// Of every selected cell.
    SetValue(Value),
    Paste,
    EditCell(usize, usize),
    /// From the values its column can have.
    Pick(usize, usize),
    /// The selected rows.
    Duplicate,
    Delete,
    OpenReference(usize, usize),
}

pub type CommandHandler = Rc<dyn Fn(GridCommand, &mut Window, &mut App)>;

pub struct CellEditor {
    pub row: usize,
    pub col: usize,
    pub input: Entity<InputState>,
}

/// A rectangle of cells, from where it was started to where it was pulled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    from: (usize, usize),
    to: (usize, usize),
}

impl Block {
    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.from.0.min(self.to.0)..=self.from.0.max(self.to.0)
    }

    pub fn cols(&self) -> std::ops::RangeInclusive<usize> {
        self.from.1.min(self.to.1)..=self.from.1.max(self.to.1)
    }

    fn contains(&self, row: usize, col: usize) -> bool {
        self.rows().contains(&row) && self.cols().contains(&col)
    }

    fn one(&self) -> bool {
        self.from == self.to
    }
}

/// Where a grid's rows come from, for copying them as SQL.
#[derive(Clone)]
pub struct Origin {
    pub kind: DriverKind,
    pub table: TableRef,
    pub key: Vec<String>,
}

struct OpenMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    _closes: Subscription,
}

pub struct GridDelegate {
    menu: Option<OpenMenu>,
    block: Option<Block>,
    /// The cell where the mouse button went down.
    drag: Option<(usize, usize)>,
    /// A selection made here, not by the user: it leaves the block alone.
    expected: Option<(usize, usize)>,
    pub origin: Option<Origin>,
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<GridRow>,
    pub editable: bool,
    pub editing: Option<CellEditor>,
    /// Columns that reference another table (shown with an arrow).
    pub references: Vec<bool>,
    /// Right-aligned columns (numbers, also decimals kept as text).
    pub numeric: Vec<bool>,
    /// Columns whose values come from a list.
    pub lists: Vec<bool>,
    /// Columns that cannot be edited even when the grid is editable.
    pub readonly_cols: Vec<usize>,
    pub widths: Vec<Pixels>,
    /// Widths that were set by hand, by the column's name. They outlast a reload.
    pub kept_widths: HashMap<String, Pixels>,
    /// The column that the rows are sorted by, and whether from the last to the first.
    pub sorted: Option<(String, bool)>,
    /// Shows arrows to sort by. Without `on_command` the grid sorts its own rows.
    pub sortable: bool,
    pub on_command: Option<CommandHandler>,
}

impl GridDelegate {
    pub fn new() -> Self {
        Self {
            menu: None,
            block: None,
            drag: None,
            expected: None,
            origin: None,
            columns: vec![],
            rows: vec![],
            editable: false,
            editing: None,
            references: vec![],
            numeric: vec![],
            lists: vec![],
            readonly_cols: vec![],
            widths: vec![],
            kept_widths: HashMap::new(),
            sorted: None,
            sortable: true,
            on_command: None,
        }
    }

    pub fn set_data(&mut self, columns: Vec<ResultColumn>, rows: Vec<Vec<Value>>) {
        self.widths = columns.iter().enumerate().map(|(i, c)| self.kept_widths.get(&c.name).copied().unwrap_or_else(|| guess_width(c, &rows, i))).collect();
        self.references = vec![false; columns.len()];
        self.lists = vec![false; columns.len()];
        self.numeric = columns.iter().map(|c| is_numeric_type(&c.type_name)).collect();
        self.block = None;
        self.drag = None;
        self.columns = columns;
        self.rows = rows.into_iter().enumerate().map(|(place, r)| GridRow { place, ..GridRow::new(r) }).collect();
        self.editing = None;
        if self.on_command.is_none() && self.sorted.is_some() {
            self.sort_rows();
        }
    }

    /// What a click on a column's arrows does next: up, down, and as it was.
    pub fn next_sort(&self, col: usize) -> Option<(String, bool)> {
        let name = self.columns.get(col)?.name.clone();
        match &self.sorted {
            Some((n, false)) if *n == name => Some((name, true)),
            Some((n, true)) if *n == name => None,
            _ => Some((name, false)),
        }
    }

    /// Sorts the rows that are here, as in a query's result.
    fn sort_rows(&mut self) {
        self.block = None;
        let by = self.sorted.as_ref().and_then(|(n, down)| Some((self.columns.iter().position(|c| c.name == *n)?, *down)));
        self.rows.sort_by(|a, b| {
            let order = by.map_or(std::cmp::Ordering::Equal, |(col, down)| {
                let o = compare_values(a.value(col), b.value(col));
                if down { o.reverse() } else { o }
            });
            order.then(a.place.cmp(&b.place))
        });
    }

    /// Takes over the widths as they were dragged.
    pub fn keep_widths(&mut self, widths: &[Pixels]) {
        for (i, w) in widths.iter().enumerate().take(self.widths.len()) {
            if (self.widths[i] - *w).abs() > px(0.5) {
                self.widths[i] = *w;
                self.kept_widths.insert(self.columns[i].name.clone(), *w);
            }
        }
    }

    /// The selected cells that there are.
    pub fn block(&self) -> Option<Block> {
        let (rows, cols) = (self.rows.len().checked_sub(1)?, self.columns.len().checked_sub(1)?);
        let fit = |c: (usize, usize)| (c.0.min(rows), c.1.min(cols));
        self.block.map(|b| Block { from: fit(b.from), to: fit(b.to) })
    }

    /// The cell that was selected last.
    pub fn current(&self) -> Option<(usize, usize)> {
        self.block().map(|b| b.to)
    }

    pub fn copy(&self, format: CopyFormat) -> Option<String> {
        let b = self.block()?;
        let rows: Vec<Vec<Value>> = b.rows().map(|r| self.rows[r].current()).collect();
        // One cell stands for its row where a cell alone makes no sense.
        let whole = b.one() && !matches!(format, CopyFormat::Cells | CopyFormat::List | CopyFormat::Update);
        let picked: Vec<usize> = if whole { (0..self.columns.len()).collect() } else { b.cols().collect() };
        let nowhere = Origin { kind: DriverKind::Postgres, table: TableRef::new(None, "table_name"), key: vec![] };
        let origin = self.origin.as_ref().unwrap_or(&nowhere);
        Some(Cells { columns: &self.columns, rows: &rows, picked: &picked, table: &origin.table, key: &origin.key }.copy(format, Dialect(origin.kind)))
    }

    /// What the selection adds up to, when it is more than one cell.
    pub fn summary(&self) -> Option<String> {
        let b = self.block().filter(|b| !b.one())?;
        // Of a whole big table it would be counted at every frame.
        if (b.rows().count() * b.cols().count()) > 200_000 {
            return None;
        }
        Some(clip::summary(b.rows().flat_map(|r| b.cols().map(move |c| (r, c))).map(|(r, c)| self.rows[r].value(c))))
    }

    pub fn can_edit(&self, col: usize) -> bool {
        self.editable && !self.readonly_cols.contains(&col)
    }

    pub fn column_names(&self) -> Vec<String> {
        self.columns.iter().map(|c| c.name.clone()).collect()
    }

    pub fn has_changes(&self) -> bool {
        self.rows.iter().any(|r| r.state != RowState::Normal || !r.edits.is_empty())
    }

    pub fn discard(&mut self) {
        self.rows.retain(|r| r.state != RowState::Inserted);
        for r in &mut self.rows {
            r.edits.clear();
            r.state = RowState::Normal;
        }
        self.editing = None;
    }

    pub fn set_cell(&mut self, row: usize, col: usize, value: Value) {
        let Some(r) = self.rows.get_mut(row) else { return };
        if r.original.get(col) == Some(&value) && r.state != RowState::Inserted {
            r.edits.remove(&col);
        } else {
            r.edits.insert(col, value);
        }
    }

    pub fn insert_row(&mut self, values: Option<Vec<Value>>) -> usize {
        let n = self.columns.len();
        let mut row = GridRow::new(vec![Value::Null; n]);
        row.state = RowState::Inserted;
        if let Some(values) = values {
            for (i, v) in values.into_iter().enumerate().take(n) {
                row.edits.insert(i, v);
            }
        }
        self.rows.push(row);
        self.rows.len() - 1
    }

    pub fn toggle_delete(&mut self, row: usize) {
        let Some(r) = self.rows.get_mut(row) else { return };
        match r.state {
            RowState::Inserted => {
                self.rows.remove(row);
            }
            RowState::Deleted => r.state = RowState::Normal,
            RowState::Normal => r.state = RowState::Deleted,
        }
    }

    /// Staged edits as row changes, keyed by `primary_key` when possible.
    pub fn changes(&self, primary_key: &[String]) -> (Vec<RowChange>, KeyKind) {
        let names = self.column_names();
        let mut key_kind = if primary_key.is_empty() { KeyKind::AllColumns } else { KeyKind::PrimaryKey };
        let mut out = Vec::new();
        for r in &self.rows {
            let edits = || {
                let mut cols: Vec<&usize> = r.edits.keys().collect();
                cols.sort();
                cols.into_iter().map(|c| (names[*c].clone(), r.edits[c].clone())).collect::<Vec<_>>()
            };
            match r.state {
                RowState::Inserted => out.push(RowChange::Insert { values: edits() }),
                RowState::Deleted => {
                    let (key, kind) = row_key(&names, &r.original, primary_key);
                    key_kind = kind;
                    out.push(RowChange::Delete { key });
                }
                RowState::Normal if !r.edits.is_empty() => {
                    let (key, kind) = row_key(&names, &r.original, primary_key);
                    key_kind = kind;
                    out.push(RowChange::Update { key, values: edits() });
                }
                RowState::Normal => {}
            }
        }
        (out, key_kind)
    }

    fn send(&self, cmd: GridCommand, window: &mut Window, cx: &mut App) {
        if let Some(f) = &self.on_command {
            let f = f.clone();
            window.defer(cx, move |window, cx| f(cmd, window, cx));
        }
    }
}

/// Initial column width from header and first rows, like auto-fit.
fn guess_width(c: &ResultColumn, rows: &[Vec<Value>], i: usize) -> Pixels {
    let longest = rows
        .iter()
        .take(50)
        .map(|r| r.get(i).map(|v| v.display().chars().take(60).count()).unwrap_or(0))
        .chain(std::iter::once(c.name.chars().count() + c.type_name.chars().count() + 4))
        .max()
        .unwrap_or(8);
    px((longest as f32 * 7.2 + 32.).clamp(60., 360.))
}

fn is_numeric_type(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    ["int", "numeric", "decimal", "float", "double", "real", "money", "serial", "oid", "year"]
        .iter()
        .any(|n| t.starts_with(n) || t.contains(&format!(" {n}")))
        || matches!(t.as_str(), "bigint" | "smallint" | "tinyint" | "mediumint")
}

/// One-line cell text: newlines shown as spaces, long values cut.
pub fn cell_text(v: &Value) -> SharedString {
    match v {
        Value::Null => "NULL".into(),
        v => {
            let s = v.display();
            let one_line: String = s.chars().take(300).map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
            one_line.into()
        }
    }
}

impl TableDelegate for GridDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, cx: &App) -> Column {
        let c = &self.columns[col_ix];
        let column = Column::new(SharedString::from(format!("c{col_ix}")), c.name.clone())
            .width(self.widths.get(col_ix).copied().unwrap_or(px(120.)) * crate::theme::text_scale(cx))
            .resizable(true);
        if !self.sortable {
            return column;
        }
        column.sort(match &self.sorted {
            Some((n, down)) if *n == c.name => if *down { ColumnSort::Descending } else { ColumnSort::Ascending },
            _ => ColumnSort::Default,
        })
    }

    fn render_th(&mut self, col_ix: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let p = cx.palette().clone();
        let c = &self.columns[col_ix];
        h_flex()
            .size_full()
            .gap(px(4.))
            .text_size(UI_TEXT)
            .child(div().text_color(p.text).font_weight(FontWeight::MEDIUM).truncate().child(c.name.clone()))
            .when(!c.type_name.is_empty(), |d| {
                d.child(div().text_size(px(10.)).text_color(p.secondary_text).child(c.type_name.clone()))
            })
    }

    fn perform_sort(&mut self, col_ix: usize, _: ColumnSort, window: &mut Window, cx: &mut Context<TableState<Self>>) {
        if self.on_command.is_some() {
            self.send(GridCommand::Sort(col_ix), window, cx);
        } else {
            self.sorted = self.next_sort(col_ix);
            self.sort_rows();
        }
        // The library has drawn an arrow of its own choice; ours count.
        let table = cx.entity();
        cx.defer(move |cx| table.update(cx, |t, cx| t.refresh(cx)));
    }

    fn render_td(&mut self, row_ix: usize, col_ix: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let p = cx.palette().clone();
        if let Some(ed) = &self.editing {
            if ed.row == row_ix && ed.col == col_ix {
                return div().size_full().child(Input::new(&ed.input).xsmall().appearance(false)).into_any_element();
            }
        }
        let row = &self.rows[row_ix];
        let v = row.value(col_ix);
        let bg = match row.state {
            RowState::Deleted => Some(p.deleted),
            RowState::Inserted => Some(p.added),
            RowState::Normal if row.edits.contains_key(&col_ix) => Some(p.modified),
            RowState::Normal => None,
        };
        let numeric = v.is_numeric() || (self.numeric.get(col_ix).copied().unwrap_or(false) && !v.is_null());
        div()
            .size_full()
            .flex()
            .items_center()
            .px(px(4.))
            .text_size(crate::theme::data_text(cx))
            .relative()
            .when_some(bg, |d, bg| d.bg(bg))
            .when(self.block().is_some_and(|b| !b.one() && b.contains(row_ix, col_ix)), |d| d.child(div().absolute().inset_0().bg(p.selection.opacity(0.18))))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, ev: &MouseDownEvent, _, _| t.delegate_mut().drag = (!ev.modifiers.shift).then_some((row_ix, col_ix))),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |t, ev: &MouseDownEvent, window, cx| {
                    let position = ev.position;
                    let d = t.delegate_mut();
                    if !d.block().is_some_and(|b| b.contains(row_ix, col_ix)) {
                        d.block = Some(Block { from: (row_ix, col_ix), to: (row_ix, col_ix) });
                        d.expected = Some((row_ix, col_ix));
                        t.set_selected_cell(row_ix, col_ix, cx);
                    }
                    // The library's own menu opens on rows only, never on a cell.
                    cx.stop_propagation();
                    let table = cx.entity();
                    window.defer(cx, move |window, cx| open_menu(&table, position, window, cx));
                }),
            )
            .on_mouse_move(cx.listener(move |t, ev: &MouseMoveEvent, _, cx| {
                let d = t.delegate_mut();
                let Some(from) = d.drag else { return };
                let to = (row_ix, col_ix);
                if ev.pressed_button != Some(MouseButton::Left) {
                    d.drag = None;
                    return;
                }
                let block = Some(Block { from, to });
                if d.block == block || (from == to && d.block.is_none_or(|b| b.from != from)) {
                    return;
                }
                d.block = block;
                if t.selected_cell() != Some(from) {
                    t.delegate_mut().expected = Some(from);
                    t.set_selected_cell(from.0, from.1, cx);
                }
                cx.notify();
            }))
            .when(numeric, |d| d.justify_end())
            .child(
                div()
                    .truncate()
                    .text_color(if v.is_null() { p.null_value } else { p.data_text })
                    .when(v.is_null(), |d| d.italic())
                    .child(cell_text(v)),
            )
            .into_any_element()
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.rows.get(row_ix).map(|r| r.value(col_ix).display()).unwrap_or_default()
    }
}

type Grid = Entity<TableState<GridDelegate>>;

fn open_menu(table: &Grid, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let before = window.focused(cx);
    let t = table.clone();
    let menu = PopupMenu::build(window, cx, move |menu, window, cx| fill_menu(&t, menu, window, cx));
    let closes = window.subscribe(&menu, cx, {
        let table = table.clone();
        move |menu, _: &DismissEvent, window, cx| {
            // Unless a dialog that the menu opened has the focus by now.
            if menu.focus_handle(cx).contains_focused(window, cx)
                && let Some(f) = &before
            {
                f.focus(window, cx);
            }
            table.update(cx, |t, cx| {
                t.delegate_mut().menu = None;
                cx.notify();
            });
        }
    });
    menu.focus_handle(cx).focus(window, cx);
    table.update(cx, |t, cx| {
        t.delegate_mut().menu = Some(OpenMenu { menu, position, _closes: closes });
        cx.notify();
    });
}

fn fill_menu(table: &Grid, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let d = table.read(cx).delegate();
    let Some(block) = d.block() else { return menu };
    let (row, col) = block.to;
    let many = block.rows().count() > 1;
    let sql = d.origin.as_ref().is_some_and(|o| o.kind.is_sql());
    let list = d.lists.get(col) == Some(&true);
    let (editable, references, on) = (d.editable, d.references.get(col).copied().unwrap_or(false), d.on_command.clone());
    let copy = |format: CopyFormat, table: Grid| {
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(text) = table.read(cx).delegate().copy(format) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    };
    let t = table.clone();
    let rows = table.clone();
    let shown = table.clone();
    let mut menu = menu
        .item(PopupMenuItem::new("Show whole value").on_click(move |_, window, cx| {
            let shown = shown.clone();
            window.defer(cx, move |window, cx| show_value(&shown, window, cx));
        }))
        .separator()
        .item(PopupMenuItem::new("Copy").on_click(copy(CopyFormat::Cells, table.clone())))
        .submenu("Copy as", window, cx, move |menu, _, _| {
            let formats = CopyFormat::ALL.into_iter().filter(|f| *f != CopyFormat::Cells && (sql || !f.needs_sql()));
            formats.fold(menu, |m, f| m.item(PopupMenuItem::new(f.label()).on_click(copy(f, t.clone()))))
        })
        .item(PopupMenuItem::new(if many { "Copy whole rows" } else { "Copy whole row" }).on_click(move |_, _, cx| {
            let text = rows.update(cx, |t, cx| {
                let d = t.delegate_mut();
                let b = d.block()?;
                d.block = Some(Block { from: (b.from.0, 0), to: (b.to.0, d.columns.len() - 1) });
                cx.notify();
                d.copy(CopyFormat::Cells)
            });
            if let Some(text) = text {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }));
    let Some(on) = on else { return menu };
    let item = |label: &'static str, make: Rc<dyn Fn() -> GridCommand>| {
        let on = on.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| on(make(), window, cx))
    };
    if references {
        menu = menu.item(item("Open referenced row", Rc::new(move || GridCommand::OpenReference(row, col))));
    }
    if editable {
        menu = menu
            .separator()
            .item(item("Paste", Rc::new(|| GridCommand::Paste)))
            .item(item("Edit cell", Rc::new(move || GridCommand::EditCell(row, col))))
            .when(list, |m| m.item(item("Pick a value...", Rc::new(move || GridCommand::Pick(row, col)))))
            .item(item("Set to NULL", Rc::new(|| GridCommand::SetValue(Value::Null))))
            .item(item("Set to empty text", Rc::new(|| GridCommand::SetValue(Value::Text(String::new())))))
            .separator()
            .item(item(if many { "Duplicate rows" } else { "Duplicate row" }, Rc::new(|| GridCommand::Duplicate)))
            .item(item(if many { "Delete rows" } else { "Delete row" }, Rc::new(|| GridCommand::Delete)));
    }
    menu
}

/// The selected cell's value in a dialog, where it can be edited too.
pub fn show_value(table: &Grid, window: &mut Window, cx: &mut App) {
    let d = table.read(cx).delegate();
    let Some((row, col)) = d.current() else { return };
    let (name, value) = (d.columns[col].name.clone(), d.rows[row].value(col).clone());
    let on = d.on_command.clone().filter(|_| d.can_edit(col) && d.rows[row].state != RowState::Deleted);
    let was_null = value.is_null();
    let table = table.clone();
    let save = on.map(|on| {
        Rc::new(move |text: String, window: &mut Window, cx: &mut App| {
            // Nothing typed into a NULL leaves it one.
            if (was_null && text.is_empty()) || table.read(cx).delegate().block().is_none_or(|b| !b.contains(row, col)) {
                return;
            }
            table.update(cx, |t, _| t.delegate_mut().block = Some(Block { from: (row, col), to: (row, col) }));
            on(GridCommand::SetValue(Value::Text(text)), window, cx);
        }) as Rc<dyn Fn(String, &mut Window, &mut App)>
    });
    crate::viewer::open(&name, &value, save, window, cx);
}

/// Keeps the block of cells in step with what the library selected.
pub fn follow(table: &Entity<TableState<GridDelegate>>, ev: &TableEvent, window: &mut Window, cx: &mut App) {
    let shift = window.modifiers().shift;
    table.update(cx, |t, cx| {
        let d = t.delegate_mut();
        let (rows, cols) = (d.rows.len().saturating_sub(1), d.columns.len().saturating_sub(1));
        let from = d.block.map(|b| b.from).filter(|_| shift);
        match ev {
            TableEvent::SelectCell(r, c) => {
                if d.expected.take() == Some((*r, *c)) {
                    return;
                }
                d.block = Some(Block { from: from.unwrap_or((*r, *c)), to: (*r, *c) });
            }
            TableEvent::SelectRow(r) => d.block = Some(Block { from: (from.map_or(*r, |f| f.0), 0), to: (*r, cols) }),
            TableEvent::SelectColumn(c) => d.block = Some(Block { from: (0, from.map_or(*c, |f| f.1)), to: (rows, *c) }),
            TableEvent::ClearSelection => d.block = None,
            _ => return,
        }
        cx.notify();
    });
}

/// The grid with its keys: copying, selecting with Shift, and everything.
pub fn view(table: &Grid, cx: &App) -> Div {
    let row_height = px(26.) + (crate::theme::data_text(cx) - UI_TEXT).max(px(0.)) * 1.5;
    let extend = |dr: isize, dc: isize| {
        let t = table.clone();
        move |cx: &mut App| {
            t.update(cx, |t, cx| {
                let d = t.delegate_mut();
                let Some(b) = d.block() else { return };
                let step = |at: usize, by: isize, n: usize| at.saturating_add_signed(by).min(n.saturating_sub(1));
                let to = (step(b.to.0, dr, d.rows.len()), step(b.to.1, dc, d.columns.len()));
                d.block = Some(Block { from: b.from, to });
                t.scroll_to_row(to.0, cx);
                t.scroll_to_col(to.1, cx);
                cx.notify();
            })
        }
    };
    let (up, down, left, right) = (extend(-1, 0), extend(1, 0), extend(0, -1), extend(0, 1));
    let (copied, all, shown) = (table.clone(), table.clone(), table.clone());
    div()
        .size_full()
        .on_action(move |_: &CopyCells, _, cx| {
            if let Some(text) = copied.read(cx).delegate().copy(CopyFormat::Cells) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        })
        .on_action(move |_: &ViewValue, window, cx| show_value(&shown, window, cx))
        .on_action(move |_: &SelectAllCells, _, cx| {
            all.update(cx, |t, cx| {
                let d = t.delegate_mut();
                if !d.rows.is_empty() && !d.columns.is_empty() {
                    d.block = Some(Block { from: (0, 0), to: (d.rows.len() - 1, d.columns.len() - 1) });
                }
                cx.notify();
            })
        })
        .on_action(move |_: &ExtendUp, _, cx| up(cx))
        .on_action(move |_: &ExtendDown, _, cx| down(cx))
        .on_action(move |_: &ExtendLeft, _, cx| left(cx))
        .on_action(move |_: &ExtendRight, _, cx| right(cx))
        .child(DataTable::new(table).stripe(true).bordered(false).with_size(gpui_kit::component::Size::Size(row_height)))
        .children(table.read(cx).delegate().menu.as_ref().map(|m| {
            deferred(anchored().position(m.position).snap_to_window_with_margin(px(8.)).child(div().occlude().child(m.menu.clone()))).with_priority(1)
        }))
}

/// A read-only grid entity for the given data.
pub fn readonly_table(columns: Vec<ResultColumn>, rows: Vec<Vec<Value>>, window: &mut Window, cx: &mut App) -> Entity<TableState<GridDelegate>> {
    let mut d = GridDelegate::new();
    d.set_data(columns, rows);
    cx.new(|cx| {
        crate::theme::follow_text_size(cx);
        TableState::new(d, window, cx).cell_selectable(true).col_movable(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn sorts_its_own_rows() {
        let mut g = GridDelegate::new();
        let columns = ["n", "t"].map(|n| ResultColumn { name: n.into(), ..Default::default() }).to_vec();
        let row = |n: Option<i64>, t: &str| vec![n.map_or(Value::Null, Value::Int), Value::Text(t.into())];
        g.set_data(columns.clone(), vec![row(Some(10), "b"), row(None, "c"), row(Some(9), "a"), row(Some(10), "a")]);
        let shown = |g: &GridDelegate| g.rows.iter().map(|r| format!("{}{}", r.value(0).display(), r.value(1).display())).collect::<Vec<_>>().join(" ");
        let click = |g: &mut GridDelegate, col| {
            g.sorted = g.next_sort(col);
            g.sort_rows();
        };
        click(&mut g, 0);
        assert_eq!(shown(&g), "NULLc 9a 10b 10a");
        click(&mut g, 0);
        assert_eq!(shown(&g), "10b 10a 9a NULLc");
        // New rows keep the order, and widths set by hand stay.
        g.keep_widths(&[px(300.), g.widths[1]]);
        g.set_data(columns, vec![row(Some(1), "x"), row(Some(2), "y")]);
        assert_eq!((shown(&g).as_str(), g.widths[0], g.kept_widths.len()), ("2y 1x", px(300.), 1));
        click(&mut g, 0);
        assert_eq!((shown(&g).as_str(), g.sorted.is_none()), ("1x 2y", true));
    }

    fn grid() -> GridDelegate {
        let mut g = GridDelegate::new();
        g.set_data(
            vec![ResultColumn { name: "id".into(), ..Default::default() }, ResultColumn { name: "name".into(), ..Default::default() }],
            vec![vec![Value::Int(1), "a".into()], vec![Value::Int(2), "b".into()]],
        );
        g
    }

    #[::core::prelude::v1::test]
    fn staged_changes() {
        let mut g = grid();
        g.set_cell(0, 1, "z".into());
        g.toggle_delete(1);
        let r = g.insert_row(Some(vec![Value::Int(3), "c".into()]));
        assert_eq!(r, 2);
        let (changes, kind) = g.changes(&["id".into()]);
        assert_eq!(kind, KeyKind::PrimaryKey);
        assert_eq!(changes, vec![
            RowChange::Update { key: vec![("id".into(), Value::Int(1))], values: vec![("name".into(), "z".into())] },
            RowChange::Delete { key: vec![("id".into(), Value::Int(2))] },
            RowChange::Insert { values: vec![("id".into(), Value::Int(3)), ("name".into(), "c".into())] },
        ]);
        // Setting a cell back to its original value drops the edit.
        g.set_cell(0, 1, "a".into());
        g.discard();
        assert!(!g.has_changes());
        assert_eq!(g.rows.len(), 2);
    }
}
