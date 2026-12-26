//! "Which database?": a connection, its database and its schema, opened in a
//! session of its own so a job never disturbs the tabs of an open workspace.

use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::{ConnTag, ConnectionConfig, DriverKind, Session};

use crate::prompt;
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, UI_TEXT};

pub enum EndpointEvent {
    /// Another database is chosen, or it is now open.
    Changed,
}

enum State {
    Empty,
    Opening,
    Open(Arc<Session>),
    Failed(String),
}

pub struct Endpoint {
    label: &'static str,
    /// Offers a new, empty SQLite file.
    can_create: bool,
    connection: Option<ConnectionConfig>,
    databases: Vec<String>,
    schemas: Vec<String>,
    schema: Option<String>,
    state: State,
    /// Counts openings, so a slow one that was replaced is ignored.
    opening: usize,
}

impl EventEmitter<EndpointEvent> for Endpoint {}

/// A button that shows the current choice and opens the list of them.
pub fn dropdown(id: impl Into<ElementId>, current: String, items: Vec<String>, pick: impl Fn(usize, &mut Window, &mut App) + Clone + 'static) -> impl IntoElement {
    Button::new(id).label(current).small().outline().dropdown_caret(true).disabled(items.is_empty()).dropdown_menu(move |menu, _, _| {
        items.iter().enumerate().fold(menu.max_h(px(360.)).scrollable(true), |menu, (i, item)| {
            let pick = pick.clone();
            menu.item(PopupMenuItem::new(item.clone()).on_click(move |_, window, cx| pick(i, window, cx)))
        })
    })
}

impl Endpoint {
    pub fn new(label: &'static str, can_create: bool) -> Self {
        Self { label, can_create, connection: None, databases: vec![], schemas: vec![], schema: None, state: State::Empty, opening: 0 }
    }

