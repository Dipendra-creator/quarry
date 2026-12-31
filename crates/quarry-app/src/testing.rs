//! "Just for testing": pick a database, and Quarry starts a small one with
//! made-up data to try the app with. The work is in `quarry_core::testing`.

use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::testing::{self, Found, LOGIN, Overview, Plan, Progress, State};
use quarry_core::{ConnectionConfig, DriverKind};
use tokio::sync::mpsc;

use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::tools::{hint, section};
use crate::widgets::{driver_badge, elapsed, icon, tick};
use crate::{prompt, welcome, workspace};

pub struct Testing {
    kind: DriverKind,
    /// What there is. `None` until Docker has answered.
    there: Option<Overview>,
    /// The user accepted the terms of the image that has some.
    agreed: bool,
    work: Option<Work>,
    error: Option<String>,
    focus: FocusHandle,
}

struct Work {
    kind: DriverKind,
    says: SharedString,
    since: Instant,
    /// While it can be stopped half-way.
    task: Option<tokio::task::AbortHandle>,
}

impl Drop for Testing {
    /// Closing the window gives up on what is being made, as Cancel does.
    fn drop(&mut self) {
        if let Some((kind, task)) = self.work.as_mut().and_then(|w| Some((w.kind, w.task.take()?))) {
            task.abort();
            quarry_core::runtime().spawn(testing::discard(kind));
        }
    }
}

#[derive(Clone, Default)]
struct TestingWindow(Option<(AnyWindowHandle, WeakEntity<Testing>)>);
impl Global for TestingWindow {}

/// Looks for Docker without holding anything up, then runs `found` if it is installed.
pub fn if_docker<T: 'static>(cx: &mut Context<T>, found: impl FnOnce(&mut T, &mut Context<T>) + 'static) {
    let look = cx.background_executor().spawn(async { testing::has_docker() });
    cx.spawn(async move |this, cx| {
        if look.await {
            let _ = this.update(cx, |this, cx| {
                found(this, cx);
                cx.notify();
            });
        }
    })
    .detach();
}

/// Opens the window, at `kind` if one is given.
pub fn open(kind: Option<DriverKind>, cx: &mut App) {
    show(kind, false, cx);
}

/// Opens a testing database that was made before: right away when it runs,
/// else in the window, which starts it.
pub fn connect(kind: DriverKind, cx: &mut App) {
    show(Some(kind), true, cx);
}

fn show(kind: Option<DriverKind>, start: bool, cx: &mut App) {
    if let Some((handle, view)) = cx.try_global::<TestingWindow>().cloned().unwrap_or_default().0 {
        let shown = handle.update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |v, cx| v.turn_to(kind, start, window, cx)).is_ok()
        });
        if shown.unwrap_or(false) {
            return;
        }
    }
    let size = size(px(780.), px(640.));
    let options = WindowOptions { is_resizable: false, ..crate::widgets::window_options("Just for testing", size, size, cx) };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let mut v = Testing { kind: DriverKind::Postgres, there: None, agreed: false, work: None, error: None, focus };
            v.turn_to(kind, start, window, cx);
            v.look(cx);
            v
        })
    });
    if let Ok((any, view)) = opened {
        cx.set_global(TestingWindow(Some((any, view.downgrade()))));
    }
}

/// Removes a testing database and its connection, after asking.
pub fn ask_remove(kind: DriverKind, window: &mut Window, cx: &mut App) {
    let name = kind.label();
    let text = format!("This deletes the {name} test database with everything in it, and its connection. Nothing else on this computer is touched, and what Docker downloaded for it stays.");
    prompt::confirm("Remove the test database", &text, "Remove", window, cx, move |window, cx| {
        workspace::close_connection(testing::connection_id(kind), cx);
        window
            .spawn(cx, async move |cx| {
                let r = db(testing::remove(kind)).await;
                let _ = cx.update(|window, cx| {
                    match r {
                        Ok(()) => cx.update_global::<AppState, _>(|s, _| {
                            let _ = s.store.remove(&testing::connection_id(kind));
                        }),
                        Err(e) => prompt::error("Could not remove it", &format!("{e:#}"), window, cx),
                    }
                    refresh(cx);
                });
            })
            .detach();
    });
}

/// Looks again at what there is, if the window is open.
fn refresh(cx: &mut App) {
    if let Some(view) = cx.try_global::<TestingWindow>().and_then(|w| w.0.as_ref()).and_then(|w| w.1.upgrade()) {
        view.update(cx, |v, cx| v.look(cx));
    }
}

