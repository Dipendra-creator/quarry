//! Backups on a schedule, while Quarry is open.

use std::path::PathBuf;

use chrono::Local;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::ConnectionConfig;
use quarry_core::backup::{Every, Schedule, Schedules};

use super::endpoint::dropdown;
use super::{hint, outcome, section};
use crate::prompt;
use crate::state::{AppState, db};
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::widgets::hline;

/// The schedules, and the one being run.
pub struct BackupState {
    schedules: Schedules,
    running: Option<String>,
}

impl Global for BackupState {}

const TIMES: [Every; 9] = [
    Every::Hours(1),
    Every::Hours(6),
    Every::Hours(12),
    Every::Day { hour: 9 },
    Every::Day { hour: 13 },
    Every::Day { hour: 18 },
    Every::Week { day: 0, hour: 10 },
    Every::Week { day: 4, hour: 16 },
    Every::Week { day: 5, hour: 11 },
];
const KEEP: [usize; 6] = [3, 7, 14, 30, 60, 100];

/// Loads the schedules and looks every minute for one that is due.
pub fn init(cx: &mut App) {
    let schedules = Schedules::load().unwrap_or_else(|e| {
        eprintln!("backups.json: {e:#}");
        // Saving would replace a file that a person may still repair.
        Schedules::load_from(quarry_core::store::config_dir().join("backups-new.json")).unwrap_or_else(|_| panic!("no config folder"))
    });
    cx.set_global(BackupState { schedules, running: None });
    cx.spawn(async move |cx| {
        // Not in the first seconds, which belong to the person opening the app.
        cx.background_executor().timer(std::time::Duration::from_secs(20)).await;
        loop {
            let due = cx.update(|cx| {
                let s = cx.global::<BackupState>();
                if s.running.is_some() { None } else { s.schedules.due(Local::now()).map(|s| s.id.clone()) }
            });
            if let Some(id) = due {
                cx.update(|cx| run(&id, false, cx));
            }
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
        }
    })
    .detach();
}

/// Runs one schedule now. `asked`: a person pressed the button, and waits.
fn run(id: &str, asked: bool, cx: &mut App) {
    let state = cx.global::<BackupState>();
    if state.running.is_some() {
        return;
    }
    let Some(schedule) = state.schedules.list.iter().find(|s| s.id == id).cloned() else { return };
    let config = AppState::get(cx).store.resolve(&schedule.connection_id);
    let name = config.as_ref().map(|c| c.display_name()).unwrap_or_default();
    cx.global_mut::<BackupState>().running = Some(schedule.id.clone());
    cx.spawn(async move |cx| {
        let r = db(async move {
            let mut schedule = schedule;
            let r = match config {
                Some(c) => schedule.run(&c).await.map_err(|e| format!("{e:#}")),
                None => {
                    schedule.on = false;
                    let e = "its connection was deleted, so it is switched off".to_string();
                    schedule.last_error = Some(e.clone());
                    Err(e)
                }
            };
            Ok((schedule, r))
        })
        .await;
        cx.update(|cx| {
            let state = cx.global_mut::<BackupState>();
            state.running = None;
            let Ok((ran, r)) = r else { return };
            // Its settings may have changed meanwhile; only the outcome is taken.
            if let Some(s) = state.schedules.list.iter_mut().find(|s| s.id == ran.id) {
                (s.last_try, s.last_ok, s.last_error, s.files, s.on) = (ran.last_try, ran.last_ok, ran.last_error, ran.files, s.on && ran.on);
            }
            let _ = state.schedules.save();
            if let Err(e) = r {
                if !asked {
                    let note = Notification::error(format!("The backup of {name} failed: {e}")).title("Automatic backup").autohide(false);
                    if let Some(w) = cx.active_window().or_else(|| cx.windows().into_iter().next()) {
                        let _ = w.update(cx, |_, window, cx| window.push_notification(note, cx));
                    }
                }
            }
        });
    })
    .detach();
}

pub struct Backups {
    connection: Option<String>,
    every: Every,
    keep: usize,
    folder: Option<PathBuf>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl Backups {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe_global::<BackupState>(|_, cx| cx.notify()), cx.observe_global::<AppState>(|_, cx| cx.notify())];
        Self { connection: None, every: TIMES[4], keep: 7, folder: None, error: None, _subs: subs }
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |v, cx| {
                v.folder = paths.into_iter().next();
                cx.notify();
            });
        })
        .detach();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(folder)) = (self.connection.clone(), self.folder.clone()) else {
            self.error = Some("Choose a connection and a folder first.".into());
            return cx.notify();
        };
        let Some(c) = AppState::get(cx).store.find(&id).cloned() else { return };
        if !c.save_password && !c.driver.is_file_based() {
            self.error = Some(format!("{} asks for its password every time, so it cannot be backed up by itself. Store its password in the keychain first.", c.display_name()));
            return cx.notify();
        }
        let schedule = Schedule { connection_id: id, every: self.every, folder, keep: self.keep, ..Default::default() };
        let r = cx.global_mut::<BackupState>().schedules.upsert(schedule);
        self.error = r.err().map(|e| format!("{e:#}"));
        cx.notify();
    }
}

