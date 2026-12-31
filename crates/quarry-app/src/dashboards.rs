//! The Dashboards window: charts of saved queries, read again when asked or
//! every few minutes while the window is open.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::{ChartSpec, Dashboard, Dashboards, Tile, numeric_columns};
use quarry_core::query::QueryResult;
use quarry_core::{DriverKind, Session};
use tokio::sync::Mutex;

use crate::charts::ChartView;
use crate::picker::{self, PickerItem};
use crate::prompt;
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::widgets::{icon, placeholder, window_options};

/// Rows one chart reads at most.
const ROWS: u32 = 5000;
const EVERY: [u32; 6] = [0, 1, 5, 15, 30, 60];

struct Store(Dashboards);
impl Global for Store {}

#[derive(Clone, Default)]
struct Handle(Option<(AnyWindowHandle, WeakEntity<DashboardsWindow>)>);
impl Global for Handle {}

pub fn init(cx: &mut App) {
    let store = Dashboards::load().unwrap_or_else(|e| {
        eprintln!("dashboards.json: {e:#}");
        // Saving would replace a file that a person may still repair.
        Dashboards::load_from(quarry_core::store::config_dir().join("dashboards-new.json")).unwrap_or_default()
    });
    cx.set_global(Store(store));
}

/// Changes the dashboards and saves them; shows why when that fails.
fn change(window: &mut Window, cx: &mut App, f: impl FnOnce(&mut Dashboards)) {
    let store = &mut cx.global_mut::<Store>().0;
    f(store);
    if let Err(e) = store.save() {
        prompt::error("Dashboards", &format!("They could not be saved: {e:#}"), window, cx);
    }
}

pub fn open(cx: &mut App) {
    show(None, cx);
}

fn show(id: Option<String>, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some((window, view)) = cx.try_global::<Handle>().cloned().unwrap_or_default().0 {
            let id = id.clone();
            let shown = window.update(cx, |_, window, cx| {
                window.activate_window();
                view.update(cx, |v, cx| {
                    if let Some(id) = id {
                        v.select(id, window, cx);
                    }
                })
                .is_ok()
            });
            if shown.unwrap_or(false) {
                return;
            }
        }
        let options = window_options("Quarry Dashboards", size(px(1160.), px(800.)), size(px(760.), px(500.)), cx);
        let opened = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| DashboardsWindow::new(id, window, cx)));
        if let Ok((any, view)) = opened {
            cx.set_global(Handle(Some((any, view.downgrade()))));
        }
    });
}

/// "Add to dashboard" of a chart in the SQL editor.
pub fn add(kind: DriverKind, tile: Tile, window: &mut Window, cx: &mut App) {
    if let Err(e) = Tile::check(kind, &tile.sql) {
        return prompt::error("Add to dashboard", &format!("{e:#}"), window, cx);
    }
    prompt::ask("Add to dashboard", "Title of the chart", "", false, window, cx, move |title, window, cx| {
        let tile = Tile { title: title.trim().to_string(), ..tile.clone() };
        let names: Vec<(String, String)> = cx.global::<Store>().0.list.iter().map(|d| (d.id.clone(), d.name.clone())).collect();
        if names.is_empty() {
            let dash = Dashboard { name: "My dashboard".into(), tiles: vec![tile], ..Default::default() };
            let id = dash.id.clone();
            change(window, cx, |s| s.list.push(dash));
            return show(Some(id), cx);
        }
        let item = |label: String, icon| PickerItem { label, detail: String::new(), icon };
        let mut items: Vec<PickerItem> = names.iter().map(|(_, n)| item(n.clone(), IconName::LayoutDashboard)).collect();
        items.push(item("New dashboard".into(), IconName::Plus));
        // After the title's dialog has closed.
        window.defer(cx, move |window, cx| {
            picker::open("Which dashboard?", "Search...", items, window, cx, move |i, window, cx| {
                let tile = tile.clone();
                let id = names.get(i).map(|(id, _)| id.clone());
                let mut shown = id.clone();
                change(window, cx, |s| match id.and_then(|id| s.find(&id)) {
                    Some(d) => d.tiles.push(tile),
                    None => {
                        let dash = Dashboard { name: format!("Dashboard {}", s.list.len() + 1), tiles: vec![tile], ..Default::default() };
                        shown = Some(dash.id.clone());
                        s.list.push(dash);
                    }
                });
                show(shown, cx);
            });
        });
    });
}

