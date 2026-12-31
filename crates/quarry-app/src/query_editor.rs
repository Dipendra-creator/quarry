//! SQL editor tab with per-statement result tabs.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, resizable_panel, v_flex, v_resizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::{self, ChartSpec, Tile};
use quarry_core::export::ExportFormat;
use quarry_core::session::{Outcome, StatementOutcome};
use quarry_core::query::QueryResult;
use quarry_core::sqlfiles::SqlFile;
use quarry_core::{DriverKind, Session, TableRef, sql};

use crate::charts::ChartView;
use crate::completion::{Catalog, SqlCompletion};
use crate::data_view::RowSnapshot;
use crate::grid::{GridDelegate, readonly_table};
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::actions::with_key;
use crate::widgets::segmented;
use crate::prompt;
use crate::result_edits::Editing;

pub enum QueryEvent {
    /// Stop what is running.
    Stop,
    Log(String),
    RowSelected(Option<RowSnapshot>),
    Changed,
    /// A prompt for the AI assistant about this editor's query.
    AskAi(String),
}

pub(crate) struct ResultTab {
    pub(crate) outcome: StatementOutcome,
    pub(crate) table: Option<Entity<TableState<GridDelegate>>>,
    pub(crate) editing: Editing,
    /// Made when the chart is first looked at.
    pub(crate) chart: Option<(ChartSpec, Entity<ChartView>)>,
    /// How the statement is run, in place of its rows.
    plan: Option<PlanTab>,
    /// The next run leaves it here, to compare with.
    pub(crate) kept: bool,
    /// The database and schema it was read in; `None` cannot be edited.
    pub(crate) at: Option<String>,
    /// What to say in place of the statement and its result.
    says: Option<String>,
}

pub(crate) struct PlanTab {
    plan: quarry_core::plan::Plan,
    /// The statement as it was asked for.
    of: String,
    /// Steps with their details shown.
    open: std::collections::HashSet<usize>,
}

/// Results that get a tab; a script can have thousands of statements.
const MAX_TABS: usize = 30;

/// Of a long script, the last results that have rows, and the last of all.
/// Also what to say about the rest.
fn the_ones_to_show(all: Vec<StatementOutcome>, took: std::time::Duration) -> (Vec<StatementOutcome>, Option<String>) {
    if all.len() <= MAX_TABS {
        return (all, None);
    }
    let total = all.len();
    let changed: u64 = all.iter().filter_map(|o| if let Outcome::Result(r) = &o.outcome { r.rows_affected } else { None }).sum();
    let failed = matches!(all.last(), Some(StatementOutcome { outcome: Outcome::Error(_), .. }));
    let mut shown: Vec<StatementOutcome> = all
        .into_iter()
        .enumerate()
        .rev()
        .filter(|(i, o)| *i + 1 == total || matches!(&o.outcome, Outcome::Result(r) if r.has_rows()))
        .take(MAX_TABS)
        .map(|(_, o)| o)
        .collect();
    shown.reverse();
    let count = quarry_core::chart::count;
    let mut says = if failed { format!("{} ran, and the next one failed.", count(total as u64 - 1, "statement")) } else { format!("{} ran.", count(total as u64, "statement")) };
    if changed > 0 {
        says += &format!("\n{} changed.", count(changed, "row"));
    }
    says += &format!("\nIt took {}.\n\nThe tabs show the last results with rows, up to {MAX_TABS}. The console lists the statements.", crate::plan_view::time(took.as_secs_f64() * 1000.));
    (shown, Some(says))
}

/// What the result pane shows.
#[derive(Clone, Copy, PartialEq)]
enum Show {
    Data,
    Chart,
    Message,
}

pub struct QueryEditor {
    pub(crate) session: Arc<Session>,
    pub title: String,
    /// Saved-query id when opened from the Queries list.
    pub saved_id: Option<String>,
    /// The databases ticked the last time, and a run on them.
    places: std::collections::HashSet<String>,
    everywhere: Option<Arc<quarry_core::everywhere::Run>>,
    /// The file the SQL is kept in, when it was opened from one.
    pub file: Option<SqlFile>,
    pub editor: Entity<EditorState>,
    /// Tables and columns for autocomplete, from the current schema.
    catalog: std::rc::Rc<std::cell::RefCell<Catalog>>,
    pub(crate) results: Vec<ResultTab>,
    tab_scroll: ScrollHandle,
    pub(crate) active: usize,
    show: Show,
    /// The chart that was last set up here, for the next run.
    chart_spec: Option<ChartSpec>,
    /// What was typed last for each `:name` in the SQL.
    values: HashMap<String, String>,
    /// When the running statements were started.
    running: Option<Instant>,
    pub(crate) limit: Option<u32>,
    pub(crate) focus: FocusHandle,
    /// What is looked for in the result, when that is open.
    find: Option<Entity<InputState>>,
    pub(crate) _subs: Vec<Subscription>,
}

impl EventEmitter<QueryEvent> for QueryEditor {}

const LIMITS: [Option<u32>; 5] = [Some(100), Some(300), Some(1000), Some(5000), None];