impl Render for Backups {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let list: Vec<ConnectionConfig> = AppState::get(cx).store.list.connections.clone();
        let name = |id: &str| list.iter().find(|c| c.id == id).map(|c| c.display_name()).unwrap_or_else(|| "(deleted connection)".into());
        let state = cx.global::<BackupState>();
        let (schedules, running) = (state.schedules.list.clone(), state.running.clone());
        let time = |at: i64| chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&Local).format("%d %b %Y, %H:%M").to_string();
        let (t1, t2, t3) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        let ids: Vec<String> = list.iter().map(|c| c.id.clone()).collect();
        let row = |label: &'static str, control: AnyElement| h_flex().gap(px(8.)).child(div().w(px(120.)).flex_shrink_0().text_size(UI_TEXT).child(label)).child(control);
        v_flex()
            .id("backups")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(16.))
            .gap(px(10.))
            .child(hint("Backups run only while Quarry is open. One that was missed runs soon after you open it again. Each schedule deletes only backups that it made itself.", cx))
            .children(schedules.into_iter().map(|s| {
                let busy = running.as_deref() == Some(s.id.as_str());
                let (id, id2, id3) = (s.id.clone(), s.id.clone(), s.id.clone());
                let status = match (&s.last_error, s.last_ok) {
                    (Some(e), _) => Err(format!("Failed on {}: {e}", time(s.last_try))),
                    (None, Some(at)) => Ok(format!("Last backup: {}. {} kept.", time(at), s.files.len())),
                    (None, None) => Ok("No backup yet.".into()),
                };
                v_flex()
                    .p(px(10.))
                    .gap(px(4.))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(6.))
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .child(Switch::new(SharedString::from(format!("on-{id}"))).checked(s.on).on_click(move |on: &bool, window, cx| {
                                let state = cx.global_mut::<BackupState>();
                                if let Some(s) = state.schedules.list.iter_mut().find(|s| s.id == id) {
                                    s.on = *on;
                                }
                                if let Err(e) = state.schedules.save() {
                                    prompt::error("Automatic backups", &format!("{e:#}"), window, cx);
                                }
                            }))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(name(&s.connection_id)))
                                    .child(div().text_size(UI_TEXT).text_color(p.secondary_text).child(format!("{}, the newest {} in {}", s.every.label(), s.keep, s.folder.display()))),
                            )
                            .child(Button::new(SharedString::from(format!("now-{id2}"))).label("Back up now").small().loading(busy).disabled(running.is_some()).on_click(move |_, _, cx| run(&id2, true, cx)))
                            .child(Button::new(SharedString::from(format!("rm-{id3}"))).label("Remove").small().ghost().disabled(busy).on_click(move |_, window, cx| {
                                let id = id3.clone();
                                prompt::confirm("Remove this schedule", "It stops. The backups it made stay in their folder.", "Remove", window, cx, move |_, cx| {
                                    let _ = cx.global_mut::<BackupState>().schedules.remove(&id);
                                });
                            })),
                    )
                    .child(outcome(&status, cx))
                    .when(s.on && !busy, |d| d.child(hint(format!("Next: {}", s.next().max(Local::now().naive_local()).format("%d %b %Y, %H:%M")), cx)))
            }))
            .child(div().py(px(4.)).child(hline(cx)))
            .child(section("ADD A SCHEDULE", cx))
            .child(row(
                "Connection",
                dropdown(
                    "b-connection",
                    self.connection.as_deref().map(name).unwrap_or_else(|| "Choose a connection".into()),
                    list.iter().map(|c| format!("{}  ({})", c.display_name(), c.driver.label())).collect(),
                    move |i, _, cx| {
                        let _ = t1.update(cx, |v, cx| {
                            v.connection = Some(ids[i].clone());
                            cx.notify();
                        });
                    },
                )
                .into_any_element(),
            ))
            .child(row(
                "When",
                dropdown("b-every", self.every.label(), TIMES.iter().map(|t| t.label()).collect(), move |i, _, cx| {
                    let _ = t2.update(cx, |v, cx| {
                        v.every = TIMES[i];
                        cx.notify();
                    });
                })
                .into_any_element(),
            ))
            .child(row(
                "Keep",
                dropdown("b-keep", format!("The newest {}", self.keep), KEEP.iter().map(|n| format!("The newest {n}")).collect(), move |i, _, cx| {
                    let _ = t3.update(cx, |v, cx| {
                        v.keep = KEEP[i];
                        cx.notify();
                    });
                })
                .into_any_element(),
            ))
            .child(row(
                "Folder",
                h_flex()
                    .gap(px(8.))
                    .child(Button::new("b-folder").label("Choose folder...").small().outline().on_click(cx.listener(|v, _, window, cx| v.pick_folder(window, cx))))
                    .child(div().text_size(UI_TEXT).text_color(p.secondary_text).child(self.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_else(|| "No folder chosen".into())))
                    .into_any_element(),
            ))
            .child(row("", Button::new("b-add").label("Add").primary().small().on_click(cx.listener(|v, _, _, cx| v.add(cx))).into_any_element()))
            .children(self.error.clone().map(|e| outcome(&Err(e), cx)))
            .child(hint("The backups are ordinary files, not locked with a password. Keep the folder somewhere safe, and best on another disk than the database.", cx))
    }
}
