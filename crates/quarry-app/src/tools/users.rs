//! Users of a server and what they may do in one database.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::Session;
use quarry_core::users::{Access, Rights, User, random_password, without_secrets};

use super::endpoint::{Endpoint, EndpointEvent};
use super::{hint, outcome, section};
use crate::prompt;
use crate::state::db;
use crate::theme::{PaletteExt as _, Themed as _, UI_TEXT};
use crate::widgets::segmented;

pub struct Users {
    place: Entity<Endpoint>,
    list: Vec<User>,
    chosen: Option<User>,
    rights: Option<Rights>,
    /// The form for a new user is open.
    making: bool,
    name: Entity<InputState>,
    password: Entity<InputState>,
    access: Access,
    busy: bool,
    note: Option<Result<String, String>>,
    /// Counts what was asked, so that a slow answer to an old question is ignored.
    turn: usize,
    _sub: Subscription,
}

impl Users {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let place = cx.new(|_| Endpoint::new("Database", false));
        let sub = cx.subscribe_in(&place, window, |v: &mut Self, _, _: &EndpointEvent, window, cx| {
            (v.list, v.chosen, v.rights, v.note, v.making) = (vec![], None, None, None, false);
            v.load(window, cx);
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let password = cx.new(|cx| InputState::new(window, cx).placeholder("Password"));
        for i in [&name, &password] {
            cx.observe(i, |_, _, cx| cx.notify()).detach();
        }
        Self {
            place,
            list: vec![],
            chosen: None,
            rights: None,
            making: false,
            name,
            password,
            access: Access::Read,
            busy: false,
            note: None,
            turn: 0,
            _sub: sub,
        }
    }

    fn at(&self, cx: &App) -> Option<(Arc<Session>, Option<String>)> {
        let e = self.place.read(cx);
        Some((e.session()?, e.schema()))
    }

    /// Reads the list, and the rights of whoever is chosen.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.turn += 1;
        self.busy = false;
        let Some((session, schema)) = self.at(cx) else { return };
        if !session.has_users() {
            self.note = Some(Err(format!("{} has no users to show here.", session.kind().label())));
            return;
        }
        self.busy = true;
        let (turn, chosen) = (self.turn, self.chosen.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move {
                let list = session.users().await?;
                let chosen = chosen.and_then(|c| list.iter().find(|u| u.name == c.name && (u.host == c.host || u.host.is_none())).cloned());
                let rights = match &chosen {
                    Some(u) => Some(session.rights(u, schema.as_deref()).await?),
                    None => None,
                };
                Ok((list, chosen, rights))
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                if v.turn != turn {
                    return;
                }
                v.busy = false;
                match r {
                    Ok((list, chosen, rights)) => (v.list, v.chosen, v.rights) = (list, chosen, rights),
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose(&mut self, u: User, window: &mut Window, cx: &mut Context<Self>) {
        (self.chosen, self.rights, self.note, self.making) = (Some(u), None, None, false);
        self.load(window, cx);
    }

    /// Works out the statements, shows them, and runs them on a yes.
    fn change<F>(&mut self, title: String, done: String, ok: &'static str, window: &mut Window, cx: &mut Context<Self>, sql: impl FnOnce(Arc<Session>, Option<String>) -> F)
    where
        F: Future<Output = anyhow::Result<Vec<String>>> + Send + 'static,
    {
        let Some((session, schema)) = self.at(cx) else { return };
        self.note = None;
        let work = sql(session.clone(), schema);
        let place = self.place.read(cx).name();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(work).await;
            let _ = this.update_in(cx, |v, window, cx| match r {
                Ok(sql) if sql.is_empty() => {
                    v.note = Some(Ok("There is nothing to change.".into()));
                    cx.notify();
                }
                Ok(sql) => {
                    let this = cx.entity().downgrade();
                    let shown = without_secrets(&sql.join("\n"));
                    show_sql(&title, &format!("What will run on {place}:"), shown, ok, window, cx, move |window, cx| {
                        let _ = this.update(cx, |v, cx| v.run(session.clone(), sql.clone(), done.clone(), window, cx));
                    });
                }
                Err(e) => {
                    v.note = Some(Err(format!("{e:#}")));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run(&mut self, session: Arc<Session>, sql: Vec<String>, done: String, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let what = done.clone();
            let r = db(async move {
                session.set_read_only(false).await?;
                let r = session.change_users(&what, &sql).await;
                session.set_read_only(true).await?;
                r
            })
            .await;
            let _ = this.update_in(cx, |v, window, cx| {
                match r {
                    Ok(()) => {
                        if v.making {
                            v.making = false;
                            let name = v.name.read(cx).value().trim().to_string();
                            v.chosen = Some(User { name, host: Some("%".into()), admin: false, can_sign_in: true, member_of: vec![] });
                            for i in [&v.name, &v.password] {
                                i.update(cx, |i, cx| i.set_value("", window, cx));
                            }
                        }
                        v.note = Some(Ok(format!("{done}.")));
                    }
                    Err(e) => v.note = Some(Err(format!("{e:#}"))),
                }
                v.load(window, cx);
            });
        })
        .detach();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, password, access) = (self.name.read(cx).value().trim().to_string(), self.password.read(cx).value().to_string(), self.access);
        if self.list.iter().any(|u| u.name == name) {
            self.note = Some(Err(format!("There is a user called {name} already.")));
            return cx.notify();
        }
        self.change(format!("Create {name}"), format!("Created the user {name}"), "Create", window, cx, move |s, schema| async move { s.create_user_sql(&name, &password, access, schema.as_deref()).await });
    }

    fn set_access(&mut self, access: Access, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.chosen.clone() else { return };
        self.change(format!("{}: {}", u.label(), access.label()), format!("{} now has: {}", u.label(), access.label().to_lowercase()), "Change", window, cx, move |s, schema| async move {
            s.access_sql(&u, access, schema.as_deref()).await
        });
    }

    fn new_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.chosen.clone() else { return };
        let this = cx.entity().downgrade();
        prompt::ask("New password", &format!("The new password of {}", u.label()), "", true, window, cx, move |password, window, cx| {
            let (this, u) = (this.clone(), u.clone());
            // Once this dialog is gone.
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.change(format!("New password for {}", u.label()), format!("Changed the password of {}", u.label()), "Change", window, cx, move |s, _| async move { s.password_sql(&u, &password).await })
                });
            });
        });
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.chosen.clone() else { return };
        self.change(format!("Delete {}", u.label()), format!("Deleted the user {}", u.label()), "Delete", window, cx, move |s, _| async move { s.drop_user_sql(&u).await });
    }

    fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let ready = !self.name.read(cx).value().trim().is_empty() && !self.password.read(cx).value().is_empty();
        let line = |label: &'static str| h_flex().gap(px(8.)).child(div().w(px(110.)).flex_shrink_0().text_size(UI_TEXT).child(label));
        v_flex()
            .gap(px(10.))
            .child(section("NEW USER", cx))
            .child(line("Name").child(div().w(px(260.)).child(Input::new(&self.name).small())))
            .child(
                line("Password")
                    .child(div().w(px(260.)).child(Input::new(&self.password).small()))
                    .child(Button::new("random").label("Make and copy one").small().outline().on_click(cx.listener(|v, _, window, cx| {
                        let made = random_password();
                        cx.write_to_clipboard(ClipboardItem::new_string(made.clone()));
                        v.password.update(cx, |i, cx| i.set_value(made, window, cx));
                        cx.notify();
                    }))),
            )
            .child(hint("Keep the password somewhere safe. Quarry does not store it, and the server never shows it again.", cx))
            .child(line("May").child(segmented("new-access", &Access::ALL[1..].iter().map(|a| a.label()).collect::<Vec<_>>(), self.access as usize - 1, 104., cx, move |i, _, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.access = Access::ALL[i + 1];
                    cx.notify();
                });
            })))
            .child(hint(scope(self.at(cx).map(|a| a.1.is_some()).unwrap_or(false)), cx))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(Button::new("create").label("Create...").primary().small().disabled(!ready || self.busy).on_click(cx.listener(|v, _, window, cx| v.create(window, cx))))
                    .child(Button::new("cancel").label("Cancel").small().outline().on_click(cx.listener(|v, _, _, cx| {
                        v.making = false;
                        cx.notify();
                    }))),
            )
    }

    fn render_user(&self, u: &User, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let this = cx.entity().downgrade();
        let mut about = vec![];
        if u.admin {
            about.push("An administrator: may do everything on this server".to_string());
        }
        if !u.can_sign_in {
            about.push("Cannot sign in".into());
        }
        if !u.member_of.is_empty() {
            about.push(format!("Belongs to {}", u.member_of.join(", ")));
        }
        let selected = self.rights.as_ref().and_then(|r| r.access).map_or(usize::MAX, |a| a as usize);
        let between = self.rights.as_ref().is_some_and(|r| r.access.is_none());
        v_flex()
            .gap(px(10.))
            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(u.label()))
            .children((!about.is_empty()).then(|| div().text_size(UI_TEXT).text_color(p.secondary_text).child(about.join(". "))))
            .when(!u.admin, |d| {
                d.child(section("MAY DO WITH THE TABLES HERE", cx))
                    .child(h_flex().child(segmented("access", &Access::ALL.map(|a| a.label()), selected, 104., cx, move |i, window, cx| {
                        let _ = this.update(cx, |v, cx| v.set_access(Access::ALL[i], window, cx));
                    })))
                    .children(between.then(|| hint("Something between these: the list below has it in full. Choosing one of them replaces it.", cx)))
                    .child(hint(scope(self.at(cx).map(|a| a.1.is_some()).unwrap_or(false)), cx))
            })
            .children(self.rights.as_ref().filter(|r| !r.list.is_empty()).map(|r| {
                v_flex().gap(px(4.)).child(section("RIGHTS IN FULL", cx)).child(v_flex().border_1().border_color(p.border).rounded(px(6.)).children(r.list.iter().map(|(rights, on)| {
                    h_flex()
                        .items_start()
                        .gap(px(12.))
                        .px(px(10.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(p.border)
                        .text_size(UI_TEXT)
                        .child(div().w(px(220.)).flex_shrink_0().child(rights.clone()))
                        .child(div().flex_1().min_w(px(0.)).text_color(p.secondary_text).child(on.clone()))
                })))
            }))
            .child(
                h_flex()
                    .gap(px(8.))
                    .when(u.can_sign_in, |d| d.child(Button::new("password").label("New password...").small().outline().on_click(cx.listener(|v, _, window, cx| v.new_password(window, cx)))))
                    .child(Button::new("delete").label("Delete...").small().outline().on_click(cx.listener(|v, _, window, cx| v.delete(window, cx)))),
            )
    }
}

