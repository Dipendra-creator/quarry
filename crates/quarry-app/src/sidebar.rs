//! Left pane: database items (with expandable columns), saved queries and
//! query history.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::store::HistoryEntry;
use quarry_core::sql::Dialect;
use quarry_core::{ColumnInfo, DriverKind, Item, ItemKind, Session, clone};

use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::picker::{self, PickerItem};
use crate::widgets::{flat_switch, icon, placeholder, search_icon};
use crate::{guard, prompt};

pub enum SidebarEvent {
    /// Open in the current preview tab.
    Open(Item),
    OpenNewTab(Item),
    /// It has more rows now.
    Filled(Item),
    OpenStructure(Item),
    OpenSql { title: String, sql: String, saved_id: Option<String> },
    /// A file of the folder of SQL files.
    OpenPath(std::path::PathBuf),
    ShowDdl(Item),
    /// Earlier versions of a table's rows.
    History(Item),
    Log(String),
    /// The current schema changed: title bar and editors follow it.
    SchemaChanged,
    /// Show the database switcher (MySQL and MariaDB, whose databases are their schemas).
    PickDatabase,
}

#[derive(Clone)]
enum Row {
    Section(ItemKind, usize),
    Item(usize),
    Column(ColumnInfo),
    /// Offers to look on the server for more, and says what came of it.
    More,
}