/// What a tile shows now.
#[derive(Default)]
struct Shown {
    view: Option<Entity<ChartView>>,
    result: Option<Arc<QueryResult>>,
    loading: bool,
    at: Option<String>,
}

type Sessions = Arc<Mutex<HashMap<(String, String), Arc<Session>>>>;

struct DashboardsWindow {
    /// So that shortcuts reach this window before anything in it is clicked.
    focus: FocusHandle,
    current: Option<String>,
    shown: HashMap<String, Shown>,
    /// The dashboards' own connections, which only read.
    sessions: Sessions,
    /// Minutes since the last refresh by the clock.
    waited: u32,
    _tick: Task<()>,
    _subs: Vec<Subscription>,
}

impl DashboardsWindow {
    fn new(id: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                let alive = this.update_in(cx, |v, window, cx| {
                    v.waited += 1;
                    let every = v.dashboard(cx).map(|d| d.refresh_minutes).unwrap_or(0);
                    if every > 0 && v.waited >= every {
                        v.refresh(window, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        let subs = vec![
            cx.observe_global::<Store>(|_, cx| cx.notify()),
            window.observe_window_appearance(|window, cx| crate::theme::apply(Some(window), cx)),
        ];
        let first = cx.global::<Store>().0.list.first().map(|d| d.id.clone());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self { focus, current: None, shown: HashMap::new(), sessions: Sessions::default(), waited: 0, _tick: tick, _subs: subs };
        if let Some(id) = id.or(first) {
            this.select(id, window, cx);
        }
        this
    }

    fn dashboard<'a>(&self, cx: &'a App) -> Option<&'a Dashboard> {
        let id = self.current.as_ref()?;
        cx.global::<Store>().0.list.iter().find(|d| d.id == *id)
    }

    fn select(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.current = Some(id);
        self.refresh(window, cx);
    }

    /// Reads every chart of the open dashboard again.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.waited = 0;
        let tiles = self.dashboard(cx).map(|d| d.tiles.clone()).unwrap_or_default();
        for t in tiles {
            self.load(t, window, cx);
        }
        cx.notify();
    }

    fn load(&mut self, tile: Tile, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown.entry(tile.id.clone()).or_default();
        if shown.loading {
            return;
        }
        shown.loading = true;
        let state = AppState::get(cx);
        // An open workspace has the password that was typed for it.
        let config = state.sessions.get(&tile.connection_id).map(|s| s.config.clone()).or_else(|| state.store.resolve(&tile.connection_id));
        let sessions = self.sessions.clone();
        let id = tile.id.clone();
        let query = tile.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                let Some(config) = config else { anyhow::bail!("Its connection was deleted.") };
                if config.password.is_none() && !config.save_password && !config.driver.is_file_based() {
                    anyhow::bail!("{} asks for its password every time. Open that connection, then refresh.", config.display_name());
                }
                let key = (config.id.clone(), query.database.clone());
                // One query at a time per connection, as they share its schema.
                let mut open = sessions.lock().await;
                let session = match open.get(&key) {
                    Some(s) => s.clone(),
                    None => {
                        let database = if query.database.is_empty() || config.driver.is_file_based() { config.database.clone() } else { query.database.clone() };
                        let s = Session::connect(quarry_core::ConnectionConfig { database, ..config }).await?;
                        open.insert(key.clone(), s.clone());
                        s
                    }
                };
                let read = async {
                    if let Some(schema) = query.schema.as_ref().filter(|s| session.schema().as_ref() != Some(s)) {
                        session.use_schema(schema).await?;
                    }
                    session.read(&query.sql, Some(ROWS)).await
                };
                let r = match tokio::time::timeout(Duration::from_secs(60), read).await {
                    Ok(r) => r,
                    Err(_) => Err(anyhow::anyhow!("The query took more than a minute, so it was stopped.")),
                };
                if r.is_err() {
                    // Perhaps the connection is gone: the next refresh opens another.
                    open.remove(&key);
                }
                r
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                let spec = cx.global::<Store>().0.list.iter().flat_map(|d| &d.tiles).find(|t| t.id == id).map(|t| t.spec.clone()).unwrap_or(tile.spec);
                let shown = v.shown.entry(id).or_default();
                shown.loading = false;
                shown.at = Some(Local::now().format("%H:%M").to_string());
                match r {
                    Ok(r) => {
                        shown.view = Some(cx.new(|_| ChartView::new(&r, &spec, Some(ROWS))));
                        shown.result = Some(Arc::new(r));
                    }
                    Err(e) => {
                        shown.view = Some(cx.new(|_| ChartView::failed(format!("{e:#}"))));
                        shown.result = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit_tile(&mut self, tile: &str, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<Tile>, usize)) {
        let Some(id) = self.current.clone() else { return };
        change(window, cx, |s| {
            if let Some(d) = s.find(&id) {
                if let Some(i) = d.tiles.iter().position(|t| t.id == tile) {
                    f(&mut d.tiles, i);
                }
            }
        });
        cx.notify();
    }

    fn set_spec(&mut self, tile: &str, spec: ChartSpec, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.get_mut(tile) {
            if let Some(r) = shown.result.clone() {
                shown.view = Some(cx.new(|_| ChartView::new(&r, &spec, Some(ROWS))));
            }
        }
        self.edit_tile(tile, window, cx, |tiles, i| tiles[i].spec = spec);
    }

    /// Dialog with the chart's menus.
    fn set_up(&mut self, tile: &Tile, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::WindowExt as _;
        let Some(result) = self.shown.get(&tile.id).and_then(|s| s.result.clone()) else {
            return prompt::info("Set up the chart", "Its query has not returned rows yet.", window, cx);
        };
        let columns: Vec<String> = result.columns.iter().map(|c| c.name.clone()).collect();
        let numeric = numeric_columns(&result);
        let (this, id) = (cx.entity().downgrade(), tile.id.clone());
        window.open_dialog(cx, move |dialog, _, cx| {
            let spec = cx.global::<Store>().0.list.iter().flat_map(|d| &d.tiles).find(|t| t.id == id).map(|t| t.spec.clone()).unwrap_or_default();
            let (this, id) = (this.clone(), id.clone());
            dialog.title("Set up the chart").w(px(560.)).child(crate::charts::setup(&spec, &columns, &numeric, cx, move |spec, window, cx| {
                let _ = this.update(cx, |v, cx| v.set_spec(&id, spec, window, cx));
            }))
        });
    }

    /// Opens a chart's query in an SQL editor of its connection.
    fn open_query(&mut self, tile: &Tile, window: &mut Window, cx: &mut Context<Self>) {
        let state = AppState::get(cx);
        let sessions = state.sessions.clone();
        let Some(config) = state.sessions.get(&tile.connection_id).map(|s| s.config.clone()).or_else(|| state.store.resolve(&tile.connection_id)) else {
            return prompt::error("Open the query", "Its connection was deleted.", window, cx);
        };
        let (title, sql) = (tile.title.clone(), tile.sql.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                Ok(match sessions.get(&config.id) {
                    Some(s) => s,
                    None => sessions.connect(config).await?,
                })
            })
            .await;
            let _ = this.update_in(cx, |_, window, cx| match r {
                Ok(s) => crate::workspace::open_script(s, title, sql, cx),
                Err(e) => prompt::error("Open the query", &format!("{e:#}"), window, cx),
            });
        })
        .detach();
    }