fn scope(schema: bool) -> &'static str {
    if schema {
        "In the schema chosen above, and in tables that this connection's user makes there later. \"Everything\" adds making and changing tables."
    } else {
        "In the database chosen above, and in no other. \"Everything\" adds making and changing tables."
    }
}

/// The statements, before they run.
fn show_sql(title: &str, about: &str, sql: String, ok: &'static str, window: &mut Window, cx: &mut App, on_ok: impl Fn(&mut Window, &mut App) + 'static) {
    let (title, about, sql) = (SharedString::from(title.to_string()), SharedString::from(about.to_string()), SharedString::from(sql));
    let on_ok = std::rc::Rc::new(on_ok);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (on_ok, about, sql, p) = (on_ok.clone(), about.clone(), sql.clone(), cx.palette().clone());
        alert
            .title(title.clone())
            .w(px(620.))
            .content(move |content, _, _| {
                content.child(
                    v_flex().gap(px(8.)).child(about.clone()).child(
                        div().id("sql").max_h(px(300.)).overflow_y_scroll().p(px(8.)).rounded(px(4.)).border_1().border_color(p.border).bg(p.window_secondary).font_family(p.mono).text_size(px(11.)).child(sql.clone()),
                    ),
                )
            })
            .ok_text(ok)
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
                true
            })
    });
}