impl QueryEditor {
    pub fn new(session: Arc<Session>, title: String, sql: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .folding(true)
                .default_value(sql)
        });
        let subs = vec![cx.subscribe(&editor, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })];
        let catalog = std::rc::Rc::new(std::cell::RefCell::new(Catalog::default()));
        editor.update(cx, |e, _| {
            e.lsp_mut().completion_provider =
                Some(std::rc::Rc::new(SqlCompletion { catalog: catalog.clone(), kind: session.kind() }));
        });
        let limit = AppState::get(cx).settings.query_limit;
        let mut this = Self {
            session,
            title,
            saved_id: None,
            places: Default::default(),
            everywhere: None,
            file: None,
            editor,
            catalog,
            results: vec![],
            tab_scroll: ScrollHandle::new(),
            active: 0,
            show: Show::Data,
            chart_spec: None,
            values: HashMap::new(),
            running: None,
            limit,
            focus: cx.focus_handle(),
            find: None,
            _subs: subs,
        };
        this.reload_catalog(cx);
        this
    }

    /// Reloads autocomplete's tables and columns (after a schema or database switch).
    pub fn reload_catalog(&mut self, cx: &mut Context<Self>) {
        let (s, catalog) = (self.session.clone(), self.catalog.clone());
        catalog.borrow_mut().qualifier = self.qualifier();
        cx.spawn(async move |_, _| {
            let loaded = db(async move {
                let items = s.list_items(None).await?;
                let columns = s.all_columns(None).await.unwrap_or_default();
                let links = s.links(None).await.unwrap_or_default();
                Ok((items, columns, links))
            })
            .await;
            if let Ok((items, columns, links)) = loaded {
                catalog.borrow_mut().set(&items, columns);
                catalog.borrow_mut().links = links;
            }
        })
        .detach();
    }

    /// On SQL Server, the current schema when unqualified names resolve to
    /// another one (there is no per-session default schema to switch).
    fn qualifier(&self) -> Option<String> {
        let schema = self.session.schema()?;
        (self.session.kind() == quarry_core::DriverKind::SqlServer && self.session.unqualified_schema().as_deref() != Some(schema.as_str()))
            .then_some(schema)
    }

    pub fn sql(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    pub fn editor_focus(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }

    /// Selection if any, else the statement under the cursor.
    fn current_sql(&self, cx: &App) -> Option<String> {
        let state = self.editor.read(cx);
        let selected = state.selected_value().to_string();
        if !selected.trim().is_empty() {
            return Some(selected);
        }
        sql::statement_at_for(self.session.kind(), &state.value(), state.cursor()).map(|s| s.text)
    }

    pub fn run_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(script) = self.current_sql(cx) {
            self.run(script, window, cx);
        }
    }

    pub fn show_plan(&mut self, measure: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sql) = self.current_sql(cx).filter(|s| !s.trim().is_empty()) {
            self.with_values(sql, window, cx, move |e, sql, _, cx| e.plan(sql, measure, cx));
        }
    }

    fn plan(&mut self, sql: String, measure: bool, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        self.editor.update(cx, |e, cx| e.dismiss_completion_overlay(cx));
        self.running = Some(Instant::now());
        crate::widgets::tick(cx, |this: &Self| this.running());
        cx.notify();
        let (session, of) = (self.session.clone(), sql.clone());
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let r = db(async move { session.plan(&sql, measure).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                let (outcome, plan) = match r {
                    Ok(plan) => (Outcome::Result(QueryResult { duration_ms: started.elapsed().as_millis() as u64, ..Default::default() }), Some(PlanTab { plan, of: of.clone(), open: Default::default() })),
                    Err(e) => (Outcome::Error(format!("{e:#}")), None),
                };
                this.results.retain(|r| r.kept);
                this.results.push(ResultTab { outcome: StatementOutcome { statement: of.clone(), source: of, outcome, notices: vec![] }, table: None, editing: Editing::Unknown, chart: None, plan, kept: false, at: None, says: None });
                this.active = this.results.len() - 1;
                if this.show != Show::Chart {
                    this.show = Show::Message;
                }
                cx.emit(QueryEvent::RowSelected(None));
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks the assistant to explain, optimize or fix the current query.
    fn ask_ai(&mut self, kind: &str, cx: &mut Context<Self>) {
        let Some(sql) = self.current_sql(cx).filter(|s| !s.trim().is_empty()) else { return };
        let sql = sql.trim();
        let private = AppState::get(cx).toolbox.current_access(&self.session.config).has_private();
        let error = self.results.iter().find_map(|r| match &r.outcome.outcome {
            // A database's message can quote the row it failed on.
            Outcome::Error(_) if private => {
                Some("(message left out, because this connection has private columns)".to_string())
            }
            Outcome::Error(e) => Some(e.clone()),
            _ => None,
        });
        let prompt = match (kind, error) {
            ("explain", _) => format!("Explain what this query does, step by step, and point out any mistakes:
```sql
{sql}
```"),
            ("optimize", _) => format!(
                "Optimize this query. Read its plan with explain_query and the indexes of the tables it uses, then give me a faster version and any indexes worth adding, and say why they help:
```sql
{sql}
```"
            ),
            (_, Some(e)) => format!("This query fails with:
{e}

Find the cause and give me a corrected query:
```sql
{sql}
```"),
            (_, None) => format!("Check this query for mistakes and give me a corrected version if it needs one:
```sql
{sql}
```"),
        };
        cx.emit(QueryEvent::AskAi(prompt));
    }

    pub fn run_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let script = self.sql(cx);
        self.run(script, window, cx);
    }

    fn run(&mut self, script: String, window: &mut Window, cx: &mut Context<Self>) {
        if script.trim().is_empty() || self.running() {
            return;
        }
        // Ctrl+Enter while autocomplete is showing runs the query; close the list.
        self.editor.update(cx, |e, cx| e.dismiss_completion_overlay(cx));
        if self.has_changes(cx) {
            let this = cx.entity().downgrade();
            return prompt::confirm("Changes not saved", "The result has changed rows that are not saved yet. Running a query drops them.", "Drop the changes", window, cx, move |window, cx| {
                let _ = this.update(cx, |e, cx| {
                    e.discard(cx);
                    e.run(script.clone(), window, cx);
                });
            });
        }
        self.with_values(script, window, cx, |this, script, window, cx| this.run_filled(script, window, cx));
    }

    /// Asks for the values of the script's `:name` parameters, if it has any,
    /// and goes on with the script that has them filled in.
    fn with_values(&mut self, script: String, window: &mut Window, cx: &mut Context<Self>, then: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static) {
        let kind = self.session.kind();
        let mut names: Vec<String> = vec![];
        if kind.is_sql() {
            for (_, name) in sql::parameters(kind, &script) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        if names.is_empty() {
            return then(self, script, window, cx);
        }
        let last = names.iter().map(|n| (n.clone(), self.values.get(n).cloned().unwrap_or_default())).collect();
        let this = cx.entity().downgrade();
        let then = std::rc::Rc::new(then);
        prompt::ask_values(last, window, cx, move |values, window, cx| {
            let (this, script, then) = (this.clone(), script.clone(), then.clone());
            // The next question opens once this one has closed.
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let filled = sql::fill_parameters(kind, &script, |n| values.iter().find(|v| v.0 == n).map(|v| v.1.clone()).unwrap_or_default());
                    this.values.extend(values);
                    then(this, filled, window, cx);
                });
            });
        });
    }

    /// Runs the current query on databases that are picked first.
    fn run_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(script) = self.current_sql(cx).filter(|_| !self.running()) else { return };
        if let Err(e) = quarry_core::everywhere::check(self.session.kind(), &script) {
            return prompt::info("Run on several databases", &format!("{e:#}"), window, cx);
        }
        if self.has_changes(cx) {
            return prompt::error("Changes not saved", "Save or discard the changes in the result first.", window, cx);
        }
        self.with_values(script, window, cx, |this, script, window, cx| {
            let me = cx.entity().downgrade();
            crate::everywhere::open(this.session.clone(), this.places.clone(), window, cx, move |places, chosen, window, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.places = chosen;
                    this.ask_everywhere(places, script.clone(), window, cx);
                });
            });
        });
    }

    fn ask_everywhere(&mut self, places: Vec<quarry_core::everywhere::Place>, script: String, window: &mut Window, cx: &mut Context<Self>) {
        let run = Arc::new(quarry_core::everywhere::Run::default());
        self.everywhere = Some(run.clone());
        self.running = Some(Instant::now());
        crate::widgets::tick(cx, |this: &Self| this.running());
        cx.notify();
        let (limit, n) = (self.limit, places.len());
        cx.spawn_in(window, async move |this, cx| {
            let statement = format!("-- on {n} databases\n{}", script.trim());
            let r = db(async move { run.ask(&places, &script, limit).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.everywhere = None;
                let took = this.running.take().map(|t| t.elapsed()).unwrap_or_default();
                let (outcome, failed) = match r {
                    Ok(a) if !a.result.has_rows() && !a.failed.is_empty() => (Outcome::Error(a.failed.iter().map(|(p, e)| format!("{p}: {e}")).collect::<Vec<_>>().join("\n\n")), vec![]),
                    Ok(a) => (Outcome::Result(a.result), a.failed),
                    Err(e) => (Outcome::Error(format!("{e:#}")), vec![]),
                };
                let notices: Vec<String> = failed.iter().map(|(p, e)| format!("{p}: {e}")).collect();
                this.set_results(vec![StatementOutcome { statement, source: String::new(), outcome, notices: notices.clone() }], None, took, window, cx);
                if let Some(tab) = this.results.last_mut() {
                    tab.editing = Editing::No("these rows come from several databases".into());
                    if let Some(t) = &tab.table {
                        t.update(cx, |t, _| t.delegate_mut().origin = None);
                    }
                }
                if !notices.is_empty() {
                    prompt::error(&format!("{} of {n} gave no rows", notices.len()), &notices.join("\n\n"), window, cx);
                }
            });
        })
        .detach();
    }

    /// Stops a run on several databases; false when there is none.
    pub fn stop_everywhere(&self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self.everywhere.clone() else { return false };
        cx.spawn(async move |_, _| {
            let _ = db(async move {
                run.stop().await;
                Ok(())
            })
            .await;
        })
        .detach();
        true
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    fn run_filled(&mut self, script: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        let this = cx.entity().downgrade();
        let session = self.session.clone();
        let limit = self.limit;
        let preview = script.clone();
        crate::risk::checked(self.session.clone(), preview.clone(), preview, window, cx, move |window, cx| {
            let (session, script) = (session.clone(), script.clone());
            let _ = this.update(cx, |this, cx| {
                this.running = Some(Instant::now());
                crate::widgets::tick(cx, |this: &Self| this.running());
                cx.notify();
                cx.spawn_in(window, async move |this, cx| {
                    let (outcomes, at) = db(async move {
                        let outcomes = session.run_script(&script, limit).await;
                        let rows = session.kind().is_relational() && outcomes.iter().any(|o| matches!(&o.outcome, Outcome::Result(r) if r.has_rows()));
                        let at = if rows { session.standing().await.ok() } else { None };
                        Ok((outcomes, at))
                    })
                    .await
                    .unwrap_or_default();
                    let _ = this.update_in(cx, |this, window, cx| {
                        let took = this.running.take().map(|t| t.elapsed()).unwrap_or_default();
                        this.set_results(outcomes, at, took, window, cx);
                    });
                })
                .detach();
            });
        });
    }

    fn set_results(&mut self, outcomes: Vec<StatementOutcome>, at: Option<String>, took: std::time::Duration, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.session.kind();
        for o in &outcomes {
            cx.emit(QueryEvent::Log(o.statement.clone()));
        }
        let (outcomes, summary) = the_ones_to_show(outcomes, took);
        self.results.retain(|r| r.kept);
        let kept = self.results.len();
        let new: Vec<ResultTab> = outcomes
            .into_iter()
            .map(|o| {
                let table = match &o.outcome {
                    Outcome::Result(r) if r.has_rows() => {
                        let t = readonly_table(r.columns.clone(), r.rows.clone(), window, cx);
                        let editor = cx.entity().downgrade();
                        t.update(cx, |t, _| {
                            let table = quarry_core::risk::table_of(kind, &o.source).unwrap_or_else(|| TableRef::new(None, "table_name"));
                            let d = t.delegate_mut();
                            d.origin = Some(crate::grid::Origin { kind, table, key: vec![] });
                            d.on_command = Some(std::rc::Rc::new(move |cmd, window, cx| _ = editor.update(cx, |e, cx| e.command(cmd, window, cx))));
                        });
                        self._subs.push(cx.subscribe_in(&t, window, |this: &mut Self, t, ev: &TableEvent, window, cx| {
                            crate::grid::follow(t, ev, window, cx);
                            match ev {
                                TableEvent::SelectCell(row, _) | TableEvent::SelectRow(row) => {
                                    let snap = this.snapshot(*row, cx);
                                    cx.emit(QueryEvent::RowSelected(snap));
                                }
                                TableEvent::DoubleClickedCell(row, col) => {
                                    if let Some(col) = t.read(cx).delegate().at(*col) {
                                        this.edit_cell(*row, col, window, cx);
                                    }
                                }
                                TableEvent::ColumnWidthsChanged(widths) => {
                                    let scale = crate::theme::text_scale(cx);
                                    let widths: Vec<Pixels> = widths.iter().map(|w| *w / scale).collect();
                                    t.update(cx, |t, _| t.delegate_mut().keep_widths(&widths));
                                }
                                TableEvent::ClearSelection => cx.emit(QueryEvent::RowSelected(None)),
                                _ => {}
                            }
                        }));
                        Some(t)
                    }
                    _ => None,
                };
                ResultTab { outcome: o, table, editing: Editing::Unknown, chart: None, plan: None, kept: false, at: at.clone(), says: None }
            })
            .collect();
        self.results.extend(new);
        if let Some(says) = summary {
            let outcome = Outcome::Result(QueryResult::default());
            let about = StatementOutcome { statement: "All statements".into(), source: String::new(), outcome, notices: vec![] };
            self.results.insert(kept, ResultTab { outcome: about, table: None, editing: Editing::Unknown, chart: None, plan: None, kept: false, at: at.clone(), says: Some(says) });
        }
        // Show the last statement's result, or the error that stopped the run.
        self.active = self.results.len().saturating_sub(1);
        self.tab_scroll.scroll_to_item(self.active);
        // A chart stays in view while its query is changed and run again.
        let has_table = self.results.last().is_some_and(|r| r.table.is_some());
        self.show = match self.show {
            _ if !has_table => Show::Message,
            Show::Message => Show::Data,
            show => show,
        };
        self.make_chart(cx);
        self.look_for_origins(cx);
        self.find_again(cx);
        cx.emit(QueryEvent::Changed);
        cx.emit(QueryEvent::RowSelected(None));
        cx.notify();
    }

    /// A row of the result in view, for the pane at the right.
    pub(crate) fn snapshot(&self, row: usize, cx: &App) -> Option<RowSnapshot> {
        let tab = self.results.get(self.active)?;
        let table = tab.table.as_ref()?;
        let d = table.read(cx).delegate();
        let r = d.rows.get(row)?;
        let readonly = if d.editable { d.readonly_cols.clone() } else { (0..d.columns.len()).collect() };
        Some(RowSnapshot { grid: table.entity_id(), row, columns: d.columns.clone(), values: r.current(), editable: d.editable && r.state != crate::grid::RowState::Deleted, readonly, of: None })
    }

    /// Opens the field that looks for a text in the result, or goes to it.
    pub fn show_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.find.clone().unwrap_or_else(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in the result"));
            self._subs.push(cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.find_again(cx),
                InputEvent::PressEnter { .. } => this.next_found(window.modifiers().shift, cx),
                _ => {}
            }));
            input
        });
        let focus = input.read(cx).focus_handle(cx);
        self.find = Some(input);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.find_again(cx);
        window.focus(&self.focus, cx);
    }

    fn find_again(&mut self, cx: &mut Context<Self>) {
        let text = self.find.as_ref().map(|f| f.read(cx).value().to_string()).unwrap_or_default();
        for t in self.results.iter().filter_map(|r| r.table.clone()) {
            t.update(cx, |t, cx| {
                t.delegate_mut().set_find(&text);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn next_found(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(t) = self.results.get(self.active).and_then(|r| r.table.clone()) {
            crate::grid::go_to_found(&t, back, cx);
        }
    }

    fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let input = self.find.as_ref()?;
        let p = cx.palette().clone();
        let found = self.results.get(self.active).and_then(|r| r.table.as_ref()).map(|t| t.read(cx).delegate().found.len()).unwrap_or(0);
        let says = if input.read(cx).value().trim().is_empty() { String::new() } else { quarry_core::chart::count(found as u64, "cell") };
        Some(
            h_flex()
                .h(px(34.))
                .px(px(8.))
                .gap(px(8.))
                .flex_shrink_0()
                .border_b_1()
                .border_color(p.separator)
                .child(div().w(px(240.)).child(Input::new(input).prefix(crate::widgets::search_icon(cx)).xsmall()))
                .child(div().flex_1().text_size(UI_TEXT).text_color(p.secondary_text).child(says))
                .child(Button::new("find-back").icon(IconName::ChevronUp).xsmall().ghost().disabled(found == 0).tooltip("The one before").on_click(cx.listener(|e, _, _, cx| e.next_found(true, cx))))
                .child(Button::new("find-next").icon(IconName::ChevronDown).xsmall().ghost().disabled(found == 0).tooltip("The next one").on_click(cx.listener(|e, _, _, cx| e.next_found(false, cx))))
                .child(Button::new("find-close").icon(IconName::X).xsmall().ghost().on_click(cx.listener(|e, _, window, cx| e.close_find(window, cx)))),
        )
    }

    /// Makes the active result's chart, if it is looked at and not made yet.
    pub(crate) fn make_chart(&mut self, cx: &mut Context<Self>) {
        if self.show != Show::Chart {
            return;
        }
        // The last choice is kept while the result still has its columns.
        let before = self.chart_spec.clone();
        let Some(tab) = self.results.get_mut(self.active) else { return };
        let Outcome::Result(r) = &tab.outcome.outcome else { return };
        // Only a statement that Quarry gave a limit.
        let limit = self.limit.filter(|_| tab.outcome.statement != tab.outcome.source);
        if tab.chart.is_none() && r.has_rows() {
            let fits = |s: &ChartSpec| s.label.iter().chain(&s.values).chain(&s.split).all(|c| r.column_index(c).is_some());
            if let Some(spec) = before.filter(fits).or_else(|| chart::suggest(r)) {
                let view = cx.new(|_| ChartView::new(r, &spec, limit));
                tab.chart = Some((spec, view));
            }
        }
    }

    fn set_chart(&mut self, spec: ChartSpec, cx: &mut Context<Self>) {
        let Some(tab) = self.results.get_mut(self.active) else { return };
        let Outcome::Result(r) = &tab.outcome.outcome else { return };
        // Only a statement that Quarry gave a limit.
        let limit = self.limit.filter(|_| tab.outcome.statement != tab.outcome.source);
        let view = cx.new(|_| ChartView::new(r, &spec, limit));
        self.chart_spec = Some(spec.clone());
        tab.chart = Some((spec, view));
        cx.notify();
    }

    fn render_chart(&self, tab: &ResultTab, cx: &mut Context<Self>) -> AnyElement {
        let (Some((spec, view)), Outcome::Result(r)) = (&tab.chart, &tab.outcome.outcome) else {
            return crate::widgets::placeholder("There is nothing to draw in this result.", cx).into_any_element();
        };
        let columns: Vec<String> = r.columns.iter().map(|c| c.name.clone()).collect();
        let this = cx.entity().downgrade();
        let tile = Tile {
            connection_id: self.session.config.id.clone(),
            database: self.session.database(),
            schema: self.session.schema(),
            sql: tab.outcome.source.clone(),
            spec: spec.clone(),
            ..Default::default()
        };
        let kind = self.session.kind();
        v_flex()
            .size_full()
            .p(px(10.))
            .gap(px(8.))
            .child(
                h_flex()
                    .items_start()
                    .gap(px(12.))
                    .child(crate::charts::setup(spec, &columns, &chart::numeric_columns(r), cx, move |spec, _, cx| {
                        let _ = this.update(cx, |e, cx| e.set_chart(spec, cx));
                    }).flex_1().min_w(px(0.)))
                    .child(Button::new("q-pin").label("Add to dashboard...").xsmall().outline().on_click(move |_, window, cx| crate::dashboards::add(kind, tile.clone(), window, cx))),
            )
            .child(div().flex_1().min_h(px(0.)).child(view.clone()))
            .into_any_element()
    }

    pub fn beautify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let formatted = sql::format_sql(&self.sql(cx));
        self.editor.update(cx, |e, cx| e.set_value(formatted, window, cx));
    }

    pub fn uglify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let min = sql::minify_sql(&self.sql(cx));
        self.editor.update(cx, |e, cx| e.set_value(min, window, cx));
    }

    /// Whether the file does not have what the editor has.
    pub fn file_differs(&self, cx: &App) -> bool {
        self.file.as_ref().is_some_and(|f| f.text != self.sql(cx))
    }

    /// Takes over what another program wrote into the file, unless there is
    /// something here that is not saved.
    pub fn follow_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = self.file.as_ref().filter(|_| !self.file_differs(cx)).and_then(|f| f.changed()) else { return };
        let text = now.text.clone();
        self.file = Some(now);
        self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
    }

    /// Writes the file. Asks first when someone else changed it since.
    fn write_file(&mut self, sure: bool, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.sql(cx);
        let Some(file) = &mut self.file else { return };
        if !sure && file.changed().is_some_and(|now| now.text != sql) {
            let (this, name) = (cx.entity().downgrade(), file.name());
            let says = format!("Another program changed {name} since it was opened here. Saving puts your text in its place.");
            return prompt::confirm("The file has changed", &says, "Save mine", window, cx, move |window, cx| {
                let _ = this.update(cx, |e, cx| e.write_file(true, window, cx));
            });
        }
        if let Err(e) = file.save(&sql) {
            prompt::error("Could not save file", &format!("{e:#}"), window, cx);
        }
        cx.emit(QueryEvent::Changed);
        cx.notify();
    }

    pub fn save_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file.is_some() {
            return self.write_file(false, window, cx);
        }
        let sql = self.sql(cx);
        let conn = self.session.config.id.clone();
        let existing = self.saved_id.clone();
        let this = cx.entity().downgrade();
        let default = self.title.clone();
        prompt::ask("Save query", "Name", &default, false, window, cx, move |name, _, cx| {
            let name = if name.trim().is_empty() { "Untitled".to_string() } else { name.trim().to_string() };
            let id = existing.clone().unwrap_or_else(|| quarry_core::ConnectionConfig::default().id);
            let q = quarry_core::store::SavedQuery { id: id.clone(), connection_id: conn.clone(), name: name.clone(), sql: sql.clone() };
            cx.update_global::<AppState, _>(|s, _| {
                let _ = s.saved.upsert(q);
            });
            let _ = this.update(cx, |e, cx| {
                e.saved_id = Some(id);
                e.title = name;
                cx.emit(QueryEvent::Changed);
            });
        });
    }

    pub fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.sql(cx);
        let name = format!("{}.sql", self.title.trim_end_matches(".sql"));
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let mut file = SqlFile::new(&path);
            let r = file.save(&sql);
            let _ = this.update_in(cx, |e, window, cx| match r {
                Ok(()) => {
                    e.title = file.name();
                    e.file = Some(file);
                    cx.emit(QueryEvent::Changed);
                }
                Err(err) => prompt::error("Could not save file", &format!("{err:#}"), window, cx),
            });
        })
        .detach();
    }

    fn export(&mut self, format: ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ResultTab { outcome: StatementOutcome { outcome: Outcome::Result(r), .. }, .. }) = self.results.get(self.active) else {
            return;
        };
        let (r, dialect) = (r.clone(), self.session.dialect());
        let dir = crate::backup::home();
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("result.{}", format.extension())));
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let r = quarry_core::export::write(&r, format, dialect, &TableRef::new(None, "exported"), &path);
                let _ = cx.update(|window, cx| {
                    if let Err(e) = r {
                        prompt::error("Export failed", &e.to_string(), window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Copies the result into the workbench: all of it, where Quarry had
    /// put a limit on the query.
    fn to_workbench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ResultTab { outcome, .. }) = self.results.get(self.active) else { return };
        let Outcome::Result(r) = &outcome.outcome else { return };
        let (session, sql, here) = (self.session.clone(), outcome.source.clone(), r.clone());
        let again = outcome.statement != outcome.source;
        let name = quarry_core::risk::table_of(session.kind(), &sql).map_or_else(|| "result".to_string(), |t| t.name);
        let (of, statement) = (session.clone(), sql.clone());
        let rows = async move {
            match again {
                true => of.read(&statement, Some(quarry_core::workbench::MOST as u32 + 1)).await,
                false => Ok(here),
            }
        };
        crate::workbench::add(session, &name, sql.split_whitespace().collect::<Vec<_>>().join(" "), rows, window, cx);
    }

    fn render_toolbar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let state = self.editor.read(cx);
        let pos = state.cursor_position();
        let limit_label = match self.limit {
            Some(n) => format!("Limit {n}"),
            None => "No limit".to_string(),
        };
        let this = cx.entity().downgrade();
        h_flex()
            .h(px(40.))
            .px(px(8.))
            .gap(px(8.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.separator)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .font_family(p.mono)
                    .text_size(px(11.))
                    .text_color(p.secondary_text)
                    .child(format!("Line {}, Column {}", pos.line + 1, pos.character + 1)),
            )
            .when_some(self.qualifier().zip(self.session.unqualified_schema()), |d, (schema, home)| {
                d.child(
                    div()
                        .id("schema-hint")
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(p.secondary_text)
                        .child(format!("Unqualified names use {home}"))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(format!(
                                "SQL Server has no per-session default schema: unqualified names resolve to your login's default schema ({home}). Write {schema}.table, or pick tables from autocomplete, which adds the schema."
                            ))
                            .build(window, cx)
                        }),
                )
            })
            .child(Button::new("q-ai").icon(IconName::Sparkles).label("Ask AI").xsmall().outline().dropdown_caret(true).dropdown_menu({
                let this = this.clone();
                move |menu, _, _| {
                    [("Explain this query", "explain"), ("Optimize this query", "optimize"), ("Fix this query", "fix")].into_iter().fold(menu, |m, (label, kind)| {
                        let t = this.clone();
                        m.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let _ = t.update(cx, |e, cx| e.ask_ai(kind, cx));
                        }))
                    })
                }
            }))
            .child(Button::new("q-save").label("Save").xsmall().outline().dropdown_caret(true).dropdown_menu({
                let this = this.clone();
                let label = self.file.as_ref().map_or("Save to Queries list".to_string(), |f| format!("Save {}", f.name()));
                move |menu, _, cx| {
                    let (a, b) = (this.clone(), this.clone());
                    menu.item(PopupMenuItem::new(with_key(&label, "commit", cx)).on_click(move |_, window, cx| {
                        let _ = a.update(cx, |e, cx| e.save_query(window, cx));
                    }))
                    .item(PopupMenuItem::new(with_key("Save as .sql file...", "save_file", cx)).on_click(move |_, window, cx| {
                        let _ = b.update(cx, |e, cx| e.save_file(window, cx));
                    }))
                }
            }))
            .child(
                Button::new("q-limit").label(limit_label).xsmall().outline().dropdown_caret(true).dropdown_menu({
                    let this = this.clone();
                    move |menu, _, _| {
                        LIMITS.iter().fold(menu, |m, l| {
                            let (t, l) = (this.clone(), *l);
                            m.item(PopupMenuItem::new(l.map(|n| format!("Limit {n}")).unwrap_or("No limit".into())).on_click(move |_, _, cx| {
                                cx.update_global::<AppState, _>(|s, _| {
                                    s.settings.query_limit = l;
                                    s.settings.save();
                                });
                                let _ = t.update(cx, |e, cx| {
                                    e.limit = l;
                                    cx.notify();
                                });
                            }))
                        })
                    }
                }),
            )
            // The formatter speaks SQL only.
            .when(self.session.kind().is_sql(), |d| d.child(
                h_flex()
                    .child(
                        Button::new("q-beautify")
                            .label("Beautify")
                            .xsmall()
                            .outline()
                            .tooltip("Pretty the queries")
                            .on_click(cx.listener(|e, _, window, cx| e.beautify(window, cx))),
                    )
                    .child(Button::new("q-beautify-menu").icon(IconName::ChevronDown).xsmall().outline().dropdown_menu({
                        let this = this.clone();
                        move |menu, _, _| {
                            let (a, b) = (this.clone(), this.clone());
                            menu.item(PopupMenuItem::new("Beautify").on_click(move |_, window, cx| {
                                let _ = a.update(cx, |e, cx| e.beautify(window, cx));
                            }))
                            .item(PopupMenuItem::new("Uglify").on_click(move |_, window, cx| {
                                let _ = b.update(cx, |e, cx| e.uglify(window, cx));
                            }))
                        }
                    })),
            ))
            .when(self.session.manual_commit(), |d| {
                d.child(
                    div()
                        .id("q-manual")
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(p.warning)
                        .child("Commit by hand")
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new("Changes stay in an open transaction until you commit them. The lock in the title bar switches this.").build(window, cx)
                        }),
                )
            })
            .when_some(self.running, |d, since| {
                d.child(
                    Button::new("q-stop")
                        .icon(IconName::Square)
                        .label(format!("Stop  {}", crate::widgets::elapsed(since)))
                        .xsmall()
                        .danger()
                        .tooltip(with_key("Stop the running query", "stop", cx))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(QueryEvent::Stop))),
                )
            })
            .when(!self.running(), |d| d.child(
                h_flex()
                    .child(
                        Button::new("q-run")
                            .label("Run Current")
                            .xsmall()
                            .primary()
                            .tooltip(with_key("Run the current query", "run_current", cx))
                            .on_click(cx.listener(|e, _, window, cx| e.run_current(window, cx))),
                    )
                    .child(Button::new("q-run-menu").icon(IconName::ChevronDown).xsmall().primary().dropdown_menu({
                        let sql_kind = self.session.kind().is_sql();
                        let this = this.clone();
                        move |menu, _, cx| {
                            let (a, b, c, d, f, g) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
                            menu.item(PopupMenuItem::new(with_key("Run Current", "run_current", cx)).on_click(move |_, window, cx| {
                                let _ = a.update(cx, |e, cx| e.run_current(window, cx));
                            }))
                            .item(PopupMenuItem::new(with_key("Run All", "run_all", cx)).on_click(move |_, window, cx| {
                                let _ = b.update(cx, |e, cx| e.run_all(window, cx));
                            }))
                            .when(sql_kind, |m| m.item(PopupMenuItem::new("Run on Several Databases...").on_click(move |_, window, cx| {
                                let _ = g.update(cx, |e, cx| e.run_everywhere(window, cx));
                            })))
                            .separator()
                            .item(PopupMenuItem::new(with_key("Show Plan", "show_plan", cx)).on_click(move |_, window, cx| {
                                let _ = d.update(cx, |e, cx| e.show_plan(false, window, cx));
                            }))
                            .item(PopupMenuItem::new("Run and Measure Plan").on_click(move |_, window, cx| {
                                let _ = f.update(cx, |e, cx| e.show_plan(true, window, cx));
                            }))
                            .item(PopupMenuItem::new("Check what it would do").on_click(move |_, window, cx| {
                                let _ = c.update(cx, |e, cx| {
                                    if let Some(sql) = e.current_sql(cx) {
                                        e.with_values(sql, window, cx, |e, sql, window, cx| crate::risk::check(e.session.clone(), sql, window, cx));
                                    }
                                });
                            }))
                        }
                    }))
                    .tinted(&p)
                    .framed(&p, false),
            ))
    }

    fn render_plan(&self, t: &PlanTab, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette().clone();
        let this = cx.entity().downgrade();
        let steps = crate::plan_view::view(&t.plan, &t.open, cx, move |i, _, cx| {
            let _ = this.update(cx, |e, cx| {
                if let Some(t) = e.results.get_mut(e.active).and_then(|r| r.plan.as_mut()) {
                    if !t.open.remove(&i) {
                        t.open.insert(i);
                    }
                }
                cx.notify();
            });
        });
        let measured = t.plan.measured;
        let says = match t.plan.ms {
            Some(ms) if measured => format!("It ran in {}", crate::plan_view::time(ms)),
            _ if measured => "It ran, and the rows were counted".into(),
            _ => "The server's estimate. The statement did not run.".to_string(),
        };
        let can_measure = !measured && !matches!(self.session.kind(), DriverKind::Sqlite | DriverKind::ClickHouse) && sql::is_read_only_for(self.session.kind(), &t.of);
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .child(div().flex_1().min_h(px(0.)).child(steps))
            .child(
                h_flex()
                    .h(px(40.))
                    .px(px(8.))
                    .gap(px(8.))
                    .flex_shrink_0()
                    .bg(p.window_secondary)
                    .surface(&p)
                    .border_t_1()
                    .border_color(p.separator)
                    .child(div().text_size(UI_TEXT).text_color(p.secondary_text).child(says))
                    .child(div().flex_1())
                    .child(Button::new("plan-copy").label("Copy as Text").xsmall().on_click(cx.listener(|e, _, _, cx| {
                        if let Some(t) = e.results.get(e.active).and_then(|r| r.plan.as_ref()) {
                            cx.write_to_clipboard(ClipboardItem::new_string(t.plan.text()));
                        }
                    })))
                    .when(can_measure, |d| {
                        d.child(Button::new("plan-measure").label("Run and Measure").xsmall().tooltip("Runs the statement and counts what each step really does").on_click(cx.listener(|e, _, _, cx| {
                            if let Some(of) = e.results.get(e.active).and_then(|r| r.plan.as_ref()).map(|t| t.of.clone()) {
                                e.plan(of, true, cx);
                            }
                        })))
                    }),
            )
    }

    /// Whether the next run leaves this result where it is.
    fn keep(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.results.get_mut(i) {
            r.kept = !r.kept;
            cx.notify();
        }
    }

    fn close_result(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let changed = |r: &ResultTab| r.table.as_ref().is_some_and(|t| t.read(cx).delegate().has_changes());
        if self.results.get(i).is_none_or(changed) {
            return prompt::error("Changes not saved", "Save or discard the changes in this result first.", window, cx);
        }
        self.results.remove(i);
        if self.active > i || self.active == self.results.len() {
            self.active = self.active.saturating_sub(1);
        }
        if self.results.get(self.active).is_some_and(|r| r.table.is_none()) {
            self.show = Show::Message;
        }
        cx.emit(QueryEvent::RowSelected(None));
        cx.notify();
    }

    fn render_results(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        if self.results.is_empty() {
            return v_flex()
                .size_full()
                .child(crate::widgets::placeholder("Run a query to see its results here.", cx))
                .into_any_element();
        }
        let tabs = h_flex()
            .h(px(30.))
            .px(px(2.))
            .gap(px(2.))
            .flex_shrink_0()
            .bg(p.tab)
            .surface(&p)
            .border_b_1()
            .border_color(p.separator)
            .id("result-tabs")
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .children(self.results.iter().enumerate().map(|(i, r)| {
                let failed = matches!(r.outcome.outcome, Outcome::Error(_));
                let label = sql::short(&r.outcome.statement, 40);
                div()
                    .id(("result-tab", i))
                    .h(px(26.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .rounded(px(14.))
                    .max_w(px(220.))
                    .flex_shrink_0()
                    .text_size(UI_TEXT)
                    .text_color(if failed { p.danger } else { p.text })
                    .when(i == self.active, |d| d.bg(p.tab_selected).active_tab(&p))
                    .hover(|s| s.bg(p.tab_selected))
                    .gap(px(5.))
                    .when(r.kept, |d| d.child(crate::widgets::icon(IconName::Pin, 11., p.secondary_text)))
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(move |e, _, _, cx| {
                        e.active = i;
                        e.show = match e.show {
                            _ if e.results[i].table.is_none() => Show::Message,
                            Show::Message => Show::Data,
                            show => show,
                        };
                        e.make_chart(cx);
                        e.look_for_origins(cx);
                        // The pane at the right shows a row of the result that was in view.
                        cx.emit(QueryEvent::RowSelected(None));
                        cx.notify();
                    }))
                    .context_menu({
                        let (this, kept, more) = (cx.entity().downgrade(), r.kept, self.results.len() > 1);
                        move |menu, _, _| {
                            let (a, b) = (this.clone(), this.clone());
                            menu.item(PopupMenuItem::new(if kept { "Do not keep" } else { "Keep this result" }).on_click(move |_, _, cx| {
                                let _ = a.update(cx, |e, cx| e.keep(i, cx));
                            }))
                            .when(more, |m| m.item(PopupMenuItem::new("Close").on_click(move |_, window, cx| _ = b.update(cx, |e, cx| e.close_result(i, window, cx)))))
                        }
                    })
            }));
        let current = &self.results[self.active.min(self.results.len() - 1)];
        if let Some(plan) = &current.plan {
            let view = self.render_plan(plan, cx).into_any_element();
            return v_flex().size_full().child(tabs).child(view).into_any_element();
        }
        let (status, count, message) = match &current.outcome.outcome {
            _ if current.says.is_some() => (String::new(), String::new(), current.says.clone().unwrap_or_default()),
            Outcome::Result(r) => (format!("{} ms", r.duration_ms), r.summary(), format!("{}\n\n{}", current.outcome.statement, r.summary())),
            Outcome::Error(e) => ("Error".to_string(), String::new(), format!("{}\n\n{e}", current.outcome.statement)),
        };
        let notices = &current.outcome.notices;
        let message = if notices.is_empty() { message } else { format!("{message}\n\n{}", notices.join("\n")) };
        let message_label = if notices.is_empty() { "Message".to_string() } else { format!("Message · {}", notices.len()) };
        let body = match (&current.table, self.show) {
            (Some(_), Show::Chart) => self.render_chart(current, cx),
            (Some(t), Show::Data) => crate::grid::view(t, cx).into_any_element(),
            _ => div()
                .id("message")
                .size_full()
                .p(px(8.))
                .overflow_y_scroll()
                .font_family(p.mono)
                .text_size(UI_TEXT)
                .text_color(if matches!(current.outcome.outcome, Outcome::Error(_)) { p.danger } else { p.text })
                .child(message)
                .into_any_element(),
        };
        let count = match current.table.as_ref().and_then(|t| t.read(cx).delegate().summary()) {
            Some(s) => format!("{s}  ·  {count}"),
            None => count,
        };
        let this = cx.entity().downgrade();
        let has_table = current.table.is_some();
        let why = match &current.editing {
            Editing::No(why) if has_table && !self.session.read_only() => Some(SharedString::from(why.clone())),
            _ => None,
        };
        let find = if self.show == Show::Data && has_table { self.render_find(cx) } else { None };
        let changes = self.render_changes(cx);
        v_flex()
            .size_full()
            .child(tabs)
            .children(find)
            .child(div().flex_1().overflow_hidden().child(body))
            .children(changes)
            .child(
                h_flex()
                    .h(px(40.))
                    .px(px(8.))
                    .gap(px(8.))
                    .flex_shrink_0()
                    .bg(p.window_secondary)
                    .surface(&p)
                    .border_t_1()
                    .border_color(p.separator)
                    .child(segmented("q-mode", &["Data", "Chart", &message_label], self.show as usize, if notices.is_empty() { 60. } else { 84. }, cx, move |i, _, cx| {
                        let _ = this.update(cx, |e, cx| {
                            e.show = [Show::Data, Show::Chart, Show::Message][i];
                            e.make_chart(cx);
                            cx.notify();
                        });
                    }))
                    .child(div().w(px(110.)).text_size(px(11.)).text_color(p.text).child(status))
                    .child(div().flex_1().flex().justify_center().text_size(UI_TEXT).child(count))
                    .when_some(why, |d, why| {
                        d.child(
                            h_flex()
                                .id("why-read-only")
                                .gap(px(4.))
                                .text_size(UI_TEXT)
                                .text_color(p.secondary_text)
                                .child(crate::widgets::icon(IconName::Eye, 11., p.secondary_text))
                                .child("Read only")
                                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(why.clone()).build(window, cx)),
                        )
                    })
                    .when(has_table && self.show == Show::Data, |d| {
                        d.children(current.table.as_ref().and_then(|t| crate::grid::hidden_note(t, cx))).child(
                            Button::new("q-find")
                                .icon(IconName::Search)
                                .xsmall()
                                .outline()
                                .tooltip(with_key("Find in the result", "show_filter", cx))
                                .on_click(cx.listener(|e, _, window, cx| e.show_find(window, cx))),
                        )
                    })
                    .child(Button::new("q-export").label("Export...").xsmall().outline().disabled(!has_table).dropdown_menu({
                        let this = cx.entity().downgrade();
                        move |menu, _, _| {
                            ExportFormat::ALL.iter().fold(menu, |m, f| {
                                let (t, f) = (this.clone(), *f);
                                m.item(PopupMenuItem::new(format!("Export as {}...", f.label())).on_click(move |_, window, cx| {
                                    let _ = t.update(cx, |e, cx| e.export(f, window, cx));
                                }))
                            })
                            .separator()
                            .item(PopupMenuItem::new("Add to the workbench...").on_click({
                                let t = this.clone();
                                move |_, window, cx| _ = t.update(cx, |e, cx| e.to_workbench(window, cx))
                            }))
                        }
                    })),
            )
            .into_any_element()
    }
}