    fn render_tile(&self, tile: &Tile, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette().clone();
        let shown = self.shown.get(&tile.id);
        let this = cx.entity().downgrade();
        let t = tile.clone();
        let menu = Button::new(SharedString::from(format!("m-{}", tile.id))).icon(IconName::Ellipsis).xsmall().ghost().dropdown_menu(move |menu, _, _| {
            type Act = fn(&mut DashboardsWindow, &Tile, &mut Window, &mut Context<DashboardsWindow>);
            let entries: [(&'static str, Act); 8] = [
                ("Refresh", |v, t, window, cx| v.load(t.clone(), window, cx)),
                ("Set up the chart...", |v, t, window, cx| v.set_up(t, window, cx)),
                ("Open the query", |v, t, window, cx| v.open_query(t, window, cx)),
                ("Rename...", |_, t, window, cx| {
                    let (this, id) = (cx.entity().downgrade(), t.id.clone());
                    prompt::ask("Rename", "Title of the chart", &t.title, false, window, cx, move |title, window, cx| {
                        let _ = this.update(cx, |v, cx| v.edit_tile(&id, window, cx, |tiles, i| tiles[i].title = title.trim().into()));
                    });
                }),
                ("Whole or half width", |v, t, window, cx| v.edit_tile(&t.id, window, cx, |tiles, i| tiles[i].wide = !tiles[i].wide)),
                ("Move earlier", |v, t, window, cx| v.edit_tile(&t.id, window, cx, |tiles, i| if i > 0 { tiles.swap(i, i - 1) })),
                ("Move later", |v, t, window, cx| v.edit_tile(&t.id, window, cx, |tiles, i| if i + 1 < tiles.len() { tiles.swap(i, i + 1) })),
                ("Remove...", |_, t, window, cx| {
                    let (this, id) = (cx.entity().downgrade(), t.id.clone());
                    prompt::confirm("Remove the chart", &format!("\"{}\" leaves this dashboard. The database is not touched.", t.title), "Remove", window, cx, move |window, cx| {
                        let _ = this.update(cx, |v, cx| v.edit_tile(&id, window, cx, |tiles, i| drop(tiles.remove(i))));
                    });
                }),
            ];
            entries.into_iter().fold(menu, |menu, (label, act)| {
                let (this, t) = (this.clone(), t.clone());
                menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |v, cx| act(v, &t, window, cx));
                }))
            })
        });
        let connection = AppState::get(cx).store.find(&tile.connection_id).map(|c| c.display_name()).unwrap_or_default();
        let when = match shown {
            Some(Shown { loading: true, .. }) | None => "reading...".to_string(),
            Some(Shown { at: Some(at), .. }) => format!("at {at}"),
            _ => String::new(),
        };
        v_flex()
            .h(px(300.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(p.window)
            .surface(&p)
            .framed(&p, false)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w(px(0.)).truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(if tile.title.is_empty() { "Untitled".into() } else { tile.title.clone() }))
                    .child(div().text_size(px(11.)).text_color(p.secondary_text).child(format!("{connection}, {when}")))
                    .child(menu),
            )
            .child(div().flex_1().min_h(px(0.)).children(shown.and_then(|s| s.view.clone())))
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let list: Vec<(String, String)> = cx.global::<Store>().0.list.iter().map(|d| (d.id.clone(), d.name.clone())).collect();
        v_flex()
            .w(px(200.))
            .h_full()
            .flex_shrink_0()
            .p(px(8.))
            .gap(px(2.))
            .bg(p.sidebar)
            .surface(&p)
            .border_r_1()
            .border_color(p.separator)
            .child(v_flex().id("list").flex_1().min_h(px(0.)).overflow_y_scroll().gap(px(2.)).children(list.into_iter().map(|(id, name)| {
                let selected = self.current.as_ref() == Some(&id);
                let fg = if selected { p.selection_text } else { p.text };
                h_flex()
                    .id(SharedString::from(id.clone()))
                    .h(px(30.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .gap(px(8.))
                    .rounded(px(5.))
                    .text_size(UI_TEXT)
                    .text_color(fg)
                    .when(selected, |d| d.bg(p.selection).tinted(&p))
                    .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                    .child(icon(IconName::LayoutDashboard, 14., if selected { fg } else { p.accent }))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(name))
                    .on_click(cx.listener(move |v, _, window, cx| v.select(id.clone(), window, cx)))
            })))
            .child(Button::new("new").label("New dashboard...").small().outline().on_click(cx.listener(|_, _, window, cx| {
                let this = cx.entity().downgrade();
                prompt::ask("New dashboard", "Name", "", false, window, cx, move |name, window, cx| {
                    let dash = Dashboard { name: name.trim().into(), ..Default::default() };
                    let id = dash.id.clone();
                    change(window, cx, |s| s.list.push(dash));
                    let _ = this.update(cx, |v, cx| v.select(id, window, cx));
                });
            })))
    }

    fn render_head(&self, dash: &Dashboard, cx: &mut Context<Self>) -> impl IntoElement {
        let every = dash.refresh_minutes;
        let text = |m: u32| match m {
            0 => "Only when asked".to_string(),
            1 => "Every minute".into(),
            60 => "Every hour".into(),
            m => format!("Every {m} minutes"),
        };
        let (this, id) = (cx.entity().downgrade(), dash.id.clone());
        let (name, id2, id3) = (dash.name.clone(), dash.id.clone(), dash.id.clone());
        let busy = dash.tiles.iter().any(|t| self.shown.get(&t.id).is_some_and(|s| s.loading));
        h_flex()
            .flex_shrink_0()
            .gap(px(8.))
            .child(div().flex_1().min_w(px(0.)).truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(dash.name.clone()))
            .child(Button::new("every").label(format!("Refresh: {}", text(every).to_lowercase())).small().outline().dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                EVERY.iter().fold(menu, |menu, m| {
                    let (id, m, this) = (id.clone(), *m, this.clone());
                    menu.item(PopupMenuItem::new(text(m)).checked(m == every).on_click(move |_, window, cx| {
                        change(window, cx, |s| {
                            if let Some(d) = s.find(&id) {
                                d.refresh_minutes = m;
                            }
                        });
                        let _ = this.update(cx, |v, _| v.waited = 0);
                    }))
                })
            }))
            .child(Button::new("refresh").label("Refresh now").small().outline().loading(busy).disabled(busy).on_click(cx.listener(|v, _, window, cx| v.refresh(window, cx))))
            .child(Button::new("rename").label("Rename...").small().ghost().on_click(move |_, window, cx| {
                let id = id2.clone();
                prompt::ask("Rename", "Name of the dashboard", &name, false, window, cx, move |name, window, cx| {
                    change(window, cx, |s| {
                        if let Some(d) = s.find(&id) {
                            d.name = name.trim().into();
                        }
                    });
                });
            }))
            .child(Button::new("delete").label("Delete...").small().ghost().on_click(cx.listener(move |_, _, window, cx| {
                let (id, this) = (id3.clone(), cx.entity().downgrade());
                prompt::confirm("Delete the dashboard", "Its charts go too. The databases are not touched.", "Delete", window, cx, move |window, cx| {
                    change(window, cx, |s| s.list.retain(|d| d.id != id));
                    let _ = this.update(cx, |v, cx| {
                        v.current = None;
                        if let Some(first) = cx.global::<Store>().0.list.first().map(|d| d.id.clone()) {
                            v.select(first, window, cx);
                        }
                        cx.notify();
                    });
                });
            })))
    }
}

