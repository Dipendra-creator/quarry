//! Table tab: data grid with filters, paging and staged edits, plus the
//! editable structure view.

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::alter::{ColumnDef, StructureChange};
use quarry_core::looks::TableLook;
use quarry_core::query::{ANY_COLUMN, RAW_SQL};
use quarry_core::{BrowseRequest, Filter, FilterOp, Item, ItemKind, ResultColumn, Session, Sort, TableRef, TableStructure, Value};

use crate::grid::{CellEditor, GridCommand, GridDelegate, RowState};
use crate::state::db;
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::widgets::{footer_button, icon, segmented};
use crate::{guard, prompt};

const PG_OPS: [FilterOp; 22] = [
    FilterOp::Eq,
    FilterOp::NotEq,
    FilterOp::Lt,
    FilterOp::Gt,
    FilterOp::LtEq,
    FilterOp::GtEq,
    FilterOp::In,
    FilterOp::NotIn,
    FilterOp::IsNull,
    FilterOp::IsNotNull,
    FilterOp::Between,
    FilterOp::NotBetween,
    FilterOp::Like,
    FilterOp::ILike,
    FilterOp::Contains,
    FilterOp::NotContains,
    FilterOp::ContainsCi,
    FilterOp::NotContainsCi,
    FilterOp::HasPrefix,
    FilterOp::HasSuffix,
    FilterOp::HasPrefixCi,
    FilterOp::HasSuffixCi,
];

/// The filter bar's name for a column choice: MongoDB's raw filter is a
/// query document, not SQL.
fn column_label(column: &str, kind: quarry_core::DriverKind) -> String {
    if column == RAW_SQL && kind == quarry_core::DriverKind::MongoDb { "Raw query (JSON)".into() } else { column.to_string() }
}

/// Operators each engine offers in the filter bar.
pub fn operators(driver: quarry_core::DriverKind) -> Vec<FilterOp> {
    if driver.is_postgres() {
        PG_OPS.to_vec()
    } else {
        PG_OPS
            .iter()
            .copied()
            .filter(|o| !matches!(o, FilterOp::ILike | FilterOp::ContainsCi | FilterOp::NotContainsCi | FilterOp::HasPrefixCi | FilterOp::HasSuffixCi))
            .collect()
    }
}

/// The selected row, for the right-hand detail pane.
#[derive(Clone)]
pub struct RowSnapshot {
    /// The grid it is a row of.
    pub grid: EntityId,
    pub row: usize,
    pub columns: Vec<ResultColumn>,
    pub values: Vec<Value>,
    pub editable: bool,
    /// Columns that cannot be edited even so.
    pub readonly: Vec<usize>,
    /// The table it is a row of, to look for rows that point to it.
    pub of: Option<(Arc<Session>, TableRef)>,
}

/// Takes a value while it is typed in the pane at the right: its row, column and text.
pub type CellSink = std::rc::Rc<dyn Fn(usize, usize, Value, &mut App)>;

pub enum DataViewEvent {
    /// Staged changes, selection or loading state changed.
    Changed,
    /// Stop what is being read.
    Stop,
    Log(String),
    RowSelected(Option<RowSnapshot>),
    OpenTable(Item, Vec<Filter>),
    /// The change history of the table, or of one row by its key.
    OpenHistory(Option<quarry_core::changes::ColumnValues>),
    OpenSql(String),
    /// Show this item as documents (MongoDB, Redis) instead.
    ShowDocuments,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Data,
    Structure,
}

/// The three editable grids of a table tab.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grid {
    Data,
    Columns,
    Indexes,
}

// Column layout of the structure grids.
const COLUMNS_HEADERS: [&str; 8] = ["column_name", "data_type", "is_nullable", "column_default", "comment", "primary_key", "extra", "foreign_key"];
const COLUMNS_READONLY: [usize; 3] = [5, 6, 7];
const INDEX_HEADERS: [&str; 6] = ["index_name", "columns", "is_unique", "is_primary", "method", "definition"];
const INDEX_READONLY: [usize; 3] = [3, 4, 5];

struct FilterRow {
    enabled: bool,
    column: String,
    op: FilterOp,
    value: Entity<InputState>,
}