pub struct Sidebar {
    session: Arc<Session>,
    pub mode: usize,
    search: Entity<InputState>,
    items: Vec<Item>,
    /// What was looked for on the server, and how many more it found.
    looked: Option<(String, Option<usize>)>,
    loading: bool,
    error: Option<String>,
    collapsed: HashSet<ItemKind>,
    columns: HashMap<String, Option<Vec<ColumnInfo>>>,
    selected: Option<String>,
    schemas: Vec<String>,
    /// A schema switch is running.
    switching: bool,
    history: Vec<HistoryEntry>,
    /// The SQL files of the connection's folder, or why there are none.
    files: Result<Vec<std::path::PathBuf>, String>,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

pub fn item_icon(kind: ItemKind) -> IconName {
    match kind {
        ItemKind::Table => IconName::Table,
        ItemKind::View => IconName::Eye,
        ItemKind::MaterializedView => IconName::Layers,
        ItemKind::Function => IconName::SquareFunction,
        ItemKind::Procedure => IconName::Code,
        ItemKind::Sequence => IconName::ListOrdered,
        ItemKind::Trigger => IconName::Zap,
        ItemKind::Collection => IconName::Boxes,
        ItemKind::StringKey => IconName::Type,
        ItemKind::HashKey => IconName::Hash,
        ItemKind::ListKey => IconName::List,
        ItemKind::SetKey => IconName::CircleDot,
        ItemKind::ZSetKey => IconName::ArrowDownWideNarrow,
        ItemKind::StreamKey => IconName::Activity,
        ItemKind::JsonKey => IconName::Braces,
        ItemKind::OtherKey => IconName::KeyRound,
    }
}

impl Sidebar {
    pub fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search for item..."));
        let subs = vec![
            cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe_global::<AppState>(|_, cx| cx.notify()),
        ];
        let mut s = Self {
            session,
            mode: 0,
            search,
            items: vec![],
            looked: None,
            loading: false,
            error: None,
            collapsed: HashSet::new(),
            columns: HashMap::new(),
            selected: None,
            schemas: vec![],
            switching: false,
            history: vec![],
            files: Ok(vec![]),
            scroll: UniformListScrollHandle::new(),
            _subs: subs,
        };
        s.reload(window, cx);
        s
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        cx.notify();
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let s = session.clone();
            let r = db(async move {
                let mut items = s.list_items(None).await?;
                // Not worth an error: some users may not read them.
                let triggers = s.triggers(None).await.unwrap_or_default();
                items.extend(triggers.into_iter().map(|t| Item {
                    table: quarry_core::TableRef::new(t.table.schema.as_deref(), &t.name),
                    kind: ItemKind::Trigger,
                    comment: Some(if t.off { format!("on {}, off", t.table.name) } else { format!("on {}", t.table.name) }),
                }));
                // What keeps the change history comes after the user's own things.
                items.sort_by_key(|i| quarry_core::versions::is_own(&i.table) || i.kind == ItemKind::Trigger && i.name().starts_with(quarry_core::versions::SCHEMA));
                let schemas = s.list_schemas().await.unwrap_or_default();
                Ok((items, schemas))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match r {
                    Ok((items, schemas)) => {
                        this.items = items;
                        this.looked = None;
                        this.schemas = schemas;
                        this.columns.clear();
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                this.history = this.session.history(500);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history = self.session.history(500);
        cx.notify();
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Makes `schema` current: SQL run in this connection resolves unqualified
    /// names to it (PostgreSQL), and the item list shows its objects.
    pub fn set_schema(&mut self, schema: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.schema().as_deref() == Some(schema.as_str()) || self.switching {
            return;
        }
        self.switching = true;
        cx.notify();
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.use_schema(&schema).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.switching = false;
                match r {
                    Ok(()) => {
                        this.collapsed.clear();
                        this.reload(window, cx);
                        cx.emit(SidebarEvent::SchemaChanged);
                    }
                    Err(e) => prompt::error("Could not switch schema", &format!("{e:#}"), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The searchable schema list (engines with schemas) or database list
    /// (MySQL, MariaDB) behind the sidebar's bottom button.
    fn pick_namespace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.kind().has_schemas() {
            cx.emit(SidebarEvent::PickDatabase);
            return;
        }
        let current = self.session.schema();
        let schemas = self.schemas.clone();
        let items = schemas
            .iter()
            .map(|s| PickerItem {
                label: s.clone(),
                detail: if current.as_deref() == Some(s.as_str()) { "current".into() } else { String::new() },
                icon: IconName::Layers,
            })
            .collect();
        let this = cx.entity().downgrade();
        picker::open("Switch schema", "Search for schema...", items, window, cx, move |ix, window, cx| {
            let name = schemas[ix].clone();
            let _ = this.update(cx, |sb, cx| sb.set_schema(name, window, cx));
        });
    }

    fn filter(&self, cx: &App) -> String {
        self.search.read(cx).value().to_lowercase()
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let q = self.filter(cx);
        let mut rows = Vec::new();
        let mut kinds: Vec<ItemKind> = self.items.iter().map(|i| i.kind).collect();
        kinds.sort();
        kinds.dedup();
        for kind in kinds {
            let members: Vec<usize> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.kind == kind && (q.is_empty() || i.name().to_lowercase().contains(&q)))
                .map(|(ix, _)| ix)
                .collect();
            if members.is_empty() {
                continue;
            }
            rows.push(Row::Section(kind, members.len()));
            if self.collapsed.contains(&kind) {
                continue;
            }
            for ix in members {
                rows.push(Row::Item(ix));
                if let Some(Some(cols)) = self.columns.get(&self.items[ix].table.qualified()) {
                    rows.extend(cols.iter().cloned().map(Row::Column));
                }
            }
        }
        if !q.is_empty() && self.session.kind() == quarry_core::DriverKind::Redis && self.items.len() >= quarry_core::driver::redis::MAX_KEYS {
            rows.push(Row::More);
        }
        rows
    }

    /// Looks for the text of the search field among all keys on the server.
    fn look_on_server(&mut self, cx: &mut Context<Self>) {
        let q = self.filter(cx);
        if self.looked.as_ref().is_some_and(|l| l.0 == q && l.1.is_none()) {
            return;
        }
        self.looked = Some((q.clone(), None));
        cx.notify();
        let (session, part) = (self.session.clone(), q.clone());
        cx.spawn(async move |this, cx| {
            let found = db(async move { session.find_items(&part).await }).await;
            let _ = this.update(cx, |s, cx| {
                match found {
                    Ok(found) => {
                        let there: HashSet<String> = s.items.iter().map(|i| i.name().to_string()).collect();
                        let before = s.items.len();
                        s.items.extend(found.into_iter().filter(|i| !there.contains(i.name())));
                        s.looked = Some((q, Some(s.items.len() - before)));
                        s.items.sort_by(|a, b| a.name().cmp(b.name()));
                    }
                    Err(e) => s.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_columns(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.items[ix].clone();
        let key = item.table.qualified();
        if self.columns.remove(&key).is_some() {
            cx.notify();
            return;
        }
        self.columns.insert(key.clone(), None);
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.structure(&item.table).await }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(s) = r {
                    this.columns.insert(key, Some(s.columns));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.items[ix].clone();
        let session = self.session.clone();
        let this = cx.entity().downgrade();
        let old = item.name().to_string();
        prompt::ask("Rename", "New name. Apps, views and functions that use the old name have to be changed too.", &old, false, window, cx, move |name, window, cx| {
            let sql = match session.rename_sql(&item, &name) {
                Ok(s) => s,
                Err(e) => {
                    let e = format!("{e:#}");
                    return window.defer(cx, move |window, cx| prompt::error("Not renamed", &e, window, cx));
                }
            };
            let this = this.clone();
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |s, cx| s.change(sql, window, cx));
            });
        });
    }

    /// Runs a statement that changes what the sidebar lists.
    fn change(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let this = cx.entity().downgrade();
        guard::guarded(&session.clone(), &sql.clone(), window, cx, move |window, cx| {
            let _ = this.update(cx, |_, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    let s2 = sql.clone();
                    let r = db(async move { session.execute(&s2).await }).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        cx.emit(SidebarEvent::Log(sql.clone()));
                        match r {
                            Ok(_) => this.reload(window, cx),
                            Err(e) => prompt::error("Failed", &format!("{e:#}"), window, cx),
                        }
                    });
                })
                .detach();
            });
        });
    }

    fn drop_or_truncate(&mut self, ix: usize, truncate: bool, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.items[ix].clone();
        let d = self.session.dialect();
        let t = d.table(&item.table);
        let sql = match (truncate, item.kind, self.session.kind()) {
            // A Redis key's value goes with the key.
            (_, kind, _) if kind.is_key() => quarry_core::commands::command_line(&["DEL", &item.table.name]),
            (truncate, _, DriverKind::MongoDb) => {
                let coll = format!("db.getCollection({})", serde_json::to_string(&item.table.name).unwrap_or_default());
                if truncate { format!("{coll}.deleteMany({{}})") } else { format!("{coll}.drop()") }
            }
            (true, _, DriverKind::Sqlite) => format!("DELETE FROM {t}"),
            (true, _, _) => format!("TRUNCATE TABLE {t}"),
            (false, ItemKind::View, _) => format!("DROP VIEW {t}"),
            (false, ItemKind::MaterializedView, _) => format!("DROP MATERIALIZED VIEW {t}"),
            (false, ItemKind::Function, _) => format!("DROP FUNCTION {t}"),
            (false, ItemKind::Procedure, _) => format!("DROP PROCEDURE {t}"),
            (false, ItemKind::Sequence, _) => format!("DROP SEQUENCE {t}"),
            (false, ItemKind::Trigger, _) => {
                let on = item.comment.as_deref().and_then(|c| c.strip_prefix("on ")).map(|c| c.strip_suffix(", off").unwrap_or(c)).unwrap_or_default();
                let table = quarry_core::TableRef::new(item.table.schema.as_deref(), on);
                self.session.drop_trigger_sql(&quarry_core::triggers::Trigger { name: item.name().to_string(), table, sql: String::new(), off: false })
            }
            (false, ItemKind::Table | ItemKind::Collection, _) => format!("DROP TABLE {t}"),
            (false, _, _) => unreachable!("keys are handled above"),
        };
        let verb = if truncate { "truncate" } else { "delete" };
        let this = cx.entity().downgrade();
        prompt::confirm(
            if truncate { "Truncate" } else { "Delete" },
            &format!("Are you sure you want to {verb} {}?\n\n{sql}", item.name()),
            if truncate { "Truncate" } else { "Delete" },
            window,
            cx,
            move |window, cx| {
                let sql = sql.clone();
                let _ = this.update(cx, |s, cx| s.change(sql, window, cx));
            },
        );
    }

    /// Asks for a name, then makes a table like this one.
    fn clone_table(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.items[ix].clone();
        let session = self.session.clone();
        let this = cx.entity().downgrade();
        let table = item.table.clone();
        prompt::ask_clone(item.name(), window, cx, move |name, rows, window, cx| {
            let (session, this, table) = (session.clone(), this.clone(), table.clone());
            window
                .spawn(cx, async move |cx| {
                    let s = session.clone();
                    let plan = db(async move { clone::plan(&s, &table, &name, rows).await }).await;
                    let _ = cx.update(|window, cx| {
                        let plan = match plan {
                            Ok(p) => p,
                            Err(e) => return prompt::error("The table was not cloned", &format!("{e:#}"), window, cx),
                        };
                        let s = session.clone();
                        guard::guarded(&session, &plan.sql(), window, cx, move |window, cx| {
                            let (s, plan, this) = (s.clone(), plan.clone(), this.clone());
                            window
                                .spawn(cx, async move |cx| {
                                    let (sql, name, notes) = (plan.sql(), plan.table.name.clone(), plan.notes.join("\n"));
                                    let r = db(async move { clone::run(&s, &plan).await }).await;
                                    let _ = this.update_in(cx, |this, window, cx| {
                                        cx.emit(SidebarEvent::Log(sql));
                                        match r {
                                            Ok(()) => {
                                                this.reload(window, cx);
                                                prompt::info(&format!("{name} is ready"), &notes, window, cx);
                                            }
                                            Err(e) => prompt::error("The table was not cloned", &format!("{e:#}"), window, cx),
                                        }
                                    });
                                })
                                .detach();
                        });
                    });
                })
                .detach();
        });
    }

    fn new_table(&mut self, from_file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(done) = self.table_made(window, cx) else { return };
        if from_file {
            crate::new_table::open_file(self.session.clone(), window, cx, done);
        } else {
            crate::new_table::open(self.session.clone(), window, cx, done);
        }
    }

    pub fn new_table_from(&mut self, path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(done) = self.table_made(window, cx) {
            crate::new_table::open_path(self.session.clone(), path, window, cx, done);
        }
    }

    /// What to do with a new table; `None`, with a word on why, where none can be made.
    fn table_made(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<crate::new_table::Done> {
        if !self.session.kind().is_sql() {
            prompt::error("Not here", "Tables can be made on SQL databases.", window, cx);
            return None;
        }
        if self.session.read_only() {
            prompt::error("Read-only mode", "Switch to Full access in the title bar to make a table.", window, cx);
            return None;
        }
        let this = cx.entity().downgrade();
        Some(std::rc::Rc::new(move |table, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |s, cx| {
                s.reload(window, cx);
                cx.emit(SidebarEvent::OpenNewTab(Item { table, kind: ItemKind::Table, comment: None }));
            });
        }))
    }

    /// Runs a materialized view's query again.
    fn refresh_view(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (item, session, this) = (self.items[ix].clone(), self.session.clone(), cx.entity().downgrade());
        let sql = format!("REFRESH MATERIALIZED VIEW {}", session.dialect().table(&item.table));
        guard::guarded(&session.clone(), &sql.clone(), window, cx, move |window, cx| {
            window
                .spawn(cx, async move |cx| {
                    let r = db(async move { session.execute(&sql).await }).await;
                    let _ = cx.update(|window, cx| match r {
                        Ok(_) => _ = this.update(cx, |_, cx| cx.emit(SidebarEvent::Filled(item))),
                        Err(e) => prompt::error("Could not refresh the view", &format!("{e:#}"), window, cx),
                    });
                })
                .detach();
        });
    }

    fn import_file(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.items[ix].clone();
        let session = self.session.clone();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let preview = format!("-- import {} into {}", path.display(), item.table.qualified());
            let _ = this.update_in(cx, |_, window, cx| {
                let session2 = session.clone();
                let this = cx.entity().downgrade();
                guard::guarded(&session2, &preview, window, cx, move |window, cx| {
                    let _ = this.update(cx, |_, cx| {
                        cx.spawn_in(window, async move |this, cx| {
                            let table = item.table.clone();
                            let r = match crate::new_table::read_off_thread(path).await {
                                Ok(sheets) => db(async move { session.import_sheet(&table, &sheets[0]).await }).await,
                                Err(e) => Err(e),
                            };
                            let _ = this.update_in(cx, |_, window, cx| match r {
                                Ok(n) => prompt::info("Import finished", &format!("Imported {} into {}.", quarry_core::chart::count(n as u64, "row"), item.name()), window, cx),
                                Err(e) => prompt::error("Import failed", &format!("{e:#}"), window, cx),
                            });
                        })
                        .detach();
                    });
                });
            });
        })
        .detach();
    }