impl Render for DashboardsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let dash = self.dashboard(cx).cloned();
        let body = match &dash {
            None => placeholder("A dashboard holds charts of your queries. Run a query, choose Chart, then Add to dashboard.", cx).into_any_element(),
            Some(d) => v_flex()
                .size_full()
                .p(px(16.))
                .gap(px(12.))
                .child(self.render_head(d, cx))
                .child(if d.tiles.is_empty() {
                    placeholder("No charts yet. Run a query, choose Chart, then Add to dashboard.", cx).into_any_element()
                } else {
                    // Two to a row; a wide one has a row of its own.
                    let mut rows: Vec<Vec<&Tile>> = vec![];
                    for t in &d.tiles {
                        match rows.last_mut() {
                            Some(row) if !t.wide && row.len() == 1 && !row[0].wide => row.push(t),
                            _ => rows.push(vec![t]),
                        }
                    }
                    v_flex()
                        .id("tiles")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .gap(px(12.))
                        .children(rows.into_iter().map(|row| {
                            let alone = row.len() == 1 && !row[0].wide;
                            h_flex()
                                .flex_shrink_0()
                                .gap(px(12.))
                                .children(row.into_iter().map(|t| div().flex_1().min_w(px(0.)).child(self.render_tile(t, cx))))
                                .when(alone, |d| d.child(div().flex_1()))
                        }))
                        .into_any_element()
                })
                .into_any_element(),
        };
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .bg(p.window)
            .surface(&p)
            .text_color(p.text)
            .child(TitleBar::new().bg(p.window).border_color(p.separator).child(div().text_size(UI_TEXT).child("Dashboards")))
            .child(h_flex().flex_1().min_h(px(0.)).items_start().child(self.render_list(cx)).child(div().flex_1().min_w(px(0.)).h_full().bg(p.window_secondary).surface(&p).child(body)))
    }
}