pub struct DataView {
    pub session: Arc<Session>,
    pub item: Item,
    pub structure: Option<TableStructure>,
    pub table: Entity<TableState<GridDelegate>>,
    mode: Mode,
    columns_table: Option<Entity<TableState<GridDelegate>>>,
    indexes_table: Option<Entity<TableState<GridDelegate>>>,
    fks_table: Option<Entity<TableState<GridDelegate>>>,
    editing: Option<Grid>,
    filters: Vec<FilterRow>,
    show_filters: bool,
    sort: Vec<Sort>,
    offset: u64,
    limit: u32,
    limit_input: Entity<InputState>,
    offset_input: Entity<InputState>,
    total: Option<u64>,
    /// Since when the rows, or their number, are being read.
    busy: Option<Instant>,
    counting: bool,
    /// Which reload the table waits for; an earlier one's rows are dropped.
    reloads: u64,
    error: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DataViewEvent> for DataView {}

fn yes(b: bool) -> Value {
    Value::Text(if b { "YES" } else { "NO" }.into())
}

fn opt(o: &Option<String>) -> Value {
    o.clone().map(Value::Text).unwrap_or(Value::Null)
}

fn text(v: &Value) -> Option<String> {
    v.as_edit_text().filter(|s| !s.is_empty())
}

/// A column definition from a row of the columns grid.
fn column_def(values: &[Value]) -> ColumnDef {
    ColumnDef {
        name: values[0].display(),
        data_type: values[1].display(),
        nullable: !values[2].display().eq_ignore_ascii_case("no"),
        default: text(&values[3]),
        comment: text(&values[4]),
    }
}

impl DataView {
    pub fn new(session: Arc<Session>, item: Item, filters: Vec<Filter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limit = session.config.page_size.max(1);
        let table = Self::make_grid(Grid::Data, session.can_edit(item.kind) && !session.read_only(), vec![], window, cx);
        let limit_input = cx.new(|cx| InputState::new(window, cx).default_value(limit.to_string()));
        let offset_input = cx.new(|cx| InputState::new(window, cx).default_value("0"));
        let subs = vec![cx.subscribe_in(&table, window, |v, _, ev, window, cx| v.on_table_event(Grid::Data, ev, window, cx))];
        let mut view = Self {
            session,
            item,
            structure: None,
            table,
            mode: Mode::Data,
            columns_table: None,
            indexes_table: None,
            fks_table: None,
            editing: None,
            filters: vec![],
            show_filters: !filters.is_empty(),
            sort: vec![],
            offset: 0,
            limit,
            limit_input,
            offset_input,
            total: None,
            busy: None,
            counting: false,
            reloads: 0,
            error: None,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        for f in filters {
            view.add_filter(Some(f), window, cx);
        }
        if view.session.kind().is_sql() {
            let look = TableLook::load(&view.session.config.id, &view.session.database(), &view.item.table);
            view.table.update(cx, |t, _| {
                let d = t.delegate_mut();
                d.kept_widths = look.widths.iter().map(|(n, w)| (n.clone(), px(*w))).collect();
                (d.pinned, d.hidden) = (look.pinned.clone(), look.hidden.iter().cloned().collect());
                d.sorted = look.sort.first().map(|s| (s.column.clone(), s.descending));
            });
            view.sort = look.sort;
        }
        let has_history = view.item.kind == ItemKind::Table && view.session.no_versions().is_none() && !quarry_core::versions::is_own(&view.item.table);
        view.table.update(cx, |t, _| t.delegate_mut().has_history = has_history);
        view.load_structure(true, window, cx);
        view
    }

    fn make_grid(grid: Grid, editable: bool, readonly: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) -> Entity<TableState<GridDelegate>> {
        let mut delegate = GridDelegate::new();
        delegate.editable = editable;
        delegate.readonly_cols = readonly;
        delegate.sortable = grid == Grid::Data;
        delegate.complete = grid != Grid::Data;
        let this = cx.entity().downgrade();
        delegate.on_command = Some(std::rc::Rc::new(move |cmd, window, cx| {
            let _ = this.update(cx, |v, cx| v.command(grid, cmd, window, cx));
        }));
        cx.new(|cx| {
            crate::theme::follow_text_size(cx);
            TableState::new(delegate, window, cx).cell_selectable(true).col_movable(false)
        })
    }

    fn grid(&self, g: Grid) -> Option<Entity<TableState<GridDelegate>>> {
        match g {
            Grid::Data => Some(self.table.clone()),
            Grid::Columns => self.columns_table.clone(),
            Grid::Indexes => self.indexes_table.clone(),
        }
    }

    fn grids(&self) -> Vec<Entity<TableState<GridDelegate>>> {
        [Grid::Data, Grid::Columns, Grid::Indexes].into_iter().filter_map(|g| self.grid(g)).collect()
    }

    pub fn title(&self) -> String {
        self.item.name().to_string()
    }

    pub fn has_changes(&self, cx: &App) -> bool {
        self.grids().iter().any(|g| g.read(cx).delegate().has_changes())
    }

    fn table_ref(&self) -> TableRef {
        self.item.table.clone()
    }

    fn on_table_event(&mut self, grid: Grid, ev: &TableEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.grid(grid) {
            crate::grid::follow(&t, ev, window, cx);
        }
        match ev {
            TableEvent::ColumnWidthsChanged(widths) => {
                if let Some(t) = self.grid(grid) {
                    let scale = crate::theme::text_scale(cx);
                    let widths: Vec<Pixels> = widths.iter().map(|w| *w / scale).collect();
                    t.update(cx, |t, _| t.delegate_mut().keep_widths(&widths));
                }
                if grid == Grid::Data {
                    self.save_look(cx);
                }
            }
            TableEvent::DoubleClickedCell(r, c) => {
                if let Some(c) = self.grid(grid).and_then(|t| t.read(cx).delegate().at(*c)) {
                    self.edit_cell(grid, *r, c, window, cx);
                }
            }
            TableEvent::SelectCell(r, _) | TableEvent::SelectRow(r) if grid == Grid::Data => {
                let snap = self.snapshot(*r, cx);
                cx.emit(DataViewEvent::RowSelected(snap));
            }
            TableEvent::ClearSelection if grid == Grid::Data => cx.emit(DataViewEvent::RowSelected(None)),
            _ => {}
        }
    }

    pub fn snapshot(&self, row: usize, cx: &App) -> Option<RowSnapshot> {
        let d = self.table.read(cx).delegate();
        let r = d.rows.get(row)?;
        Some(RowSnapshot { grid: self.table.entity_id(), row, columns: d.columns.clone(), values: r.current(), editable: d.editable && r.state != RowState::Deleted, readonly: vec![], of: (self.session.kind().is_relational() && r.state != RowState::Inserted).then(|| (self.session.clone(), self.table_ref())) })
    }

    fn selected_row(&self, grid: Grid, cx: &App) -> Option<usize> {
        let t = self.grid(grid)?;
        let t = t.read(cx);
        t.selected_cell().map(|(r, _)| r).or(t.selected_row())
    }

    // ---- loading -------------------------------------------------------

    fn load_structure(&mut self, then_reload: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.item.kind.has_rows() {
            return;
        }
        let (session, t) = (self.session.clone(), self.table_ref());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.structure(&t).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                // An order kept from last time may name a column that is gone.
                let known = r.as_ref().map(|s| s.columns.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
                this.only_sort_by(known, cx);
                if let Ok(s) = r {
                    this.set_structure(s, window, cx);
                }
                if then_reload {
                    // First page after the structure, so it can be ordered by primary key.
                    this.read(window, cx);
                }
            });
        })
        .detach();
    }

    /// Tables can be edited, but only with full access.
    fn editable(&self) -> bool {
        self.session.can_edit(self.item.kind) && !self.session.read_only()
    }

    /// Follows the title bar's Read only / Full access toggle.
    pub fn refresh_access(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_edit(false, window, cx);
        }
        let editable = self.editable();
        for t in self.grids() {
            t.update(cx, |t, cx| {
                t.delegate_mut().editable = editable;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn set_structure(&mut self, s: TableStructure, window: &mut Window, cx: &mut Context<Self>) {
        // A collection's fields are sampled, not declared: shown, not edited.
        let editable = self.editable() && self.session.kind().is_sql();
        let origin = crate::grid::Origin { kind: self.session.kind(), table: self.table_ref(), key: s.primary_key() };
        self.table.update(cx, |t, _| t.delegate_mut().origin = Some(origin));
        let headers = |h: &[&str]| h.iter().map(|n| ResultColumn { name: n.to_string(), type_name: String::new() }).collect::<Vec<_>>();
        let columns = Self::make_grid(Grid::Columns, editable, COLUMNS_READONLY.to_vec(), window, cx);
        columns.update(cx, |t, cx| {
            t.delegate_mut().set_data(
                headers(&COLUMNS_HEADERS),
                s.columns
                    .iter()
                    .map(|c| {
                        vec![
                            c.name.clone().into(),
                            c.data_type.clone().into(),
                            yes(c.nullable),
                            opt(&c.default),
                            opt(&c.comment),
                            yes(c.primary_key),
                            opt(&c.extra),
                            opt(&c.references),
                        ]
                    })
                    .collect(),
            );
            t.refresh(cx);
        });
        let indexes = Self::make_grid(Grid::Indexes, editable, INDEX_READONLY.to_vec(), window, cx);
        indexes.update(cx, |t, cx| {
            t.delegate_mut().set_data(
                headers(&INDEX_HEADERS),
                s.indexes
                    .iter()
                    .map(|i| vec![i.name.clone().into(), i.columns.join(", ").into(), yes(i.unique), yes(i.primary), opt(&i.method), opt(&i.definition)])
                    .collect(),
            );
            t.refresh(cx);
        });
        let fks = Self::make_grid(Grid::Data, false, vec![], window, cx);
        fks.update(cx, |t, cx| {
            t.delegate_mut().sortable = false;
            t.delegate_mut().set_data(
                headers(&["constraint_name", "columns", "referenced_table", "referenced_columns", "on_update", "on_delete"]),
                s.foreign_keys
                    .iter()
                    .map(|f| {
                        vec![
                            f.name.clone().into(),
                            f.columns.join(", ").into(),
                            TableRef::new(f.ref_schema.as_deref(), &f.ref_table).qualified().into(),
                            f.ref_columns.join(", ").into(),
                            f.on_update.clone().into(),
                            f.on_delete.clone().into(),
                        ]
                    })
                    .collect(),
            );
            t.refresh(cx);
        });
        self._subs.push(cx.subscribe_in(&columns, window, |v, _, ev, window, cx| v.on_table_event(Grid::Columns, ev, window, cx)));
        self._subs.push(cx.subscribe_in(&indexes, window, |v, _, ev, window, cx| v.on_table_event(Grid::Indexes, ev, window, cx)));
        self.columns_table = Some(columns);
        self.indexes_table = Some(indexes);
        self.fks_table = Some(fks);
        self.structure = Some(s);
        self.mark_references(cx);
        cx.emit(DataViewEvent::Changed);
        cx.notify();
    }

    fn mark_references(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.structure else { return };
        let refs: Vec<String> = s.columns.iter().filter(|c| c.references.is_some()).map(|c| c.name.clone()).collect();
        let kind = self.session.kind();
        let lists: Vec<String> = s.columns.iter().filter(|c| kind.is_sql() && quarry_core::choices::may_have(kind, c)).map(|c| c.name.clone()).collect();
        self.table.update(cx, |t, cx| {
            let d = t.delegate_mut();
            d.lists = d.columns.iter().map(|c| lists.contains(&c.name)).collect();
            d.references = d.columns.iter().map(|c| refs.contains(&c.name)).collect();
            cx.notify();
        });
    }

    fn active_filters(&self, cx: &App) -> Vec<Filter> {
        self.filters
            .iter()
            .map(|f| Filter { column: f.column.clone(), op: f.op, value: f.value.read(cx).value().to_string(), enabled: f.enabled })
            .filter(|f| f.enabled && !f.column.is_empty())
            .collect()
    }

    fn browse_request(&self, cx: &App) -> BrowseRequest {
        let sort = match (&self.structure, self.sort.is_empty()) {
            (Some(s), true) => s.primary_key().into_iter().map(|column| Sort { column, descending: false }).collect(),
            _ => self.sort.clone(),
        };
        BrowseRequest { table: self.table_ref(), filters: self.active_filters(cx), sort, limit: self.limit, offset: self.offset, columns: vec![] }
    }

    pub fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// The filters as they stand, for opening this tab again.
    pub fn filters(&self, cx: &App) -> Vec<Filter> {
        self.filters
            .iter()
            .map(|f| Filter { column: f.column.clone(), op: f.op, value: f.value.read(cx).value().to_string(), enabled: f.enabled })
            .filter(|f| !f.column.is_empty())
            .collect()
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(window, cx, |_, _, _| {});
    }

    /// Makes a change to what is shown and reads the rows again. Asks first
    /// when edits that were not saved would be lost by it.
    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let edits = self.table.read(cx).delegate().rows.iter().filter(|r| r.state != RowState::Normal || !r.edits.is_empty()).count();
        if edits == 0 {
            change(self, window, cx);
            return self.read(window, cx);
        }
        let this = cx.entity().downgrade();
        let what = if edits == 1 { "1 row has a change that is".to_string() } else { format!("{edits} rows have changes that are") };
        crate::prompt::confirm("Changes not saved", &format!("{what} not saved yet. Going on reads the rows again and drops them."), "Drop the changes", window, cx, move |window, cx| {
            let _ = this.update(cx, |v, cx| {
                change(v, window, cx);
                v.read(window, cx);
            });
        });
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.item.kind.has_rows() {
            return;
        }
        let req = self.browse_request(cx);
        if self.busy.replace(Instant::now()).is_none() {
            crate::widgets::tick(cx, |this: &Self| this.busy());
        }
        self.counting = false;
        self.reloads += 1;
        let reload = self.reloads;
        self.error = None;
        cx.notify();
        let session = self.session.clone();
        let count_filters = req.filters.clone();
        let t = self.table_ref();
        cx.spawn_in(window, async move |this, cx| {
            let s2 = session.clone();
            let r = db(async move { s2.browse(&req).await }).await;
            let go_on = this.update_in(cx, |this, _, cx| {
                if this.reloads != reload {
                    return false;
                }
                this.counting = r.is_ok();
                match r {
                    Ok(result) => {
                        cx.emit(DataViewEvent::Log(result.statement.clone()));
                        this.table.update(cx, |t, cx| {
                            t.delegate_mut().set_data(result.columns, result.rows);
                            t.refresh(cx);
                            cx.notify();
                        });
                        this.mark_references(cx);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.emit(DataViewEvent::Changed);
                cx.emit(DataViewEvent::RowSelected(None));
                cx.notify();
                if !this.counting {
                    this.busy = None;
                }
                this.counting
            });
            if !go_on.unwrap_or(false) {
                return;
            }
            let count = db(async move { session.count(&t, &count_filters).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.reloads != reload {
                    return;
                }
                this.busy = None;
                this.counting = false;
                this.total = count.ok();
                cx.notify();
            });
        })
        .detach();
    }

    fn page(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.offset as i64 + delta * self.limit as i64;
        if next < 0 || (delta > 0 && self.total.is_some_and(|t| next as u64 >= t)) {
            return;
        }
        self.go(window, cx, move |v, window, cx| {
            v.offset = next as u64;
            v.sync_paging_inputs(window, cx);
        });
    }

    fn sync_paging_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (l, o) = (self.limit.to_string(), self.offset.to_string());
        self.limit_input.update(cx, |s, cx| s.set_value(l, window, cx));
        self.offset_input.update(cx, |s, cx| s.set_value(o, window, cx));
    }

    fn apply_paging(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(window, cx, |v, _, cx| {
            v.limit = v.limit_input.read(cx).value().trim().parse().unwrap_or(v.limit).max(1);
            v.offset = v.offset_input.read(cx).value().trim().parse().unwrap_or(0);
        });
    }

    // ---- filters ---------------------------------------------------------

    pub fn toggle_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_filters = !self.show_filters;
        if self.show_filters && self.filters.is_empty() {
            self.add_filter(None, window, cx);
        }
        if let Some(f) = self.filters.first() {
            let h = f.value.read(cx).focus_handle(cx);
            window.focus(&h, cx);
        }
        cx.notify();
    }

    fn add_filter(&mut self, f: Option<Filter>, window: &mut Window, cx: &mut Context<Self>) {
        let f = f.unwrap_or_else(|| Filter { column: ANY_COLUMN.into(), op: FilterOp::ContainsCi, value: String::new(), enabled: true });
        let op = if operators(self.session.kind()).contains(&f.op) { f.op } else { FilterOp::Contains };
        let value = cx.new(|cx| InputState::new(window, cx).placeholder(op.placeholder()).default_value(f.value.clone()));
        self._subs.push(cx.subscribe_in(&value, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.go(window, cx, |v, _, _| v.offset = 0);
            }
        }));
        self.filters.push(FilterRow { enabled: f.enabled, column: f.column, op, value });
        cx.notify();
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(window, cx, |v, window, cx| {
            v.filters.clear();
            v.add_filter(None, window, cx);
            v.offset = 0;
        });
    }

    fn only_sort_by(&mut self, known: Vec<String>, cx: &mut Context<Self>) {
        if self.session.kind().is_sql() && self.sort.iter().any(|s| !known.contains(&s.column)) {
            self.sort.clear();
            self.table.update(cx, |t, _| t.delegate_mut().sorted = None);
        }
    }

    /// Keeps the order and the widths for the next time this table is opened.
    fn save_look(&self, cx: &App) {
        if self.session.kind().is_sql() {
            let d = self.table.read(cx).delegate();
            let widths = d.kept_widths.iter().map(|(n, w)| (n.clone(), f32::from(*w))).collect();
            let look = TableLook { widths, sort: self.sort.clone(), pinned: d.pinned.clone(), hidden: d.hidden.iter().cloned().collect() };
            // Not being able to keep it is no reason to interrupt.
            let _ = look.save(&self.session.config.id, &self.session.database(), &self.item.table);
        }
    }

    fn sort_by(&mut self, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.table.read(cx).delegate().next_sort(col);
        self.go(window, cx, move |v, _, cx| {
            v.sort = next.iter().map(|(column, descending)| Sort { column: column.clone(), descending: *descending }).collect();
            v.table.update(cx, |t, cx| {
                t.delegate_mut().sorted = next.clone();
                t.refresh(cx);
            });
            v.save_look(cx);
        });
    }

    /// What the values of a column are, in all rows that the filters let through.
    fn summary(&mut self, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.table.read(cx).delegate().columns.get(col).map(|c| c.name.clone()) else { return };
        let info = self.structure.as_ref().and_then(|s| s.column(&name)).cloned();
        let filters = self.active_filters(cx);
        let about = if filters.is_empty() { "of the whole table" } else { "of the rows that fit the filters" };
        let d = self.table.read(cx).delegate();
        // Where there is no SQL to ask with, what is here has to do.
        let Some(info) = info.filter(|_| self.session.kind().is_relational()) else {
            let here = quarry_core::profile::of(d.rows.iter().filter(|r| r.state != RowState::Inserted).map(|r| &r.original[col]));
            return crate::summary::open(&name, "of the rows shown here", here, window, cx);
        };
        let (session, table) = (self.session.clone(), self.table_ref());
        crate::summary::load(&name, about, async move { session.column_summary(&table, &info, &filters).await }, window, cx);
    }

    // ---- editing ---------------------------------------------------------

    fn command(&mut self, grid: Grid, cmd: GridCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        match cmd {
            GridCommand::Sort(col) if grid == Grid::Data => self.sort_by(col, window, cx),
            GridCommand::Sort(..) => {}
            GridCommand::SetValue(v) => {
                let cells = t.read(cx).delegate().cells();
                self.set_cells(grid, cells.into_iter().map(|(r, c)| (r, c, v.clone())).collect(), cx);
            }
            GridCommand::Paste => self.paste(grid, cx),
            GridCommand::EditCell(r, c) => self.edit_cell(grid, r, c, window, cx),
            GridCommand::Pick(r, c) if grid == Grid::Data => self.pick_value(r, c, window, cx),
            GridCommand::Pick(..) => {}
            GridCommand::Duplicate => self.duplicate_rows(grid, cx),
            GridCommand::Delete => self.delete_rows(grid, cx),
            GridCommand::OpenReference(r, c) => self.open_reference(r, c, cx),
            GridCommand::History(r) => self.row_history(r, cx),
            GridCommand::Summary(c) if grid == Grid::Data => self.summary(c, window, cx),
            GridCommand::Arranged if grid == Grid::Data => self.save_look(cx),
            GridCommand::Summary(_) | GridCommand::Arranged => {}
        }
    }

    /// Stages every cell that can be edited, and shows the first row again.
    fn set_cells(&mut self, grid: Grid, cells: Vec<(usize, usize, Value)>, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        let Some(first) = cells.first().map(|c| c.0) else { return };
        t.update(cx, |t, cx| {
            t.delegate_mut().stage(cells);
            cx.notify();
        });
        cx.emit(DataViewEvent::Changed);
        if grid == Grid::Data {
            let snap = self.snapshot(first, cx);
            cx.emit(DataViewEvent::RowSelected(snap));
        }
    }

    /// Cells from a spreadsheet, from the selection's first cell on. One
    /// value fills the whole selection; rows past the end become new ones.
    pub fn paste(&mut self, grid: Grid, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let d = t.read(cx).delegate();
        let cells = d.pasted(&text);
        let have = d.rows.len();
        // In the structure a new row is a new column, which needs more than a name.
        let need = if grid == Grid::Data { cells.iter().map(|c| c.0 + 1).max().unwrap_or(0) } else { 0 };
        if need > have {
            t.update(cx, |t, cx| {
                for _ in have..need {
                    t.delegate_mut().insert_row(None);
                }
                t.refresh(cx);
            });
        }
        self.set_cells(grid, cells, cx);
    }

    pub fn set_cell(&mut self, grid: Grid, row: usize, col: usize, value: Value, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        if !t.read(cx).delegate().can_edit(col) {
            return;
        }
        t.update(cx, |t, cx| {
            t.delegate_mut().set_cell(row, col, value);
            cx.notify();
        });
        cx.emit(DataViewEvent::Changed);
        if grid == Grid::Data {
            self.show_selected(cx);
        }
    }

    /// Stages what is being typed in the pane at the right, which shows it already.
    pub fn type_in(&mut self, row: usize, col: usize, value: Value, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            t.delegate_mut().type_in(row, col, value);
            cx.notify();
        });
        cx.emit(DataViewEvent::Changed);
    }

    /// Where the arrow keys go from cell to cell.
    pub fn focus_rows(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.table.focus_handle(cx), cx);
    }

    /// Shows the selected row in the pane at the right as it is now. A click on
    /// another row ends an edit too, so it need not be the row that was edited.
    fn show_selected(&self, cx: &mut Context<Self>) {
        let snap = self.selected_row(Grid::Data, cx).and_then(|r| self.snapshot(r, cx));
        cx.emit(DataViewEvent::RowSelected(snap));
    }

    fn edit_cell(&mut self, grid: Grid, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        if !t.read(cx).delegate().can_edit(col) {
            return;
        }
        if self.editing.is_some() {
            self.finish_edit(true, window, cx);
        }
        if t.read(cx).delegate().has_lines(row, col) {
            return crate::grid::show_value(&t, window, cx);
        }
        let current = t.read(cx).delegate().rows.get(row).map(|r| r.value(col).as_edit_text().unwrap_or_default());
        let Some(current) = current else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        self._subs.push(cx.subscribe_in(&input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.finish_edit(true, window, cx),
            _ => {}
        }));
        let focus = input.read(cx).focus_handle(cx);
        t.update(cx, |t, cx| {
            t.delegate_mut().editing = Some(CellEditor { row, col, input });
            cx.notify();
        });
        self.editing = Some(grid);
        window.focus(&focus, cx);
    }

    fn finish_edit(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grid) = self.editing.take() else { return };
        let Some(t) = self.grid(grid) else { return };
        let Some(ed) = t.update(cx, |t, cx| {
            cx.notify();
            t.delegate_mut().editing.take()
        }) else {
            return;
        };
        // A click elsewhere has moved the focus already.
        if ed.input.read(cx).focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if commit {
            let text = ed.input.read(cx).value().to_string();
            let value = t.read(cx).delegate().typed(&ed, text);
            if let Some(value) = value {
                self.set_cell(grid, ed.row, ed.col, value, cx);
            }
        }
    }

    /// "+ Row" / "+ Column" / "+ Index".
    pub fn add_row_to(&mut self, grid: Grid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        if !t.read(cx).delegate().editable {
            return;
        }
        let defaults = match grid {
            Grid::Data => None,
            Grid::Columns => Some(vec![
                Value::Text(String::new()),
                Value::Text(self.default_type().into()),
                yes(true),
                Value::Null,
                Value::Null,
                yes(false),
                Value::Null,
                Value::Null,
            ]),
            Grid::Indexes => Some(vec![Value::Text(format!("{}_idx", self.item.name())), Value::Text(String::new()), yes(false), yes(false), Value::Null, Value::Null]),
        };
        let row = t.update(cx, |t, cx| {
            let r = t.delegate_mut().insert_row(defaults);
            t.refresh(cx);
            t.scroll_to_row(r, cx);
            r
        });
        cx.emit(DataViewEvent::Changed);
        self.edit_cell(grid, row, if grid == Grid::Indexes { 1 } else { 0 }, window, cx);
    }

    pub fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let grid = if self.mode == Mode::Structure { Grid::Columns } else { Grid::Data };
        self.add_row_to(grid, window, cx);
    }

    fn default_type(&self) -> &'static str {
        match self.session.kind().base() {
            quarry_core::DriverKind::Postgres | quarry_core::DriverKind::Sqlite => "text",
            quarry_core::DriverKind::SqlServer => "nvarchar(255)",
            _ => "varchar(255)",
        }
    }

    /// The rows of the selection, or the row of the selected cell.
    fn selected_rows(&self, grid: Grid, cx: &App) -> Vec<usize> {
        let block = self.grid(grid).and_then(|t| t.read(cx).delegate().block());
        block.map(|b| b.rows().collect()).unwrap_or_else(|| self.selected_row(grid, cx).into_iter().collect())
    }

    fn row_history(&mut self, row: usize, cx: &mut Context<Self>) {
        let pk = self.structure.as_ref().map(|s| s.primary_key()).unwrap_or_default();
        let d = self.table.read(cx).delegate();
        let Some(r) = d.rows.get(row) else { return };
        let columns: Vec<String> = d.columns.iter().map(|c| c.name.clone()).collect();
        // What is staged is not in the database yet, so by the key it has there.
        let (key, kind) = quarry_core::changes::row_key(&columns, &r.original, &pk);
        cx.emit(DataViewEvent::OpenHistory((kind == quarry_core::KeyKind::PrimaryKey).then_some(key)));
    }

    fn duplicate_rows(&mut self, grid: Grid, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        let rows = self.selected_rows(grid, cx);
        if !t.read(cx).delegate().editable || rows.is_empty() {
            return;
        }
        let pk = if grid == Grid::Data { self.structure.as_ref().map(|s| s.primary_key()).unwrap_or_default() } else { vec![] };
        t.update(cx, |t, cx| {
            let d = t.delegate_mut();
            let mut last = 0;
            for row in rows {
                let Some(src) = d.rows.get(row) else { continue };
                // Primary-key values are left out so the database assigns new ones.
                let values: Vec<Value> = d
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| if pk.contains(&c.name) { Value::Null } else { src.value(i).clone() })
                    .collect();
                last = d.insert_row(None);
                for (i, v) in values.into_iter().enumerate() {
                    if !v.is_null() {
                        d.set_cell(last, i, v);
                    }
                }
            }
            t.refresh(cx);
            t.scroll_to_row(last, cx);
            cx.notify();
        });
        cx.emit(DataViewEvent::Changed);
    }

    fn delete_rows(&mut self, grid: Grid, cx: &mut Context<Self>) {
        let Some(t) = self.grid(grid) else { return };
        let rows = self.selected_rows(grid, cx);
        if !t.read(cx).delegate().editable {
            return;
        }
        t.update(cx, |t, cx| {
            let d = t.delegate_mut();
            // All of them marked: take the marks off. Otherwise mark the rest.
            let all = rows.iter().all(|r| d.rows.get(*r).is_some_and(|r| r.state == RowState::Deleted));
            // From the end, since a new row goes away at once.
            for r in rows.into_iter().rev() {
                if all || d.rows.get(r).is_some_and(|r| r.state != RowState::Deleted) {
                    d.toggle_delete(r);
                }
            }
            t.refresh(cx);
            cx.notify();
        });
        cx.emit(DataViewEvent::Changed);
        if grid == Grid::Data {
            self.show_selected(cx);
        }
    }

    pub fn delete_selected(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_rows(if self.mode == Mode::Structure { Grid::Columns } else { Grid::Data }, cx);
    }

    pub fn duplicate_selected(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.duplicate_rows(Grid::Data, cx);
    }

    pub fn discard(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        for t in self.grids() {
            t.update(cx, |t, cx| {
                t.delegate_mut().discard();
                t.refresh(cx);
                cx.notify();
            });
        }
        cx.emit(DataViewEvent::Changed);
        self.show_selected(cx);
    }

    /// Staged structure edits as changes the core turns into ALTER statements.
    fn structure_changes(&self, cx: &App) -> Vec<StructureChange> {
        let mut out = Vec::new();
        if let Some(t) = &self.columns_table {
            for r in &t.read(cx).delegate().rows {
                match r.state {
                    RowState::Inserted => out.push(StructureChange::AddColumn { column: column_def(&r.current()) }),
                    RowState::Deleted => out.push(StructureChange::DropColumn { name: r.original[0].display() }),
                    RowState::Normal if !r.edits.is_empty() => {
                        out.push(StructureChange::ModifyColumn { old: column_def(&r.original), new: column_def(&r.current()) })
                    }
                    RowState::Normal => {}
                }
            }
        }
        if let Some(t) = &self.indexes_table {
            let add = |v: &[Value]| StructureChange::AddIndex {
                name: v[0].display(),
                columns: v[1].display().split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect(),
                unique: v[2].display().eq_ignore_ascii_case("yes"),
            };
            for r in &t.read(cx).delegate().rows {
                match r.state {
                    RowState::Inserted => out.push(add(&r.current())),
                    RowState::Deleted => out.push(StructureChange::DropIndex { name: r.original[0].display() }),
                    RowState::Normal if !r.edits.is_empty() => {
                        out.push(StructureChange::DropIndex { name: r.original[0].display() });
                        out.push(add(&r.current()));
                    }
                    RowState::Normal => {}
                }
            }
        }
        out
    }

    fn pending_sql(&self, cx: &App) -> Result<Vec<String>, String> {
        let mut sql = self.session.dialect().structure_sql(&self.table_ref(), &self.structure_changes(cx)).map_err(|e| e.to_string())?;
        let pk = self.structure.as_ref().map(|s| s.primary_key()).unwrap_or_default();
        let (changes, kind) = self.table.read(cx).delegate().changes(&pk);
        sql.extend(self.session.changes_sql(&self.table_ref(), &changes, kind));
        Ok(sql)
    }

    pub fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text: SharedString = match self.pending_sql(cx) {
            Ok(sql) if sql.is_empty() => "No changes.".into(),
            Ok(sql) => sql.join("\n").into(),
            Err(e) => e.into(),
        };
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog.title("Preview changes").w(px(640.)).child(
                div()
                    .id("preview")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .rounded(px(4.))
                    .bg(cx.palette().window_secondary)
                    .font_family(cx.palette().mono)
                    .text_size(UI_TEXT)
                    .child(text.clone()),
            )
        });
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.finish_edit(true, window, cx);
        }
        let sql = match self.pending_sql(cx) {
            Ok(sql) if sql.is_empty() => return,
            Ok(sql) => sql.join("\n"),
            Err(e) => return prompt::error("Cannot apply structure changes", &e, window, cx),
        };
        let structure = self.structure_changes(cx);
        let pk = self.structure.as_ref().map(|s| s.primary_key()).unwrap_or_default();
        let (changes, kind) = self.table.read(cx).delegate().changes(&pk);
        let this = cx.entity().downgrade();
        let (session, t) = (self.session.clone(), self.table_ref());
        // Rows go by their key, so only a change of structure can lock a table for long.
        let risky = if structure.is_empty() { None } else { self.session.dialect().structure_sql(&t, &structure).ok().map(|s| s.join("\n")) };
        let run = move |window: &mut Window, cx: &mut App| {
            let (session, t, structure, changes) = (session.clone(), t.clone(), structure.clone(), changes.clone());
            let _ = this.update(cx, |_, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    let r = db(async move {
                        let mut run = session.apply_structure(&t, &structure).await?;
                        run.extend(session.apply_changes(&t, &changes, kind).await?);
                        Ok(run)
                    })
                    .await;
                    let _ = this.update_in(cx, |this, window, cx| match r {
                        Ok(stmts) => {
                            for s in stmts {
                                cx.emit(DataViewEvent::Log(s));
                            }
                            this.load_structure(true, window, cx);
                        }
                        Err(e) => prompt::error("Could not commit changes", &format!("{e:#}"), window, cx),
                    });
                })
                .detach();
            });
        };
        let session = self.session.clone();
        match risky {
            Some(look) => crate::risk::checked(session, look, sql, window, cx, run),
            None => guard::guarded(&session, &sql, window, cx, run),
        }
    }

    /// A list to choose a cell's value from.
    fn pick_value(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.table.read(cx).delegate();
        let (Some(s), true, Some(name)) = (self.structure.clone(), d.can_edit(col) && d.lists.get(col) == Some(&true), d.columns.get(col).map(|c| c.name.clone())) else { return };
        let now = d.rows.get(row).map(|r| r.value(col).display()).unwrap_or_default();
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.choices(&s, &name).await }).await;
            let _ = this.update_in(cx, |_, window, cx| {
                let choices = match r {
                    Ok(c) if c.is_empty() => return prompt::info("No list", "This column has no list of values.", window, cx),
                    Ok(c) => c,
                    Err(e) => return prompt::error("Could not read the values", &format!("{e:#}"), window, cx),
                };
                let items = choices
                    .iter()
                    .map(|c| {
                        let value = c.value.display();
                        crate::picker::PickerItem {
                            icon: if value == now { IconName::Check } else { IconName::Circle },
                            label: if c.about.is_empty() { value } else { format!("{value}  {}", c.about) },
                            detail: String::new(),
                        }
                    })
                    .collect();
                let this = cx.entity().downgrade();
                let title = if choices.len() as u32 >= quarry_core::choices::MOST { "Pick a value (the first 1000)" } else { "Pick a value" };
                crate::picker::open(title, "Search...", items, window, cx, move |i, _, cx| {
                    let value = choices[i].value.clone();
                    let _ = this.update(cx, |v, cx| v.set_cell(Grid::Data, row, col, value, cx));
                });
            });
        })
        .detach();
    }

    fn open_reference(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        let Some(s) = &self.structure else { return };
        let d = self.table.read(cx).delegate();
        let Some(name) = d.columns.get(col).map(|c| c.name.clone()) else { return };
        let Some(fk) = s.foreign_keys.iter().find(|f| f.columns.contains(&name)) else { return };
        let pos = fk.columns.iter().position(|c| *c == name).unwrap_or(0);
        let value = d.rows.get(row).map(|r| r.value(col).display()).unwrap_or_default();
        let target = Item {
            table: TableRef::new(fk.ref_schema.as_deref().or(self.item.table.schema.as_deref()), &fk.ref_table),
            kind: ItemKind::Table,
            comment: None,
        };
        let filter = Filter { column: fk.ref_columns[pos].clone(), op: FilterOp::Eq, value, enabled: true };
        cx.emit(DataViewEvent::OpenTable(target, vec![filter]));
    }

    pub fn show_ddl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, item) = (self.session.clone(), self.item.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.ddl(&item).await }).await;
            let _ = this.update_in(cx, |_, window, cx| match r {
                Ok(ddl) => cx.emit(DataViewEvent::OpenSql(ddl)),
                Err(e) => prompt::error("Could not load DDL", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        cx.notify();
    }

    pub fn export(&mut self, format: quarry_core::export::ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let mut req = self.browse_request(cx);
        req.limit = u32::MAX;
        req.offset = 0;
        let (session, t) = (self.session.clone(), self.table_ref());
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some(&format!("{}.{}", self.item.name(), format.extension())));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let r = db(async move {
                let result = session.browse(&req).await?;
                quarry_core::export::write(&result, format, session.dialect(), &t, &path)?;
                Ok(result.rows.len())
            })
            .await;
            let _ = cx.update(|window, cx| match r {
                Ok(n) => prompt::info("Export finished", &format!("Exported {}.", quarry_core::chart::count(n as u64, "row")), window, cx),
                Err(e) => prompt::error("Export failed", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    /// Copies the rows that the filters let through into the workbench.
    fn to_workbench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut req = self.browse_request(cx);
        (req.limit, req.offset) = (quarry_core::workbench::MOST as u32 + 1, 0);
        let filtered = if req.filters.is_empty() { "" } else { ", filtered" };
        let (session, what) = (self.session.clone(), format!("{}{filtered}", self.table_ref().qualified()));
        let of = session.clone();
        crate::workbench::add(session, self.item.name(), what, async move { of.browse(&req).await }, window, cx);
    }

    // ---- rendering -------------------------------------------------------

    fn column_choices(&self, cx: &App) -> Vec<String> {
        let mut cols = vec![ANY_COLUMN.to_string()];
        match &self.structure {
            Some(s) => cols.extend(s.columns.iter().map(|c| c.name.clone())),
            None => cols.extend(self.table.read(cx).delegate().column_names()),
        }
        // Redis keys have nothing to filter with; MongoDB takes a query document.
        if self.session.kind() != quarry_core::DriverKind::Redis {
            cols.push(RAW_SQL.to_string());
        }
        cols
    }

    fn render_filters(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let columns = self.column_choices(cx);
        let ops = operators(self.session.kind());
        let kind = self.session.kind();
        let this = cx.entity().downgrade();
        let rows = self.filters.iter().enumerate().map(|(i, f)| {
            let (t1, t2, t3, t4, t5) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
            let cols = columns.clone();
            let ops = ops.clone();
            h_flex()
                .h(px(24.))
                .gap(px(8.))
                .child(Checkbox::new(("f-on", i)).checked(f.enabled).on_click(move |on, _, cx| {
                    let _ = t1.update(cx, |v, cx| {
                        v.filters[i].enabled = *on;
                        cx.notify();
                    });
                }))
                .child(
                    Button::new(("f-col", i))
                        .label(column_label(&f.column, kind))
                        .xsmall()
                        .outline()
                        .dropdown_caret(true)
                        .w(px(130.))
                        .dropdown_menu(move |menu, _, _| {
                            cols.iter().fold(menu.max_h(px(360.)).scrollable(true), |m, c| {
                                let (t, c) = (t2.clone(), c.clone());
                                m.item(PopupMenuItem::new(column_label(&c, kind)).on_click(move |_, _, cx| {
                                    let _ = t.update(cx, |v, cx| {
                                        v.filters[i].column = c.clone();
                                        cx.notify();
                                    });
                                }))
                            })
                        }),
                )
                .when(f.column != RAW_SQL, |row| {
                    row.child(
                        Button::new(("f-op", i))
                            .label(f.op.label())
                            .xsmall()
                            .outline()
                            .dropdown_caret(true)
                            .w(px(130.))
                            .dropdown_menu(move |menu, _, _| {
                                ops.iter().fold(menu.max_h(px(400.)).scrollable(true), |m, op| {
                                    let (t, op) = (t3.clone(), *op);
                                    m.item(PopupMenuItem::new(op.label()).on_click(move |_, window, cx| {
                                        let _ = t.update(cx, |v, cx| {
                                            v.filters[i].op = op;
                                            v.filters[i].value.update(cx, |s, cx| s.set_placeholder(op.placeholder(), window, cx));
                                            cx.notify();
                                        });
                                    }))
                                })
                            }),
                    )
                })
                .child(div().flex_1().child(Input::new(&f.value).xsmall()))
                .child(footer_button(("f-apply", i), cx).min_w(px(55.)).child("Apply").on_click(move |_, window, cx| {
                    let _ = t4.update(cx, |v, cx| {
                        v.go(window, cx, move |v, _, _| {
                            for (j, f) in v.filters.iter_mut().enumerate() {
                                f.enabled = j == i;
                            }
                            v.offset = 0;
                        });
                    });
                }))
                .child(footer_button(("f-del", i), cx).w(px(23.)).child(icon(IconName::Minus, 10., p.icon)).on_click(move |_, window, cx| {
                    let _ = t5.update(cx, |v, cx| {
                        v.go(window, cx, move |v, _, _| {
                            v.filters.remove(i);
                            if v.filters.is_empty() {
                                v.show_filters = false;
                            }
                        });
                    });
                }))
                .child(footer_button(("f-add", i), cx).w(px(23.)).child(icon(IconName::Plus, 10., p.icon)).on_click(cx.listener(
                    move |v, _, window, cx| {
                        let f = Filter { column: v.filters[i].column.clone(), op: v.filters[i].op, value: String::new(), enabled: true };
                        v.add_filter(Some(f), window, cx);
                    },
                )))
        });
        v_flex()
            .bg(p.window)
            .surface(&p)
            .px(px(8.))
            .pt(px(8.))
            .pb(px(8.))
            .gap(px(6.))
            .child(v_flex().gap(px(4.)).children(rows))
            .child(
                h_flex()
                    .gap(px(8.))
                    .when(kind != quarry_core::DriverKind::Redis, |d| {
                        d.child(footer_button("f-sql", cx).child(if kind.is_sql() { "SQL" } else { "Query" }).on_click(cx.listener(|v, _, window, cx| {
                            let req = v.browse_request(cx);
                            let columns: Vec<String> = v.column_choices(cx).into_iter().filter(|c| c != ANY_COLUMN && c != RAW_SQL).collect();
                            match v.session.browse_text(&req, &columns) {
                                Ok(text) => cx.emit(DataViewEvent::OpenSql(text)),
                                Err(e) => crate::prompt::error("Cannot open the query", &format!("{e:#}"), window, cx),
                            }
                        })))
                    })
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .text_size(UI_TEXT)
                            .text_color(p.secondary_text)
                            .truncate()
                            .child("Press Enter in a value field to apply all filters"),
                    )
                    .child(footer_button("f-clear", cx).child("Clear filter").on_click(cx.listener(|v, _, window, cx| v.clear_filters(window, cx))))
                    .child(footer_button("f-all", cx).child("Apply All").on_click(cx.listener(|v, _, window, cx| {
                        v.go(window, cx, |v, _, _| v.offset = 0);
                    }))),
            )
    }

    fn render_footer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let this = cx.entity().downgrade();
        // Quick reads need no Stop button.
        let slow = self.busy.filter(|since| since.elapsed().as_millis() > 600);
        let count = if self.busy() && !self.counting {
            "loading rows...".to_string()
        } else {
            let shown = self.table.read(cx).delegate().rows.len() as u64;
            let rows = match self.total {
                Some(t) if self.offset > 0 || t > shown => {
                    let full = |n: u64| quarry_core::chart::full(n as f64);
                    format!("{}-{} of {} rows", full(self.offset + 1), full(self.offset + shown), full(t))
                },
                Some(t) => quarry_core::chart::count(t, "row"),
                None => quarry_core::chart::count(shown, "row"),
            };
            match self.table.read(cx).delegate().summary() {
                Some(s) => format!("{s}  ·  {rows}"),
                None => rows,
            }
        };
        let editable = self.editable();
        let read_only_table = self.session.can_edit(self.item.kind) && self.session.read_only();
        h_flex()
            .h(px(40.))
            .px(px(8.))
            .gap(px(8.))
            .flex_shrink_0()
            .bg(p.window_secondary)
            .surface(&p)
            .border_t_1()
            .border_color(p.separator)
            // MongoDB and Redis show documents first; the grid is the alternative.
            .when(!self.session.kind().is_sql(), |d| {
                d.child(footer_button("dv-json", cx).child(icon(IconName::Braces, 10., p.icon)).child("JSON").on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(DataViewEvent::ShowDocuments);
                })))
            })
            // A Redis key has a value, not a structure. MongoDB shows its
            // sampled fields and indexes there, read-only.
            .when(self.session.kind() != quarry_core::DriverKind::Redis, |d| {
                d.child(segmented("dv-mode", &["Data", "Structure"], (self.mode == Mode::Structure) as usize, 64., cx, move |i, _, cx| {
                    let _ = this.update(cx, |v, cx| v.set_mode(if i == 0 { Mode::Data } else { Mode::Structure }, cx));
                }))
            })
            .when(self.mode == Mode::Data && editable, |d| {
                d.child(
                    footer_button("add-row", cx)
                        .child(icon(IconName::Plus, 10., p.icon))
                        .child("Row")
                        .on_click(cx.listener(|v, _, window, cx| v.add_row_to(Grid::Data, window, cx))),
                )
            })
            .when(self.mode == Mode::Structure && editable && self.session.kind().is_sql(), |d| {
                d.child(
                    footer_button("add-col", cx)
                        .child(icon(IconName::Plus, 10., p.icon))
                        .child("Column")
                        .on_click(cx.listener(|v, _, window, cx| v.add_row_to(Grid::Columns, window, cx))),
                )
                .child(
                    footer_button("add-index", cx)
                        .child(icon(IconName::Plus, 10., p.icon))
                        .child("Index")
                        .on_click(cx.listener(|v, _, window, cx| v.add_row_to(Grid::Indexes, window, cx))),
                )
            })
            .when(self.mode == Mode::Structure, |d| {
                d.child(footer_button("ddl", cx).w(px(80.)).child("DDL").on_click(cx.listener(|v, _, window, cx| v.show_ddl(window, cx))))
            })
            .when(read_only_table, |d| {
                d.child(
                    h_flex()
                        .id("read-only-hint")
                        .gap(px(4.))
                        .text_size(UI_TEXT)
                        .text_color(p.secondary_text)
                        .child(icon(IconName::Eye, 11., p.secondary_text))
                        .child("Read only")
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new("Switch the title bar's toggle to Full access to edit").build(window, cx)
                        }),
                )
            })
            .child(div().flex_1().flex().justify_center().text_size(UI_TEXT).text_color(p.text).when(self.mode == Mode::Data, |d| d.child(count)))
            .when_some(slow, |d, since| {
                d.child(
                    Button::new("dv-stop")
                        .icon(IconName::Square)
                        .label(format!("Stop {}  {}", if self.counting { "counting" } else { "loading" }, crate::widgets::elapsed(since)))
                        .xsmall()
                        .danger()
                        .tooltip(crate::actions::with_key("Stop reading this table", "stop", cx))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DataViewEvent::Stop))),
                )
            })
            .when(self.mode == Mode::Data, |d| {
                d.children(crate::grid::hidden_note(&self.table, cx)).child(Button::new("export").label("Export").xsmall().outline().dropdown_caret(true).dropdown_menu({
                    let this = cx.entity().downgrade();
                    move |menu, _, _| {
                        quarry_core::export::ExportFormat::ALL.iter().fold(menu, |m, f| {
                            let (t, f) = (this.clone(), *f);
                            m.item(PopupMenuItem::new(format!("Export table as {}...", f.label())).on_click(move |_, window, cx| {
                                let _ = t.update(cx, |v, cx| v.export(f, window, cx));
                            }))
                        })
                        .separator()
                        .item(PopupMenuItem::new("Add to the workbench...").on_click({
                            let t = this.clone();
                            move |_, window, cx| _ = t.update(cx, |v, cx| v.to_workbench(window, cx))
                        }))
                    }
                }))
                .child(
                    footer_button("filters", cx)
                        .when(self.show_filters, |b| b.bg(p.segment_selected))
                        .child(icon(IconName::Search, 10., p.icon))
                        .child("Filters")
                        .on_click(cx.listener(|v, _, window, cx| v.toggle_filters(window, cx))),
                )
                .child(
                    h_flex()
                        .child(
                            footer_button("prev", cx)
                                .w(px(32.))
                                .rounded_r(px(0.))
                                .child(icon(IconName::ChevronLeft, 12., p.icon))
                                .on_click(cx.listener(|v, _, window, cx| v.page(-1, window, cx))),
                        )
                        .child(
                            Popover::new("paging")
                                .trigger(Button::new("paging-btn").icon(IconName::Settings).xsmall().outline().tooltip("Page settings"))
                                .child(
                                    v_flex()
                                        .w(px(180.))
                                        .gap(px(8.))
                                        .child(h_flex().gap(px(8.)).child(div().w(px(44.)).text_size(UI_TEXT).child("Limit")).child(Input::new(&self.limit_input).xsmall()))
                                        .child(h_flex().gap(px(8.)).child(div().w(px(44.)).text_size(UI_TEXT).child("Offset")).child(Input::new(&self.offset_input).xsmall()))
                                        .child(Button::new("go").label("Go").xsmall().primary().on_click(cx.listener(|v, _, window, cx| v.apply_paging(window, cx)))),
                                ),
                        )
                        .child(
                            footer_button("next", cx)
                                .w(px(32.))
                                .rounded_l(px(0.))
                                .child(icon(IconName::ChevronRight, 12., p.icon))
                                .on_click(cx.listener(|v, _, window, cx| v.page(1, window, cx))),
                        ),
                )
            })
    }

    fn render_structure(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        // Each grid is as tall as its rows (up to `max_rows`, then it scrolls), so
        // short tables leave no gaps and wide ones are not squeezed into a fixed box.
        const TITLE: f32 = 28.;
        const HEADER: f32 = 30.;
        const ROW: f32 = 27.;
        const SCROLLBAR: f32 = 12.;
        let section = |title: &'static str, empty: &'static str, t: &Option<Entity<TableState<GridDelegate>>>, max_rows: usize| {
            let rows = t.as_ref().map(|t| t.read(cx).delegate().rows.len()).unwrap_or(0);
            let heading = h_flex()
                .h(px(TITLE))
                .px(px(8.))
                .gap(px(6.))
                .text_size(UI_TEXT)
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                .when(rows > 0, |d| d.child(div().text_color(p.secondary_text).child(format!("{rows}"))));
            let body = match t.clone() {
                Some(t) if rows > 0 => div()
                    .h(px(HEADER + rows.min(max_rows) as f32 * ROW + SCROLLBAR))
                    .child(crate::grid::view(&t, cx))
                    .into_any_element(),
                Some(_) => div().px(px(8.)).pb(px(8.)).text_size(UI_TEXT).text_color(p.secondary_text).child(empty).into_any_element(),
                None => div().into_any_element(),
            };
            v_flex().flex_shrink_0().child(heading).child(body)
        };
        v_flex()
            .id("structure")
            .size_full()
            .gap(px(6.))
            .pb(px(12.))
            .overflow_y_scroll()
            .child(section("Columns", "No columns", &self.columns_table, 40))
            .child(section("Indexes", "No indexes", &self.indexes_table, 15))
            .child(section("Foreign Keys", "No foreign keys", &self.fks_table, 15))
    }
}