impl Focusable for QueryEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for QueryEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        v_flex()
            .key_context("QueryEditor")
            .track_focus(&self.focus)
            .size_full()
            .bg(p.window)
            .surface(&p)
            .on_action(cx.listener(|e, _: &crate::actions::RunCurrent, window, cx| e.run_current(window, cx)))
            .on_action(cx.listener(|e, _: &crate::actions::ShowPlan, window, cx| e.show_plan(false, window, cx)))
            .on_action(cx.listener(|e, _: &crate::actions::RunAll, window, cx| e.run_all(window, cx)))
            .on_action(cx.listener(|e, _: &crate::actions::PasteCells, _, cx| e.paste(cx)))
            .on_action(cx.listener(|e, _: &crate::actions::SaveFile, window, cx| e.save_file(window, cx)))
            .child(
                v_resizable("query-split")
                    .child(
                        resizable_panel().size(px(260.)).child(
                            v_flex()
                                .size_full()
                                .child(
                                    div().flex_1().overflow_hidden()
                                        .child(Editor::new(&self.editor).h_full().bordered(false))
                                        .surface(&p)
                                        .divider(&p, None),
                                )
                                .child(self.render_toolbar(cx)),
                        ),
                    )
                    .child(resizable_panel().child(self.render_results(cx))),
            )
    }
}
