//! Shows what a statement would do before it runs: rows, locks and who waits.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::risk::{Finding, Level, assess};
use quarry_core::Session;

use crate::state::{AppState, db};
use crate::theme::{MONO, Palette, PaletteExt as _, UI_TEXT};
use crate::{guard, prompt};

pub fn level_color(level: Level, p: &Palette) -> Hsla {
    match level {
        Level::Info => p.success,
        Level::Care => p.primary_key,
        Level::Danger => p.danger,
    }
}

/// Runs `run` like `guard::guarded`, after a look at what `script` would do.
/// Only something risky stops to ask. `script`: the part that can be risky;
/// `sql`: all that will run, for safe mode's question.
pub fn checked(session: Arc<Session>, script: String, sql: String, window: &mut Window, cx: &mut App, run: impl Fn(&mut Window, &mut App) + 'static) {
    let look = AppState::get(cx).settings.check_risk && session.kind().is_sql() && !session.read_only() && !quarry_core::sql::is_read_only_for(session.kind(), &script);
    if !look {
        return guard::guarded(&session, &sql, window, cx, run);
    }
    let run = Rc::new(run);
    find(session.clone(), script, window, cx, move |found, window, cx| {
        let go = {
            let (session, sql, run) = (session.clone(), sql.clone(), run.clone());
            move |window: &mut Window, cx: &mut App| {
                let run = run.clone();
                guard::guarded(&session, &sql, window, cx, move |window, cx| run(window, cx));
            }
        };
        if found.iter().any(|f| f.level == Level::Danger) { show(found, Some(Rc::new(go)), window, cx) } else { go(window, cx) }
    });
}

/// Looks and shows everything found, without running anything.
pub fn check(session: Arc<Session>, script: String, window: &mut Window, cx: &mut App) {
    if !session.kind().is_sql() {
        return prompt::info("Check the risk", "This works with SQL databases only.", window, cx);
    }
    find(session, script, window, cx, |found, window, cx| {
        if found.is_empty() {
            prompt::info("Check the risk", "It only reads or adds rows. Quarry found nothing to say about it.", window, cx)
        } else {
            show(found, None, window, cx)
        }
    });
}

/// Reads the findings, and says so when that takes a while.
fn find(session: Arc<Session>, script: String, window: &mut Window, cx: &mut App, then: impl FnOnce(Vec<Finding>, &mut Window, &mut App) + 'static) {
    window
        .spawn(cx, async move |cx| {
            let slow = cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(800)).await;
                let _ = cx.update(|window, cx| window.push_notification(Notification::info("Checking what this would do..."), cx));
            });
            let found = db(async move { Ok(assess(&session, &script).await) }).await.unwrap_or_default();
            drop(slow);
            let _ = cx.update(|window, cx| then(found, window, cx));
        })
        .detach();
}

type Go = Rc<dyn Fn(&mut Window, &mut App)>;

fn show(found: Vec<Finding>, go: Option<Go>, window: &mut Window, cx: &mut App) {
    let found = Rc::new(found);
    window.open_dialog(cx, move |dialog, _, cx| {
        let p = cx.palette().clone();
        let several = found.windows(2).any(|w| w[0].statement != w[1].statement);
        let go = go.clone();
        let title = if go.is_some() { "This can do harm" } else { "What this would do" };
        dialog.title(title).w(px(640.)).child(
            v_flex()
                .gap(px(12.))
                .text_size(UI_TEXT)
                .child(v_flex().id("findings").max_h(px(420.)).overflow_y_scroll().gap(px(12.)).children(found.iter().enumerate().map(|(i, f)| {
                    let first = i == 0 || found[i - 1].statement != f.statement;
                    v_flex()
                        .gap(px(4.))
                        .when(several && first, |d| {
                            let line: String = f.statement.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
                            d.child(div().font_family(MONO).text_size(px(11.)).text_color(p.secondary_text).child(line))
                        })
                        .child(
                            h_flex()
                                .items_start()
                                .gap(px(10.))
                                .child(div().w(px(70.)).flex_shrink_0().font_weight(FontWeight::MEDIUM).text_color(level_color(f.level, &p)).child(f.level.label()))
                                .child(v_flex().flex_1().min_w(px(0.)).gap(px(6.)).child(f.what.clone()).children(f.safer.clone().map(|s| safer(i, s, &p)))),
                        )
                })))
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(Button::new("risk-close").label(if go.is_some() { "Cancel" } else { "Close" }).small().on_click(|_, window, cx| window.close_dialog(cx)))
                        .when_some(go, |d, go| {
                            d.child(Button::new("risk-go").label("Run it anyway").small().danger().on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let go = go.clone();
                                window.defer(cx, move |window, cx| go(window, cx));
                            }))
                        }),
                ),
        )
    });
}

/// The other way: SQL in a box with Copy, or words.
fn safer(i: usize, text: String, p: &Palette) -> AnyElement {
    let is_sql = ["ALTER ", "CREATE ", "DROP ", "REINDEX "].iter().any(|w| text.to_uppercase().starts_with(w));
    if !is_sql {
        return div().text_color(p.secondary_text).child(format!("Safer: {text}")).into_any_element();
    }
    let copy = text.clone();
    v_flex()
        .gap(px(4.))
        .child(
            h_flex().gap(px(8.)).text_color(p.secondary_text).child("Safer:").child(
                Button::new(("copy-safer", i)).label("Copy").xsmall().ghost().on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
            ),
        )
        .child(div().p(px(8.)).rounded(px(4.)).border_1().border_color(p.border).bg(p.window_secondary).font_family(MONO).text_size(px(11.)).child(text))
        .into_any_element()
}