    fn render_items(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(e) = &self.error {
            return placeholder(e.clone(), cx).into_any_element();
        }
        if self.loading && self.items.is_empty() {
            return placeholder("Loading...", cx).into_any_element();
        }
        if self.items.is_empty() {
            return placeholder("No items", cx).into_any_element();
        }
        let rows = self.rows(cx);
        let count = rows.len();
        uniform_list(
            "items",
            count,
            cx.processor(move |this: &mut Self, range: std::ops::Range<usize>, _window, cx| {
                range.filter_map(|i| rows.get(i).cloned()).enumerate().map(|(n, row)| this.render_row(row, n, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .into_any_element()
    }

    fn render_row(&mut self, row: Row, _n: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        match row {
            Row::Section(kind, n) => {
                let collapsed = self.collapsed.contains(&kind);
                h_flex()
                    .id(SharedString::from(format!("section-{kind:?}")))
                    .w_full()
                    .h(px(24.))
                    .px(px(4.))
                    .gap(px(4.))
                    .text_size(UI_TEXT)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.secondary_text)
                    .child(icon(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }, 11., p.secondary_text))
                    .child(format!("{} ({n})", kind.section()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&kind) {
                            this.collapsed.insert(kind);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Row::Item(ix) => {
                let item = self.items[ix].clone();
                let key = item.table.qualified();
                let selected = self.selected.as_deref() == Some(key.as_str());
                let expanded = self.columns.contains_key(&key);
                let fg = if selected { p.selection_text } else { p.text };
                let this = cx.entity().downgrade();
                let read_only = self.session.read_only();
                let can_clone = self.session.kind().is_relational();
                let can_fill = can_clone;
                let has_history = self.session.no_versions().is_none();
                let can_rename = can_clone && self.session.rename_sql(&item, "another name").is_ok();
                h_flex()
                    .id(SharedString::from(format!("item-{key}-{:?}", item.kind)))
                    .w_full()
                    .h(px(24.))
                    .pl(px(4.))
                    .pr(px(8.))
                    .gap(px(4.))
                    .rounded(px(4.))
                    .text_size(UI_TEXT)
                    .text_color(fg)
                    .when(selected, |d| d.bg(p.selection).tinted(&p))
                    .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                    .child(
                        div()
                            .id(SharedString::from(format!("exp-{key}")))
                            .w(px(14.))
                            .flex_shrink_0()
                            .when(item.kind.has_rows(), |d| {
                                d.child(icon(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }, 10., if selected { fg } else { p.secondary_text }))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.toggle_columns(ix, window, cx)
                                    }))
                            }),
                    )
                    .child(icon(item_icon(item.kind), 14., if selected { fg } else { p.accent }))
                    .child(div().flex_1().truncate().child(item.name().to_string()))
                    .when(item.kind == ItemKind::Trigger, |d| {
                        d.child(div().max_w(px(90.)).truncate().text_size(px(10.)).text_color(if selected { fg } else { p.secondary_text }).children(item.comment.clone()))
                    })
                    .on_click(cx.listener({
                        let item = item.clone();
                        move |this, ev: &ClickEvent, _, cx| {
                            this.selected = Some(item.table.qualified());
                            cx.notify();
                            if crate::widgets::is_double(ev) || ev.modifiers().control {
                                cx.emit(SidebarEvent::OpenNewTab(item.clone()));
                            } else {
                                cx.emit(SidebarEvent::Open(item.clone()));
                            }
                        }
                    }))
                    .context_menu(move |menu: PopupMenu, _, _| {
                        let ev = |label: &'static str, make: fn(Item) -> SidebarEvent| {
                            let (this, item) = (this.clone(), item.clone());
                            PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                let _ = this.update(cx, |_, cx| cx.emit(make(item.clone())));
                            })
                        };
                        let act = |label: &'static str, truncate: bool| {
                            let this = this.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |s, cx| s.drop_or_truncate(ix, truncate, window, cx));
                            })
                        };
                        let name = item.name().to_string();
                        // A Redis key has a value, not a structure; its "DDL" is commands.
                        let key = item.kind.is_key();
                        let m = menu.item(ev("Open in new tab", SidebarEvent::OpenNewTab));
                        let m = if key || !item.kind.has_rows() { m } else { m.item(ev("Open structure", SidebarEvent::OpenStructure)) };
                        let m = m
                            .item(ev(if key { "Show as commands" } else { "Show DDL" }, SidebarEvent::ShowDdl))
                            .when(has_history && item.kind == ItemKind::Table && !quarry_core::versions::is_own(&item.table), |m| m.item(ev("Change history...", SidebarEvent::History)))
                            .item(PopupMenuItem::new("Copy name").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(name.clone()))));
                        // Import, truncate and delete only with full access.
                        if read_only {
                            return m;
                        }
                        let mut m = m.separator();
                        if can_rename {
                            let this = this.clone();
                            m = m.item(PopupMenuItem::new("Rename...").on_click(move |_, window, cx| {
                                let _ = this.update(cx, |s, cx| s.rename(ix, window, cx));
                            }));
                        }
                        if item.kind == ItemKind::MaterializedView && can_clone {
                            let this = this.clone();
                            m = m.item(PopupMenuItem::new("Refresh").on_click(move |_, window, cx| {
                                let _ = this.update(cx, |s, cx| s.refresh_view(ix, window, cx));
                            }));
                        }
                        if item.kind == ItemKind::Collection {
                            m = m.item(act("Delete all documents...", true));
                        }
                        if item.kind == ItemKind::Table {
                            let this = this.clone();
                            let this2 = this.clone();
                            if can_clone {
                                m = m.item(PopupMenuItem::new("Clone...").on_click(move |_, window, cx| {
                                    let _ = this2.update(cx, |s, cx| s.clone_table(ix, window, cx));
                                }));
                            }
                            if can_fill {
                                let this = this.clone();
                                m = m.item(PopupMenuItem::new("Add made-up rows...").on_click(move |_, window, cx| {
                                    let _ = this.update(cx, |s, cx| {
                                        let (side, item) = (cx.entity().downgrade(), s.items[ix].clone());
                                        crate::fill::open(s.session.clone(), item.table.clone(), window, cx, move |_, cx| {
                                            let _ = side.update(cx, |_, cx| cx.emit(SidebarEvent::Filled(item.clone())));
                                        });
                                    });
                                }));
                            }
                            m = m
                                .item(PopupMenuItem::new("Import CSV, Excel or JSON...").on_click(move |_, window, cx| {
                                    let _ = this.update(cx, |s, cx| s.import_file(ix, window, cx));
                                }))
                                .item(act("Truncate...", true));
                        }
                        m.item(act("Delete...", false))
                    })
                    .into_any_element()
            }
            Row::More => {
                let looked = self.looked.as_ref().filter(|l| l.0 == self.filter(cx)).map(|l| l.1);
                let (says, button) = match looked {
                    None => ("Look among all keys on the server".to_string(), true),
                    Some(None) => ("Looking on the server...".into(), false),
                    Some(Some(0)) => ("The server has no others.".into(), false),
                    Some(Some(n)) => (format!("{} from the server", quarry_core::chart::count(n as u64, "more key")), false),
                };
                h_flex()
                    .id("more-items")
                    .w_full()
                    .h(px(24.))
                    .px(px(6.))
                    .gap(px(6.))
                    .rounded(px(4.))
                    .text_size(UI_TEXT)
                    .text_color(p.secondary_text)
                    .child(icon(IconName::Search, 11., p.secondary_text))
                    .child(div().truncate().child(says))
                    .when(button, |d| d.hover(|s| s.bg(p.hover)).on_click(cx.listener(|s, _, _, cx| s.look_on_server(cx))))
                    .into_any_element()
            }
            Row::Column(c) => h_flex()
                .w_full()
                .h(px(22.))
                .pl(px(26.))
                .pr(px(8.))
                .gap(px(4.))
                .text_size(UI_TEXT)
                .child(div().w(px(11.)).flex_shrink_0().when(c.primary_key, |d| d.child(icon(IconName::KeyRound, 10., p.primary_key))))
                .child(div().text_color(p.text).truncate().child(c.name.clone()))
                .child(div().flex_1().text_right().text_color(p.secondary_text).truncate().child(c.data_type.clone()))
                .into_any_element(),
        }
    }

    fn render_queries(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let q = self.filter(cx);
        let conn = self.session.config.id.clone();
        let saved: Vec<quarry_core::store::SavedQuery> = AppState::get(cx)
            .saved
            .for_connection(&conn)
            .into_iter()
            .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q) || s.sql.to_lowercase().contains(&q))
            .cloned()
            .collect();
        let folder = AppState::get(cx).settings.sql_folders.get(&conn).cloned();
        let files = self.render_files(&q, folder.as_deref(), cx);
        if saved.is_empty() && folder.is_none() {
            let hint = placeholder("No saved queries. Use \"Save\" in a SQL editor tab.", cx);
            return v_flex().size_full().child(div().flex_1().child(hint)).child(files).into_any_element();
        }
        v_flex()
            .id("queries")
            .size_full()
            .overflow_y_scroll()
            .children(saved.into_iter().map(|s| {
                let id = s.id.clone();
                h_flex()
                    .id(SharedString::from(format!("q-{}", s.id)))
                    .h(px(24.))
                    .px(px(8.))
                    .gap(px(6.))
                    .rounded(px(4.))
                    .text_size(UI_TEXT)
                    .hover(|st| st.bg(p.hover))
                    .child(icon(IconName::FileCode, 13., p.icon))
                    .child(div().truncate().child(s.name.clone()))
                    .on_click(cx.listener({
                        let s = s.clone();
                        move |_, _, _, cx| {
                            cx.emit(SidebarEvent::OpenSql { title: s.name.clone(), sql: s.sql.clone(), saved_id: Some(s.id.clone()) })
                        }
                    }))
                    .context_menu(move |menu: PopupMenu, _, _| {
                        let id = id.clone();
                        menu.item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
                            cx.update_global::<AppState, _>(|st, _| {
                                let _ = st.saved.remove(&id);
                            });
                        }))
                    })
            }))
            .child(files)
            .into_any_element()
    }

    /// Lists the folder again; other programs write there too.
    pub fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = AppState::get(cx).settings.sql_folders.get(&self.session.config.id).cloned() else { return };
        cx.spawn(async move |this, cx| {
            let found = db(async move { tokio::task::spawn_blocking(move || quarry_core::sqlfiles::list(&folder)).await? }).await;
            let _ = this.update(cx, |s, cx| {
                s.files = found.map_err(|e| format!("{e:#}"));
                cx.notify();
            });
        })
        .detach();
    }

    fn set_folder(&mut self, folder: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        let id = self.session.config.id.clone();
        cx.update_global::<AppState, _>(|s, _| {
            match folder {
                Some(f) => _ = s.settings.sql_folders.insert(id, f),
                None => _ = s.settings.sql_folders.remove(&id),
            }
            s.settings.save();
        });
        self.files = Ok(vec![]);
        self.refresh_files(cx);
        cx.notify();
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await.ok().and_then(|r| r.ok()).flatten().and_then(|p| p.into_iter().next());
            // For trying it on a machine that has no file dialog.
            #[cfg(debug_assertions)]
            let picked = picked.or_else(|| std::env::var_os("QUARRY_TRY_FOLDER").map(std::path::PathBuf::from));
            if let Some(folder) = picked {
                let _ = this.update(cx, |s, cx| s.set_folder(Some(folder), cx));
            }
        })
        .detach();
    }

    /// The SQL files of a folder, such as one that a team shares with git.
    fn render_files(&self, q: &str, folder: Option<&std::path::Path>, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let Some(folder) = folder else {
            return div()
                .p(px(8.))
                .child(crate::widgets::footer_button("sql-folder", cx).child(icon(IconName::Folder, 11., p.icon)).child("Show a folder of SQL files...").on_click(cx.listener(|s, _, window, cx| s.choose_folder(window, cx))))
                .into_any_element();
        };
        let name = folder.file_name().map_or_else(|| folder.display().to_string(), |n| n.to_string_lossy().into_owned());
        let full: SharedString = folder.display().to_string().into();
        let small = |id: &'static str, i: IconName, tip: &'static str| {
            div()
                .id(id)
                .p(px(4.))
                .rounded(px(4.))
                .hover(|s| s.bg(p.hover))
                .child(icon(i, 11., p.icon))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx))
        };
        let head = h_flex()
            .id("sql-folder-head")
            .h(px(28.))
            .px(px(8.))
            .gap(px(4.))
            .text_size(UI_TEXT)
            .text_color(p.secondary_text)
            .child(icon(IconName::Folder, 12., p.secondary_text))
            .child(div().id("sql-folder-name").flex_1().min_w(px(0.)).truncate().child(name).tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)))
            .child(small("sql-folder-again", IconName::RefreshCw, "Look again").on_click(cx.listener(|s, _, _, cx| s.refresh_files(cx))))
            .child(small("sql-folder-other", IconName::FolderOpen, "Another folder").on_click(cx.listener(|s, _, window, cx| s.choose_folder(window, cx))))
            .child(small("sql-folder-off", IconName::X, "Do not show it here. The files stay.").on_click(cx.listener(|s, _, _, cx| s.set_folder(None, cx))));
        let note = |text: String| div().px(px(8.)).text_size(UI_TEXT).text_color(p.secondary_text).child(text);
        let files = match &self.files {
            Err(e) => return v_flex().pt(px(6.)).child(head).child(note(e.clone())).into_any_element(),
            Ok(files) => files,
        };
        let shown: Vec<&std::path::PathBuf> = files.iter().filter(|f| q.is_empty() || f.to_string_lossy().to_lowercase().contains(q)).collect();
        let empty = files.is_empty();
        let mut last = None;
        let mut rows: Vec<AnyElement> = vec![];
        for (i, f) in shown.into_iter().enumerate() {
            let dir = f.parent().filter(|d| !d.as_os_str().is_empty());
            if dir != last {
                last = dir;
                rows.extend(dir.map(|d| note(d.display().to_string()).pt(px(6.)).pb(px(2.)).text_size(px(11.)).truncate().into_any_element()));
            }
            let path = folder.join(f);
            rows.push(
                h_flex()
                    .id(("sql-file", i))
                    .h(px(24.))
                    .px(px(8.))
                    .gap(px(6.))
                    .rounded(px(4.))
                    .text_size(UI_TEXT)
                    .hover(|st| st.bg(p.hover))
                    .child(icon(IconName::FileCode, 13., p.icon))
                    .child(div().truncate().child(f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::OpenPath(path.clone()))))
                    .into_any_element(),
            );
        }
        v_flex().pt(px(6.)).child(head).children(rows).when(empty, |d| d.child(note("No .sql files in this folder.".into()))).into_any_element()
    }

    fn render_history(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let q = self.filter(cx);
        let entries: Vec<HistoryEntry> = self.history.iter().filter(|h| q.is_empty() || h.sql.to_lowercase().contains(&q)).cloned().collect();
        if entries.is_empty() {
            return placeholder("No history", cx).into_any_element();
        }
        let count = entries.len();
        uniform_list(
            "history",
            count,
            cx.processor(move |_: &mut Self, range: std::ops::Range<usize>, _window, cx| {
                range
                    .map(|i| {
                        let h = entries[i].clone();
                        let first: String = h.sql.lines().next().unwrap_or_default().chars().take(120).collect();
                        v_flex()
                            .id(("h", i))
                            .h(px(36.))
                            .px(px(8.))
                            .justify_center()
                            .rounded(px(4.))
                            .hover(|st| st.bg(p.hover))
                            .child(div().text_size(UI_TEXT).truncate().child(first))
                            .child(div().text_size(px(10.)).text_color(p.secondary_text).child(format!("{} · {}", h.database, ago(h.at))))
                            .on_click(cx.listener(move |_, ev, _, cx| {
                                // The second click of a double click would open it twice.
                                if crate::widgets::is_double(ev) {
                                    return;
                                }
                                cx.emit(SidebarEvent::OpenSql { title: "History".into(), sql: h.sql.clone(), saved_id: None })
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .into_any_element()
    }

    fn render_bottom(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let driver = self.session.kind();
        let schema = self.session.schema();
        h_flex()
            .h(px(40.))
            .px(px(6.))
            .gap(px(8.))
            .flex_shrink_0()
            .child(Button::new("new-item").icon(IconName::Plus).xsmall().outline().dropdown_caret(true).dropdown_menu({
                let this = this.clone();
                move |menu, _, _| {
                    let menu = if driver.is_sql() {
                        let (a, b) = (this.clone(), this.clone());
                        menu.item(PopupMenuItem::new("New table...").on_click(move |_, window, cx| {
                            let _ = a.update(cx, |s, cx| s.new_table(false, window, cx));
                        }))
                        .item(PopupMenuItem::new("New table from a file...").on_click(move |_, window, cx| {
                            let _ = b.update(cx, |s, cx| s.new_table(true, window, cx));
                        }))
                        .separator()
                    } else {
                        menu
                    };
                    templates(driver, schema.clone()).into_iter().fold(menu, |m, (label, sql)| {
                        let this = this.clone();
                        m.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let _ = this.update(cx, |_, cx| {
                                cx.emit(SidebarEvent::OpenSql { title: label.trim_end_matches("...").into(), sql: sql.clone(), saved_id: None })
                            });
                        }))
                    })
                }
            }))
            .child(self.render_namespace(cx))
    }
}

impl Sidebar {
    /// Bottom button: the current schema (PostgreSQL, SQL Server) or database
    /// (MySQL, MariaDB), opening a searchable list to switch it.
    fn render_namespace(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette().clone();
        let kind = self.session.kind();
        if kind.is_file_based() {
            return div().flex_1().min_w(px(0.)).text_size(UI_TEXT).text_color(p.secondary_text).truncate().child(self.session.database()).into_any_element();
        }
        let (what, name, icon_name) = if kind.has_schemas() {
            ("Schema", self.session.schema().unwrap_or_default(), IconName::Layers)
        } else {
            ("Database", self.session.database(), IconName::Database)
        };
        let label = if self.switching { "Switching...".to_string() } else if name.is_empty() { format!("Choose {}", what.to_lowercase()) } else { name };
        h_flex()
            .id("namespace")
            .flex_1()
            .min_w(px(0.))
            .h(px(24.))
            .px(px(8.))
            .gap(px(6.))
            .rounded(px(4.))
            .border_1()
            .border_color(p.button_border)
            .bg(p.button)
            .framed(&p, true)
            .text_size(UI_TEXT)
            .text_color(p.text)
            .hover(|s| s.bg(p.button_hover))
            .child(icon(icon_name, 12., p.secondary_text))
            .child(div().flex_1().min_w(px(0.)).truncate().child(label))
            .child(icon(IconName::ChevronsUpDown, 12., p.secondary_text))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(format!("Switch {}", what.to_lowercase())).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.pick_namespace(window, cx)))
            .into_any_element()
    }
}

fn ago(at: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(at);
    let s = now.saturating_sub(at);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86400),
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let this = cx.entity().downgrade();
        let body = match self.mode {
            0 => self.render_items(cx),
            1 => self.render_queries(cx),
            _ => self.render_history(cx),
        };
        let placeholder_text = match self.mode {
            0 => "Search for item...",
            1 => "Search for query...",
            _ => "Search for history...",
        };
        let _ = placeholder_text;
        v_flex()
            .size_full()
            .bg(p.window_secondary)
            .surface(&p)
            .child(div().pt(px(4.)).child(flat_switch("sb-mode", &["Items", "Queries", "History"], self.mode, cx, move |i, _, cx| {
                let _ = this.update(cx, |s, cx| {
                    s.mode = i;
                    match i {
                        1 => s.refresh_files(cx),
                        2 => s.refresh_history(cx),
                        _ => {}
                    }
                    cx.notify();
                });
            })))
            .child(
                h_flex()
                    .px(px(4.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .child(Input::new(&self.search).prefix(search_icon(cx)).cleanable(true).xsmall()),
            )
            .child(div().flex_1().px(px(4.)).overflow_hidden().child(body))
            .when(self.mode == 0, |d| d.child(self.render_bottom(cx)))
    }
}

/// Statements that make new things, to be changed in the editor.
fn templates(driver: DriverKind, schema: Option<String>) -> Vec<(&'static str, String)> {
    if driver == DriverKind::MongoDb {
        return vec![
            ("New collection...", "db.createCollection(\"new_collection\")".into()),
            (
                "New document...",
                "db.new_collection.insertOne({\n  name: \"Ann\",\n  tags: [\"admin\"],\n  createdAt: new Date()\n})".into(),
            ),
            ("New view...", "db.createView(\"new_view\", \"new_collection\", [\n  { $match: { tags: \"admin\" } }\n])".into()),
            ("New index...", "db.new_collection.createIndex({ name: 1 }, { unique: true })".into()),
        ];
    }
    if driver == DriverKind::Redis {
        return vec![
            ("New string...", "SET new:string \"value\"".into()),
            ("New hash...", "HSET new:hash field1 \"value 1\" field2 \"value 2\"".into()),
            ("New list...", "RPUSH new:list first second third".into()),
            ("New set...", "SADD new:set red green blue".into()),
            ("New sorted set...", "ZADD new:zset 1 first 2 second 3 third".into()),
            ("New stream...", "XADD new:stream * event created by quarry".into()),
        ];
    }
    if driver == DriverKind::ClickHouse {
        return vec![
            ("New table as SQL...", "CREATE TABLE new_table (\n    id UInt64,\n    name String,\n    created DateTime DEFAULT now()\n)\nENGINE = MergeTree\nORDER BY id;".into()),
            ("New view...", "CREATE VIEW new_view AS\nSELECT 1 AS one;".into()),
            ("New function...", "CREATE FUNCTION new_function AS (x) -> x * 2;".into()),
        ];
    }
    let (id, ty) = match driver.base() {
        DriverKind::Postgres => ("id SERIAL PRIMARY KEY", "TEXT"),
        DriverKind::Sqlite => ("id INTEGER PRIMARY KEY AUTOINCREMENT", "TEXT"),
        DriverKind::SqlServer => ("id INT IDENTITY(1,1) PRIMARY KEY", "NVARCHAR(255)"),
        _ => ("id INT AUTO_INCREMENT PRIMARY KEY", "VARCHAR(255)"),
    };
    // New objects go into the schema shown in the sidebar.
    let name = |n: &str| match &schema {
        Some(s) if driver.has_schemas() => format!("{}.{n}", Dialect(driver).quote_ident(s)),
        _ => n.to_string(),
    };
    let mut templates = vec![
        ("New table as SQL...", format!("CREATE TABLE {} (\n    {id},\n    name {ty} NOT NULL\n);", name("new_table"))),
        ("New view...", format!("CREATE VIEW {} AS\nSELECT 1 AS one;", name("new_view"))),
    ];
    // TiDB has no stored functions, and SQLite takes them only from apps.
    if !matches!(driver, DriverKind::TiDb | DriverKind::Sqlite) {
        templates.push((
            "New function...",
            match driver.base() {
                DriverKind::Postgres => format!("CREATE FUNCTION {}() RETURNS integer AS $$\n    SELECT 1;\n$$ LANGUAGE sql;", name("new_function")),
                DriverKind::SqlServer => format!("CREATE FUNCTION {}() RETURNS INT AS\nBEGIN\n    RETURN 1;\nEND;", name("new_function")),
                _ => "CREATE FUNCTION new_function() RETURNS INT DETERMINISTIC\nRETURN 1;".to_string(),
            },
        ));
    }
    if !matches!(driver, DriverKind::TiDb | DriverKind::CockroachDb) {
        templates.push((
            "New trigger...",
            match driver.base() {
                DriverKind::Postgres => format!(
                    "CREATE FUNCTION {f}() RETURNS trigger AS $$\nBEGIN\n    NEW.name := trim(NEW.name);\n    RETURN NEW;\nEND;\n$$ LANGUAGE plpgsql;\n\nCREATE TRIGGER new_trigger BEFORE INSERT OR UPDATE ON {t}\nFOR EACH ROW EXECUTE FUNCTION {f}();",
                    f = name("new_trigger"),
                    t = name("new_table")
                ),
                DriverKind::SqlServer => format!("CREATE TRIGGER {} ON {} AFTER INSERT AS\nBEGIN\n    SET NOCOUNT ON;\n    PRINT 'a row was added';\nEND;", name("new_trigger"), name("new_table")),
                DriverKind::Sqlite => "CREATE TRIGGER new_trigger AFTER INSERT ON new_table\nBEGIN\n    UPDATE new_table SET name = trim(name) WHERE id = NEW.id;\nEND;".to_string(),
                _ => "CREATE TRIGGER new_trigger BEFORE INSERT ON new_table\nFOR EACH ROW\nBEGIN\n    SET NEW.name = TRIM(NEW.name);\nEND;".to_string(),
            },
        ));
    }
    templates
}

#[cfg(test)]
mod tests {
    use super::*;
    use quarry_core::{ConnectionConfig, Outcome};

    #[::core::prelude::v1::test]
    fn new_things_can_be_made_as_they_are() {
        quarry_core::runtime().block_on(async {
            for (kind, var) in [
                (DriverKind::Sqlite, ""),
                (DriverKind::Postgres, "QUARRY_TEST_PG"),
                (DriverKind::MySql, "QUARRY_TEST_MYSQL"),
                (DriverKind::MariaDb, "QUARRY_TEST_MARIADB"),
                (DriverKind::SqlServer, "QUARRY_TEST_MSSQL"),
                (DriverKind::ClickHouse, "QUARRY_TEST_CLICKHOUSE"),
            ] {
                let mut c = ConnectionConfig::new(kind);
                let name = format!("quarry_new_{}", std::process::id());
                if kind == DriverKind::Sqlite {
                    c.file_path = ":memory:".into();
                } else {
                    let Ok(spec) = std::env::var(var) else { continue };
                    let p: Vec<&str> = spec.split(':').collect();
                    (c.host, c.port, c.user, c.password) = (p[0].into(), p[1].parse().ok(), p[2].into(), Some(p[3].into()));
                }
                let admin = Session::connect(c.clone()).await.unwrap();
                admin.set_read_only(false).await.unwrap();
                let s = if kind == DriverKind::Sqlite {
                    admin.clone()
                } else {
                    admin.execute(&format!("CREATE DATABASE {name}")).await.unwrap();
                    c.database = name.clone();
                    let s = Session::connect(c).await.unwrap();
                    s.set_read_only(false).await.unwrap();
                    s
                };
                for (label, sql) in templates(kind, s.schema()) {
                    for o in s.run_script(&sql, None).await {
                        if let Outcome::Error(e) = o.outcome {
                            // The server's own setting, not the statement.
                            assert!(e.contains("log_bin_trust"), "{kind:?} {label}: {e}\n{sql}");
                        }
                    }
                }
                drop(s);
                if kind != DriverKind::Sqlite {
                    let force = if kind == DriverKind::Postgres { " WITH (FORCE)" } else { "" };
                    let _ = admin.execute("DROP FUNCTION IF EXISTS new_function").await;
                    let _ = admin.execute(&format!("DROP DATABASE {name}{force}")).await;
                }
            }
        });
    }
}