impl Render for Users {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let open = self.at(cx).is_some_and(|a| a.0.has_users());
        let right: Option<AnyElement> = if self.making {
            Some(self.render_form(cx).into_any_element())
        } else {
            self.chosen.clone().map(|u| self.render_user(&u, cx).into_any_element())
        };
        v_flex().size_full().px(px(20.)).pb(px(16.)).gap(px(10.)).child(self.place.clone()).children(self.note.as_ref().map(|n| outcome(n, cx))).when(open, |d| {
            d.child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .items_start()
                    .gap(px(16.))
                    .child(
                        v_flex()
                            .w(px(230.))
                            .h_full()
                            .flex_shrink_0()
                            .gap(px(8.))
                            .child(h_flex().child(Button::new("new-user").label("New user...").small().outline().on_click(cx.listener(|v, _, window, cx| {
                                (v.making, v.note, v.access) = (true, None, Access::Read);
                                v.name.read(cx).focus_handle(cx).focus(window, cx);
                                cx.notify();
                            }))))
                            .child(v_flex().id("users").flex_1().min_h(px(0.)).overflow_y_scroll().border_1().border_color(p.border).rounded(px(6.)).p(px(4.)).children(self.list.iter().enumerate().map(|(i, u)| {
                                let selected = !self.making && self.chosen.as_ref().is_some_and(|c| c.name == u.name && c.host == u.host);
                                let tag = if u.admin { "admin" } else if !u.can_sign_in { "no sign-in" } else { "" };
                                let u = u.clone();
                                h_flex()
                                    .id(("user", i))
                                    .h(px(26.))
                                    .px(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(4.))
                                    .flex_shrink_0()
                                    .text_size(UI_TEXT)
                                    .when(selected, |d| d.bg(p.selection).tinted(&p).text_color(p.selection_text))
                                    .when(!selected, |d| d.hover(|s| s.bg(p.hover)))
                                    .child(div().flex_1().min_w(px(0.)).truncate().child(u.label()))
                                    .child(div().text_size(px(10.)).when(!selected, |d| d.text_color(p.secondary_text)).child(tag))
                                    .on_click(cx.listener(move |v, _, window, cx| v.choose(u.clone(), window, cx)))
                            }))),
                    )
                    .child(div().id("user-page").flex_1().min_w(px(0.)).h_full().overflow_y_scroll().children(right)),
            )
        })
    }
}
