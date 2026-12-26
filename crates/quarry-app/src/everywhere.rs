//! The dialog that runs a query on several databases at once (see
//! `quarry_core::everywhere`).

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::Session;
use quarry_core::everywhere::Place;

use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, UI_TEXT};

struct Group {
    title: &'static str,
    /// What a place is remembered by, and the place.
    places: Vec<(String, Place)>,
}

struct View {
    groups: Vec<Group>,
    chosen: HashSet<String>,
    search: Entity<InputState>,
    loading: bool,
    error: Option<String>,
    run: Rc<dyn Fn(Vec<Place>, HashSet<String>, &mut Window, &mut App)>,
    _sub: Subscription,
}

/// `chosen`: what was ticked the last time. `run` gets the places and what to
/// remember.
pub fn open(session: Arc<Session>, chosen: HashSet<String>, window: &mut Window, cx: &mut App, run: impl Fn(Vec<Place>, HashSet<String>, &mut Window, &mut App) + 'static) {
    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search..."));
    // Other saved connections of the same engine. One that is open has the
    // password that was typed for it.
    let state = AppState::get(cx);
    let others = state
        .store
        .list
        .connections
        .iter()
        .filter(|c| c.driver == session.kind() && c.id != session.config.id)
        .filter_map(|c| state.sessions.get(&c.id).map(|s| s.config.clone()).or_else(|| state.store.resolve(&c.id)))
        .map(|c| (format!("c:{}", c.id), Place { name: c.display_name(), config: c, schema: None }))
        .collect();
    let mut groups = vec![Group { title: "Other connections", places: others }];
    if session.kind().is_file_based() {
        let here = Place { name: session.config.display_name(), config: session.config.clone(), schema: None };
        groups.insert(0, Group { title: "This connection", places: vec![("here".into(), here)] });
    }
    let loading = !session.kind().is_file_based();
    let view = cx.new(|cx| {
        let _sub = cx.subscribe(&search, |_: &mut View, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        });
        View { groups, chosen, search, loading, error: None, run: Rc::new(run), _sub }
    });
    if loading {
        let v = view.downgrade();
        cx.spawn(async move |cx| {
            let r = db(async move {
                let mut out = vec![];
                // Only there does a schema stay chosen for the queries that follow.
                if session.kind().is_postgres() {
                    let schemas = session.list_schemas().await?;
                    if schemas.len() > 1 {
                        out.push(Group { title: "Schemas of this database", places: schemas.iter().map(|s| (format!("s:{s}"), session.place_in(s))).collect() });
                    }
                }
                let databases = session.list_databases().await?;
                out.push(Group { title: "Databases on this server", places: databases.iter().map(|d| (format!("d:{d}"), session.place(d))).collect() });
                Ok(out)
            })
            .await;
            let _ = v.update(cx, |v, cx| {
                v.loading = false;
                match r {
                    Ok(groups) => _ = v.groups.splice(0..0, groups),
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
    window.open_dialog(cx, move |dialog, _, _| dialog.title("Run on several databases").w(px(460.)).child(view.clone()));
}

impl View {
    fn picked(&self) -> Vec<Place> {
        self.groups.iter().flat_map(|g| &g.places).filter(|p| self.chosen.contains(&p.0)).map(|p| p.1.clone()).collect()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let q = self.search.read(cx).value().trim().to_lowercase();
        let n = self.picked().len();
        let mut rows: Vec<AnyElement> = vec![];
        for (gi, g) in self.groups.iter().enumerate() {
            let shown: Vec<&(String, Place)> = g.places.iter().filter(|x| q.is_empty() || x.1.name.to_lowercase().contains(&q)).collect();
            if shown.is_empty() {
                continue;
            }
            let all = shown.iter().all(|x| self.chosen.contains(&x.0));
            let ids: Vec<String> = shown.iter().map(|x| x.0.clone()).collect();
            rows.push(
                h_flex()
                    .pt(px(8.))
                    .child(div().flex_1().text_color(p.secondary_text).child(g.title))
                    .child(Button::new(("every-all", gi)).label(if all { "None" } else { "All" }).xsmall().ghost().on_click(cx.listener(move |v, _, _, cx| {
                        for id in &ids {
                            if all { v.chosen.remove(id) } else { v.chosen.insert(id.clone()) };
                        }
                        cx.notify();
                    })))
                    .into_any_element(),
            );
            rows.extend(shown.into_iter().map(|(id, place)| {
                let key = id.clone();
                Checkbox::new(SharedString::from(id.clone()))
                    .label(place.name.clone())
                    .checked(self.chosen.contains(id))
                    .on_click(cx.listener(move |v, on: &bool, _, cx| {
                        if *on { v.chosen.insert(key.clone()) } else { v.chosen.remove(&key) };
                        cx.notify();
                    }))
                    .into_any_element()
            }));
        }
        let none = rows.is_empty() && !self.loading;
        v_flex()
            .gap(px(10.))
            .text_size(UI_TEXT)
            .text_color(p.text)
            .child(div().text_color(p.secondary_text).child("The rows come back as one result, with the name of the database first. Only a query that reads can run this way."))
            .child(Input::new(&self.search).small().cleanable(true))
            .child(v_flex().id("every-list").max_h(px(360.)).overflow_y_scroll().gap(px(7.)).children(rows).when(none, |d| {
                d.child(div().text_color(p.secondary_text).child(if q.is_empty() { "There is no other database of this kind among your connections." } else { "Nothing has that name." }))
            }))
            .when(self.loading, |d| d.child(h_flex().gap(px(8.)).text_color(p.secondary_text).child(Spinner::new().small()).child("Asking the server for its databases...")))
            .children(self.error.clone().map(|e| div().text_color(p.danger).child(e)))
            .child(
                h_flex().justify_end().child(
                    Button::new("every-run").label(if n == 0 { "Run".into() } else { format!("Run on {n}") }).small().primary().disabled(n == 0).on_click(cx.listener(|v, _, window, cx| {
                        let (run, places, chosen) = (v.run.clone(), v.picked(), v.chosen.clone());
                        window.close_dialog(cx);
                        window.defer(cx, move |window, cx| run(places, chosen, window, cx));
                    })),
                ),
            )
    }
}