    pub fn session(&self) -> Option<Arc<Session>> {
        match &self.state {
            State::Open(s) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn schema(&self) -> Option<String> {
        self.schema.clone()
    }

    /// "Shop (public)", for sentences about it.
    pub fn name(&self) -> String {
        let Some(c) = &self.connection else { return "nothing".into() };
        let mut parts = vec![];
        if let Some(s) = self.session().filter(|_| !c.driver.is_file_based()) {
            parts.push(s.database());
        }
        parts.extend(self.schema.clone());
        if parts.is_empty() { c.display_name() } else { format!("{} ({})", c.display_name(), parts.join(", ")) }
    }

    pub fn is_production(&self) -> bool {
        self.connection.as_ref().is_some_and(|c| c.tag == ConnTag::Production)
    }

    /// Whether both are the same place, where a job must not write.
    pub fn same_place(&self, other: &Endpoint) -> bool {
        let (Some(a), Some(b)) = (&self.connection, &other.connection) else { return false };
        let (Some(x), Some(y)) = (self.session(), other.session()) else { return false };
        let server = if a.driver.is_file_based() { a.file_path == b.file_path } else { (&a.host, a.port_or_default()) == (&b.host, b.port_or_default()) };
        a.driver == b.driver && server && x.database() == y.database() && self.schema == other.schema
    }

    fn choose(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        // An open workspace has the password that was typed for it.
        let state = AppState::get(cx);
        let Some(config) = state.sessions.get(&id).map(|s| s.config.clone()).or_else(|| state.store.resolve(&id)) else { return };
        if config.password.is_none() && !config.save_password && !config.driver.is_file_based() {
            let this = cx.entity().downgrade();
            prompt::ask("Password", &format!("Enter the password for {}", config.display_name()), "", true, window, cx, move |pw, window, cx| {
                let config = ConnectionConfig { password: Some(pw), ..config.clone() };
                let _ = this.update(cx, |e, cx| e.open(config, window, cx));
            });
            return;
        }
        self.open(config, window, cx);
    }

    fn open(&mut self, config: ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        self.connection = Some(config.clone());
        self.state = State::Opening;
        self.schema = None;
        self.schemas.clear();
        self.opening += 1;
        let turn = self.opening;
        cx.emit(EndpointEvent::Changed);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                let s = Session::connect(config).await?;
                let databases = if s.kind().is_file_based() { vec![] } else { s.list_databases().await.unwrap_or_default() };
                let schemas = s.list_schemas().await.unwrap_or_default();
                Ok((s, databases, schemas))
            })
            .await;
            let _ = this.update(cx, |e, cx| {
                if e.opening != turn {
                    return;
                }
                match r {
                    Ok((s, databases, schemas)) => {
                        (e.databases, e.schemas, e.schema) = (databases, schemas, s.schema());
                        e.state = State::Open(s);
                    }
                    Err(err) => e.state = State::Failed(format!("{err:#}")),
                }
                cx.emit(EndpointEvent::Changed);
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_schema(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.session() else { return };
        self.schema = Some(name.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { s.use_schema(&name).await }).await;
            let _ = this.update(cx, |e, cx| {
                if let Err(err) = r {
                    e.state = State::Failed(format!("{err:#}"));
                }
                cx.emit(EndpointEvent::Changed);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A new SQLite file, saved as a connection, for a copy to go into.
    fn create_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_new_path(&crate::backup::home(), Some("copy.db"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let _ = this.update_in(cx, |e, window, cx| {
                if path.exists() && std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
                    return prompt::error("New SQLite file", "That file is already there. Choose a new name, so nothing in it is lost.", window, cx);
                }
                if let Err(err) = std::fs::File::create(&path) {
                    return prompt::error("New SQLite file", &err.to_string(), window, cx);
                }
                let mut c = ConnectionConfig::new(DriverKind::Sqlite);
                c.name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                c.file_path = path.to_string_lossy().into_owned();
                cx.update_global::<AppState, _>(|s, _| {
                    let _ = s.store.upsert(c.clone());
                });
                e.open(c, window, cx);
            });
        })
        .detach();
    }
}

impl Render for Endpoint {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let list: Vec<ConnectionConfig> = AppState::get(cx).store.list.connections.iter().filter(|c| c.driver.is_relational()).cloned().collect();
        let this = cx.entity().downgrade();
        let names: Vec<String> = list.iter().map(|c| format!("{}  ({})", c.display_name(), c.driver.label())).collect();
        let ids: Vec<String> = list.iter().map(|c| c.id.clone()).collect();
        let current = self.connection.as_ref().map(|c| c.display_name()).unwrap_or_else(|| if ids.is_empty() { "No SQL connections yet" } else { "Choose a connection" }.into());
        let database = self.session().map(|s| s.database()).unwrap_or_default();
        let (t1, t2, t3) = (this.clone(), this.clone(), this);
        let (databases, schemas) = (self.databases.clone(), self.schemas.clone());
        let config = self.connection.clone();
        let line = match &self.state {
            State::Opening => Some(("Opening...".to_string(), p.secondary_text)),
            State::Failed(e) => Some((e.clone(), p.danger)),
            State::Open(s) => Some((format!("{} {}", s.kind().label(), s.server_version), p.secondary_text)),
            State::Empty => None,
        };
        v_flex()
            .gap(px(4.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().w(px(120.)).flex_shrink_0().text_size(UI_TEXT).child(self.label))
                    .child(dropdown("connection", current, names, move |i, window, cx| {
                        let _ = t1.update(cx, |e, cx| e.choose(ids[i].clone(), window, cx));
                    }))
                    .when(!databases.is_empty(), |d| {
                        d.child(dropdown("database", database, databases.clone(), move |i, window, cx| {
                            let Some(c) = config.clone() else { return };
                            let c = ConnectionConfig { database: databases[i].clone(), ..c };
                            let _ = t2.update(cx, |e, cx| e.open(c, window, cx));
                        }))
                    })
                    .when(!schemas.is_empty(), |d| {
                        d.child(dropdown("schema", self.schema.clone().unwrap_or_default(), schemas.clone(), move |i, window, cx| {
                            let _ = t3.update(cx, |e, cx| e.choose_schema(schemas[i].clone(), window, cx));
                        }))
                    })
                    .when(self.can_create, |d| {
                        d.child(Button::new("new-file").label("New SQLite file...").small().on_click(cx.listener(|e, _, window, cx| e.create_file(window, cx))))
                    }),
            )
            .children(line.map(|(text, color)| h_flex().gap(px(8.)).child(div().w(px(120.)).flex_shrink_0()).child(div().flex_1().min_w(px(0.)).text_size(px(11.)).text_color(color).child(text))))
    }
}
