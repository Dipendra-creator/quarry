//! The dialog that adds made-up rows to a table (see `quarry_core::madeup`).

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::chart::{count, full};
use quarry_core::madeup::{Filler, MOST};
use quarry_core::{Session, TableRef, Value};

use crate::state::db;
use crate::theme::{PaletteExt as _, UI_TEXT};
use crate::{guard, prompt};

type Done = Rc<dyn Fn(&mut Window, &mut App)>;

struct View {
    session: Arc<Session>,
    table: TableRef,
    count: Entity<InputState>,
    /// What each column gets, and an example.
    columns: Option<Result<Vec<(String, String, Option<Value>)>, String>>,
    filler: Option<Filler>,
    busy: bool,
    done: Done,
}

/// `done` runs once the rows are in.
pub fn open(session: Arc<Session>, table: TableRef, window: &mut Window, cx: &mut App, done: impl Fn(&mut Window, &mut App) + 'static) {
    let count = cx.new(|cx| InputState::new(window, cx).default_value("100"));
    let title = SharedString::from(format!("Add made-up rows to {}", table.name));
    let focus = count.read(cx).focus_handle(cx);
    let view = cx.new(|_| View { session, table, count, columns: None, filler: None, busy: false, done: Rc::new(done) });
    view.update(cx, |v, cx| v.look(cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(620.)).child(view.clone()));
    window.focus(&focus, cx);
}

impl View {
    fn look(&mut self, cx: &mut Context<Self>) {
        let (session, table) = (self.session.clone(), self.table.clone());
        cx.spawn(async move |this, cx| {
            let r = db(async move { session.filler(&table).await }).await;
            let _ = this.update(cx, |v, cx| {
                v.columns = Some(match r {
                    Ok(mut f) => {
                        let sample = f.sample();
                        let lines = f.columns.iter().zip(sample).map(|(c, v)| (c.name.clone(), c.about.clone(), (!c.is_left_out()).then_some(v))).collect();
                        v.filler = Some(f);
                        Ok(lines)
                    }
                    Err(e) => Err(format!("{e:#}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn wanted(&self, cx: &App) -> Option<usize> {
        self.count.read(cx).value().trim().replace([',', ' '], "").parse().ok().filter(|n| (1..=MOST).contains(n))
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(n) = self.wanted(cx) else { return };
        let preview = format!("-- add {} to {}\nINSERT INTO {} ...", count(n as u64, "made-up row"), self.table.qualified(), self.session.dialect().table(&self.table));
        let this = cx.entity().downgrade();
        guard::guarded(&self.session.clone(), &preview, window, cx, move |window, cx| {
            let _ = this.update(cx, |v, cx| v.write(n, window, cx));
        });
    }

    fn write(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut filler) = self.filler.take() else { return };
        self.busy = true;
        cx.notify();
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = db(async move { session.fill(&mut filler, n).await }).await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.busy = false;
                match r {
                    Ok(_) => {
                        window.close_dialog(cx);
                        let done = v.done.clone();
                        window.defer(cx, move |window, cx| done(window, cx));
                    }
                    Err(e) => {
                        prompt::error("No rows were added", &format!("{e:#}"), window, cx);
                        v.look(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let columns = match &self.columns {
            None => return h_flex().h(px(80.)).gap(px(8.)).justify_center().text_size(UI_TEXT).text_color(p.secondary_text).child(Spinner::new().small()).child("Looking at the table..."),
            Some(Err(e)) => return div().text_size(UI_TEXT).text_color(p.danger).child(e.clone()),
            Some(Ok(c)) => c,
        };
        let line = |a: AnyElement, b: AnyElement, c: AnyElement| {
            h_flex()
                .gap(px(10.))
                .py(px(3.))
                .child(div().w(px(140.)).flex_shrink_0().truncate().child(a))
                .child(div().w(px(230.)).flex_shrink_0().truncate().child(b))
                .child(div().flex_1().min_w(px(0.)).truncate().child(c))
        };
        let text = |t: &str| div().truncate().child(t.to_string()).into_any_element();
        let wanted = self.wanted(cx);
        v_flex()
            .gap(px(12.))
            .text_size(UI_TEXT)
            .text_color(p.text)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child("How many rows")
                    .child(div().w(px(110.)).child(Input::new(&self.count).small()))
                    .when(wanted.is_none(), |d| d.child(div().text_color(p.danger).child(format!("a number from 1 to {}", full(MOST as f64))))),
            )
            .child(
                v_flex()
                    .id("fill-columns")
                    .max_h(px(340.))
                    .overflow_y_scroll()
                    .child(line(text("Column"), text("Gets"), text("For example")).text_color(p.secondary_text))
                    .children(columns.iter().map(|(name, about, example)| {
                        let example = match example {
                            None => div().into_any_element(),
                            Some(Value::Null) => div().text_color(p.null_value).child("NULL").into_any_element(),
                            Some(v) => text(&crate::grid::cell_text(v)),
                        };
                        line(text(name), div().truncate().text_color(p.secondary_text).child(about.clone()).into_any_element(), example)
                    })),
            )
            .child(div().text_color(p.secondary_text).child("Mail addresses end in example.com and phone numbers start with 999, so nobody gets a message by mistake. All rows go in, or none."))
            .child(
                h_flex().justify_end().child(
                    Button::new("fill-add")
                        .label(wanted.map_or("Add rows".into(), |n| format!("Add {}", count(n as u64, "row"))))
                        .small()
                        .primary()
                        .loading(self.busy)
                        .disabled(self.busy || wanted.is_none() || self.filler.is_none())
                        .on_click(cx.listener(|v, _, window, cx| v.add(window, cx))),
                ),
            )
    }
}