/// Saves the connection, or gives the saved one its new port. Returns it as it
/// is saved, with what the user may have changed.
fn save(config: ConnectionConfig, cx: &mut App) -> anyhow::Result<ConnectionConfig> {
    cx.update_global::<AppState, _>(|s, _| {
        let saved = s.store.find(&config.id).cloned();
        if saved.as_ref().is_none_or(|c| c.port != config.port) {
            // The password is always the same, so it need not go to the keychain.
            s.store.upsert(ConnectionConfig { port: config.port, password: None, ..saved.unwrap_or_else(|| config.clone()) })?;
        }
        Ok(s.store.resolve(&config.id).unwrap_or(config))
    })
}

impl Testing {
    fn turn_to(&mut self, kind: Option<DriverKind>, start: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        if let Some(kind) = kind.filter(|k| *k != self.kind) {
            (self.kind, self.error, self.agreed) = (kind, None, false);
        }
        if start {
            self.go(window, cx);
        }
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = db(async { Ok(testing::overview().await) }).await;
            let _ = this.update(cx, |v, cx| {
                match r {
                    Ok(o) => v.there = Some(o),
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn found(&self, kind: DriverKind) -> Option<&Found> {
        self.there.as_ref()?.found.iter().find(|f| f.kind == kind)
    }

    /// Whether the terms of the chosen image still have to be accepted.
    fn needs_agreement(&self) -> bool {
        let made = self.found(self.kind).is_some_and(|f| f.state != State::Unfinished);
        !made && !self.agreed && testing::recipe(self.kind).is_some_and(|r| r.license.is_some())
    }

    fn begin(&mut self, says: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = None;
        self.work = Some(Work { kind: self.kind, says: says.into(), since: Instant::now(), task: None });
        tick(cx, |v: &Self| v.work.is_some());
        cx.notify();
    }

    /// Finds out what it takes, asks about the port if it has to, and does it.
    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let kind = self.kind;
        self.begin("Looking...", cx);
        cx.spawn_in(window, async move |this, cx| {
            let r = db(testing::plan(kind)).await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.work = None;
                match r {
                    Err(e) => v.error = Some(format!("{e:#}")),
                    // The terms are on the screen, with a box to tick.
                    Ok(Plan::Make { .. }) if v.needs_agreement() => {}
                    Ok(plan) => match &plan {
                        Plan::Make { port, taken: Some(taken) } => v.ask_port(*port, taken.clone(), plan.clone(), window, cx),
                        _ => v.run(plan, window, cx),
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_port(&mut self, port: u16, taken: testing::Taken, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        let who = match taken.by {
            Some(kind) => format!("your {} test database", kind.label()),
            None => "something else on this computer".into(),
        };
        let mut text = format!("Port {} is already used by {who}. Port {port} is free. Can the test database use {port}?", taken.port);
        if taken.again {
            text.push_str("\n\nFor that it has to be made again, so what you changed in it is lost.");
        }
        let this = cx.entity().downgrade();
        prompt::confirm(&format!("Port {} is taken", taken.port), &text, &format!("Use {port}"), window, cx, move |window, cx| {
            let plan = plan.clone();
            let _ = this.update(cx, |v, cx| v.run(plan, window, cx));
        });
    }

    fn run(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        let (kind, agreed) = (self.kind, self.agreed);
        let made = matches!(plan, Plan::Make { .. });
        let ran = matches!(plan, Plan::Open { .. });
        self.begin("Starting...", cx);
        let (tx, mut rx) = mpsc::unbounded_channel::<Progress>();
        cx.spawn(async move |this, cx| {
            while let Some(p) = rx.recv().await {
                let alive = this.update(cx, |v, cx| {
                    if let Some(w) = &mut v.work {
                        w.says = describe(&p).into();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
        let sessions = AppState::get(cx).sessions.clone();
        let task = quarry_core::runtime().spawn(async move { testing::open(kind, &plan, agreed, &move |p| drop(tx.send(p))).await });
        if let Some(w) = &mut self.work {
            w.task = Some(task.abort_handle());
        }
        cx.spawn_in(window, async move |this, cx| {
            let opened = match task.await {
                Ok(Ok(config)) => {
                    let id = config.id.clone();
                    let saved = cx.update(|_, cx| {
                        if !ran {
                            // What was open belongs to the server as it was before.
                            workspace::close_connection(id, cx);
                        }
                        save(config, cx)
                    });
                    match saved {
                        Err(e) | Ok(Err(e)) => Err(e),
                        Ok(Ok(config)) => {
                            db(async move {
                                if !ran {
                                    sessions.disconnect(&config.id);
                                }
                                sessions.connect(config).await
                            })
                            .await
                        }
                    }
                }
                Ok(Err(e)) => Err(e),
                Err(e) if e.is_cancelled() => {
                    let _ = db(testing::discard(kind)).await;
                    let _ = this.update(cx, |v, cx| {
                        v.work = None;
                        v.look(cx);
                        cx.notify();
                    });
                    return;
                }
                Err(e) => Err(e.into()),
            };
            let _ = this.update_in(cx, |v, window, cx| {
                v.work = None;
                cx.notify();
                match opened {
                    Ok(session) => {
                        let id = session.config.id.clone();
                        workspace::open_session(session, cx);
                        if made {
                            workspace::show_examples(id, kind, cx);
                        }
                        welcome::close(cx);
                        window.remove_window();
                    }
                    Err(e) => {
                        v.error = Some(format!("{e:#}"));
                        v.look(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Gives up on what is being made. What is there of it is removed.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = self.work.as_mut().and_then(|w| w.task.take()) {
            task.abort();
            if let Some(w) = &mut self.work {
                w.says = "Cleaning up...".into();
            }
            cx.notify();
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.begin("Stopping...", cx);
        workspace::close_connection(testing::connection_id(kind), cx);
        cx.spawn(async move |this, cx| {
            let r = db(testing::stop(kind)).await;
            let _ = this.update(cx, |v, cx| {
                v.work = None;
                v.error = r.err().map(|e| format!("{e:#}"));
                v.look(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        v_flex().id("engines").w(px(230.)).h_full().flex_shrink_0().overflow_y_scroll().p(px(8.)).gap(px(2.)).bg(p.sidebar).surface(&p).border_r_1().border_color(p.separator).children(
            DriverKind::ALL.into_iter().map(|kind| {
                let selected = kind == self.kind;
                let (fg, sub) = if selected { (p.selection_text, p.selection_text.opacity(0.8)) } else { (p.text, p.secondary_text) };
                let state = match self.found(kind).map(|f| (f.state, f.port)) {
                    Some((State::Running, 0)) => Some("ready".to_string()),
                    Some((State::Running, port)) => Some(format!("runs on port {port}")),
                    Some((State::Stopped, _)) => Some("stopped".into()),
                    Some((State::Unfinished, _)) => Some("not finished".into()),
                    None => None,
                };
                h_flex()
                    .id(kind.label())
                    .h(px(40.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .gap(px(10.))
                    .rounded(px(5.))
                    .when(selected, |d| d.bg(p.selection).tinted(&p))
                    .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                    .child(driver_badge(kind, 26., cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .child(div().text_size(px(13.)).text_color(fg).child(kind.label()))
                            .children(state.map(|s| div().text_size(px(10.)).text_color(sub).child(s))),
                    )
                    .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                        v.turn_to(Some(kind), crate::widgets::is_double(ev) && !v.blocked(kind), window, cx);
                    }))
            }),
        )
    }

    /// Whether Docker is needed for `kind` and cannot be used.
    fn blocked(&self, kind: DriverKind) -> bool {
        !kind.is_file_based() && self.there.as_ref().is_some_and(|t| t.docker.is_err())
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let kind = self.kind;
        let recipe = testing::recipe(kind);
        let found = self.found(kind).map(|f| f.state);
        let here = recipe.is_none() || self.there.as_ref().is_some_and(|t| t.downloaded.contains(&kind));
        let busy = self.work.is_some();
        let blocked = self.blocked(kind);
        let looking = self.there.is_none();
        let label = match found {
            Some(State::Running) => "Open",
            Some(State::Stopped) => "Start and open",
            _ if recipe.is_none() => "Make and open",
            _ if here => "Start and open",
            _ => "Download, start and open",
        };
        let fact = |name: &'static str, text: String| {
            h_flex().items_start().gap(px(10.)).text_size(UI_TEXT).child(div().w(px(76.)).flex_shrink_0().text_color(p.secondary_text).child(name)).child(div().flex_1().min_w(px(0.)).child(text))
        };
        let not_made = !matches!(found, Some(State::Running | State::Stopped));
        let license = recipe.and_then(|r| r.license.as_ref()).filter(|_| not_made);
        let trouble = self.there.as_ref().and_then(|t| t.docker.as_ref().err()).filter(|_| blocked).cloned();
        let facts = v_flex()
            .id("detail")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(18.))
            .gap(px(12.))
            .child(h_flex().gap(px(12.)).child(driver_badge(kind, 40., cx)).child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(kind.label())))
            .child(fact("Inside", testing::holds(kind).into()))
            .when(recipe.is_some(), |d| d.child(fact("Sign in", format!("User name {LOGIN}, password {LOGIN}. Quarry fills them in."))))
            .children(recipe.filter(|_| not_made).map(|r| {
                fact("Download", if here { "Not needed, it is on this computer already.".into() } else { format!("About {} MB, the first time only. It is the image {}.", r.megabytes, r.image) })
            }))
            .children(recipe.and_then(|r| r.note).filter(|_| not_made).map(|n| fact("Good to know", n.into())))
            .child(fact(
                "Reach",
                match recipe {
                    Some(_) => "Only this computer. It listens on 127.0.0.1, so nobody on your network or the internet can open it.".into(),
                    None => "Only this computer. It is one file in Quarry's own folder, and needs no Docker.".into(),
                },
            ))
            .child(
                v_flex().gap(px(4.)).child(section("WHAT YOU CAN ASK THE AI ASSISTANT", cx)).children(testing::examples(kind).into_iter().map(|e| {
                    h_flex().items_start().gap(px(6.)).text_size(UI_TEXT).child(div().mt(px(2.)).child(icon(IconName::Sparkles, 11., p.accent))).child(div().flex_1().min_w(px(0.)).child(e.question))
                })),
            );
        // Always in view: what has to be agreed to, what is wrong, and the buttons.
        let actions = v_flex()
            .flex_shrink_0()
            .p(px(18.))
            .gap(px(10.))
            .border_t_1()
            .border_color(p.separator)
            .children(license.map(|l| {
                let url = l.url;
                v_flex()
                    .p(px(10.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.window_secondary)
                    .surface(&p)
                    .child(div().text_size(UI_TEXT).child(l.text))
                    .child(
                        h_flex()
                            .gap(px(12.))
                            .child(Checkbox::new("agree").label("I accept these terms").checked(self.agreed).disabled(busy).on_click(cx.listener(|v, on: &bool, _, cx| {
                                v.agreed = *on;
                                cx.notify();
                            })))
                            .child(Button::new("terms").label("Read them").xsmall().outline().on_click(move |_, _, cx| cx.open_url(url))),
                    )
            }))
            .children(trouble.map(|t| {
                h_flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(UI_TEXT)
                    .child(icon(IconName::TriangleAlert, 13., p.danger))
                    .child(div().flex_1().min_w(px(0.)).child(t))
                    .child(Button::new("again").label("Check again").small().outline().on_click(cx.listener(|v, _, _, cx| {
                        v.there = None;
                        v.look(cx);
                        cx.notify();
                    })))
            }))
            .child(match &self.work {
                Some(w) => h_flex()
                    .gap(px(10.))
                    .text_size(UI_TEXT)
                    .child(Spinner::new().small())
                    .child(div().flex_1().min_w(px(0.)).child(format!("{}: {} {}", w.kind.label(), w.says, elapsed(w.since))))
                    .when(w.task.is_some(), |d| d.child(Button::new("cancel").label("Cancel").small().outline().on_click(cx.listener(|v, _, _, cx| v.cancel(cx)))))
                    .into_any_element(),
                None => h_flex()
                    .gap(px(8.))
                    .child(Button::new("go").label(label).primary().small().disabled(blocked || looking || self.needs_agreement()).on_click(cx.listener(|v, _, window, cx| v.go(window, cx))))
                    .when(found == Some(State::Running) && recipe.is_some(), |d| {
                        d.child(Button::new("stop").label("Stop").small().outline().on_click(cx.listener(|v, _, _, cx| v.stop(cx))))
                    })
                    .when(found.is_some(), |d| d.child(Button::new("remove").label("Remove...").small().outline().on_click(move |_, window, cx| ask_remove(kind, window, cx))))
                    .when(looking, |d| d.child(Spinner::new().small()).child(hint("Asking Docker...", cx)))
                    .into_any_element(),
            })
            .children(self.error.clone().map(|e| div().text_size(UI_TEXT).text_color(p.danger).child(e)))
            .when(found == Some(State::Running) && recipe.is_some() && !busy, |d| d.child(hint("It keeps running, also when Quarry is closed, until you stop it here or Docker stops.", cx)));
        v_flex().flex_1().min_w(px(0.)).h_full().child(facts).child(actions)
    }
}

fn describe(p: &Progress) -> String {
    match p {
        Progress::Downloading { of: 0, .. } => "Downloading...".into(),
        Progress::Downloading { done, of } => format!("Downloading, {done} of {of} parts here..."),
        Progress::Starting => "Starting the server...".into(),
        Progress::Filling => "Putting the data in...".into(),
    }
}

impl Focusable for Testing {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Testing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .bg(p.window)
            .surface(&p)
            .text_color(p.text)
            .child(TitleBar::new().bg(p.window).border_color(p.separator).child(div().text_size(UI_TEXT).child("Just for testing")))
            .child(
                div()
                    .px(px(18.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(p.separator)
                    .text_size(px(13.))
                    .child("Pick one to try Quarry with. It gets made-up data, and none of your own is touched."),
            )
            .child(h_flex().flex_1().min_h(px(0.)).items_start().child(self.render_list(cx)).child(self.render_detail(cx)))
    }
}