impl Focusable for DataView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DataView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let body = if !self.item.kind.has_rows() {
            crate::widgets::placeholder("This item has no rows. Use DDL to see its definition.", cx).into_any_element()
        } else if self.mode == Mode::Structure {
            self.render_structure(cx).into_any_element()
        } else if let Some(err) = &self.error {
            div().size_full().p(px(16.)).text_size(UI_TEXT).text_color(p.danger).font_family(p.mono).child(err.clone()).into_any_element()
        } else {
            crate::grid::view(&self.table, cx).into_any_element()
        };
        v_flex()
            .key_context("DataView")
            .on_action(cx.listener(|v, _: &crate::actions::PickValue, window, cx| {
                if let Some((r, c)) = v.table.read(cx).delegate().current().filter(|_| v.mode == Mode::Data) {
                    v.pick_value(r, c, window, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &crate::actions::PasteCells, _, cx| v.paste(if v.mode == Mode::Structure { Grid::Columns } else { Grid::Data }, cx)))
            .track_focus(&self.focus)
            .size_full()
            .bg(p.window)
            .surface(&p)
            .when(self.show_filters && self.mode == Mode::Data, |d| d.child(self.render_filters(cx)).child(crate::widgets::hline(cx)))
            .child(div().flex_1().overflow_hidden().child(body))
            .child(self.render_footer(cx))
    }
}
