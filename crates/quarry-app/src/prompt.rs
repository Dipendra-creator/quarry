//! Alert, confirmation and single-field input dialogs.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use crate::theme::PaletteExt as _;

pub fn error(title: &str, message: &str, window: &mut Window, cx: &mut App) {
    let (title, message) = (SharedString::from(title.to_string()), SharedString::from(message.to_string()));
    window.open_alert_dialog(cx, move |alert, _, _| alert.title(title.clone()).description(message.clone()));
}

pub fn info(title: &str, message: &str, window: &mut Window, cx: &mut App) {
    error(title, message, window, cx)
}

pub fn confirm(
    title: &str,
    message: &str,
    ok: &str,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, message, ok) = (
        SharedString::from(title.to_string()),
        SharedString::from(message.to_string()),
        SharedString::from(ok.to_string()),
    );
    let on_ok = Rc::new(on_ok);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let on_ok = on_ok.clone();
        alert
            .title(title.clone())
            .description(message.clone())
            .ok_text(ok.clone())
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
                true
            })
    });
}

/// Asks for one line of text; `secret` masks it (passwords).
pub fn ask(
    title: &str,
    label: &str,
    default: &str,
    secret: bool,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(default.to_string()).masked(secret));
    let (title, label) = (SharedString::from(title.to_string()), SharedString::from(label.to_string()));
    let on_ok = Rc::new(on_ok);
    let focus = input.read(cx).focus_handle(cx);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (on_ok, input, input2, label) = (on_ok.clone(), input.clone(), input.clone(), label.clone());
        alert
            .title(title.clone())
            .content(move |content, _, _| content.child(v_flex().gap(px(6.)).child(label.clone()).child(Input::new(&input2))))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let value = input.read(cx).value().to_string();
                on_ok(value, window, cx);
                true
            })
    });
    window.focus(&focus, cx);
}

/// Asks for the values of a query's parameters; `fields`: each name with
/// what was typed for it last.
pub fn ask_values(fields: Vec<(String, String)>, window: &mut Window, cx: &mut App, on_ok: impl Fn(Vec<(String, String)>, &mut Window, &mut App) + 'static) {
    let inputs: Rc<Vec<(SharedString, Entity<InputState>)>> =
        Rc::new(fields.into_iter().map(|(name, last)| (name.into(), cx.new(|cx| InputState::new(window, cx).default_value(last)))).collect());
    let on_ok = Rc::new(on_ok);
    let focus = inputs.first().map(|i| i.1.read(cx).focus_handle(cx));
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (on_ok, inputs, shown, p) = (on_ok.clone(), inputs.clone(), inputs.clone(), cx.palette().clone());
        alert
            .title("Values for this query")
            .content(move |content, _, _| {
                content.child(
                    v_flex()
                        .gap(px(8.))
                        .child(
                            v_flex().id("values").max_h(px(360.)).overflow_y_scroll().gap(px(8.)).children(shown.iter().map(|(name, input)| {
                                h_flex().gap(px(10.)).child(div().w(px(130.)).flex_shrink_0().truncate().child(name.clone())).child(Input::new(input))
                            })),
                        )
                        .child(div().text_size(px(11.)).text_color(p.secondary_text).child("A number goes in as a number, NULL as NULL and the rest as text. To make a number text, write it as '42'.")),
                )
            })
            .ok_text("Run")
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let values = inputs.iter().map(|(n, i)| (n.to_string(), i.read(cx).value().to_string())).collect();
                on_ok(values, window, cx);
                true
            })
    });
    if let Some(focus) = focus {
        window.focus(&focus, cx);
    }
}

/// Asks for a cloned table's name, and whether its rows go along.
pub fn ask_clone(table: &str, window: &mut Window, cx: &mut App, on_ok: impl Fn(String, bool, &mut Window, &mut App) + 'static) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(format!("{table}_copy")));
    let rows = Rc::new(Cell::new(true));
    let title = SharedString::from(format!("Clone {table}"));
    let on_ok = Rc::new(on_ok);
    let focus = input.read(cx).focus_handle(cx);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (on_ok, input, shown, rows, switch) = (on_ok.clone(), input.clone(), input.clone(), rows.clone(), rows.clone());
        alert
            .title(title.clone())
            .content(move |content, _, _| {
                let switch = switch.clone();
                content.child(
                    v_flex().gap(px(10.)).child("Name of the new table").child(Input::new(&shown)).child(
                        h_flex().gap(px(8.)).child(Switch::new("with-rows").checked(switch.get()).on_click(move |on, window, _| {
                            switch.set(*on);
                            window.refresh();
                        })).child("Copy the rows too"),
                    ),
                )
            })
            .ok_text("Clone")
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let (name, rows, on_ok) = (input.read(cx).value().to_string(), rows.get(), on_ok.clone());
                window.defer(cx, move |window, cx| on_ok(name, rows, window, cx));
                true
            })
    });
    window.focus(&focus, cx);
}
