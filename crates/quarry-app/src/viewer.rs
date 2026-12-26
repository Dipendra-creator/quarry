//! One value in a window of its own: room for long text and JSON, and what
//! the value may mean (see `quarry_core::hint`).

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use quarry_core::Value;
use quarry_core::chart::count;
use quarry_core::hint::{Hint, hints};

use crate::theme::{MONO, PaletteExt as _, UI_TEXT};

type Save = Rc<dyn Fn(String, &mut Window, &mut App)>;

struct Viewer {
    editor: Entity<EditorState>,
    json: bool,
    hints: Vec<Hint>,
    /// Compact JSON was shown on lines: leave it compact unless it is edited.
    original: String,
    shown: String,
    save: Option<Save>,
}

fn json(text: &str) -> Option<serde_json::Value> {
    if !text.trim_start().starts_with(['{', '[']) {
        return None;
    }
    serde_json::from_str(text).ok()
}

/// `save`: what to do with an edited value; without it the value only shows.
pub fn open(name: &str, value: &Value, save: Option<Save>, window: &mut Window, cx: &mut App) {
    let original = value.as_edit_text().unwrap_or_default();
    let parsed = json(&original);
    let shown = parsed.as_ref().and_then(|j| serde_json::to_string_pretty(j).ok()).unwrap_or_else(|| original.clone());
    let is_json = parsed.is_some();
    let text = shown.clone();
    let editor = cx.new(|cx| EditorState::new(window, cx).language(if is_json { "json" } else { "text" }).line_number(true).soft_wrap(true).default_value(text));
    let focus = editor.read(cx).focus_handle(cx);
    let view = cx.new(|_| Viewer { editor, json: is_json, hints: hints(&original), original, shown, save });
    let title = SharedString::from(if value.is_null() { format!("{name} (NULL)") } else { name.to_string() });
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(820.)).child(view.clone()));
    window.focus(&focus, cx);
}

impl Viewer {
    fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    fn put(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
        cx.notify();
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette().clone();
        let text = self.text(cx);
        let size = format!("{}, {}", count(text.chars().count() as u64, "character"), count(text.lines().count().max(1) as u64, "line"));
        let height = (text.lines().count() as f32 * 20. + text.len() as f32 / 5.).clamp(120., 420.);
        v_flex()
            .gap(px(10.))
            .child(div().h(px(height)).border_1().border_color(p.border).rounded(px(6.)).overflow_hidden().child(Editor::new(&self.editor).h_full().bordered(false).readonly(self.save.is_none())))
            .children(self.hints.iter().map(|h| {
                h_flex()
                    .items_start()
                    .gap(px(10.))
                    .text_size(UI_TEXT)
                    .child(div().flex_shrink_0().text_color(p.secondary_text).child(h.label))
                    .child(div().id(h.label).flex_1().min_w(px(0.)).max_h(px(160.)).overflow_y_scroll().font_family(MONO).child(h.text.clone()))
            }))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(px(11.)).text_color(p.secondary_text).child(size))
                    .when(self.json, |d| {
                        d.child(Button::new("v-lines").label("On lines").small().outline().on_click(cx.listener(|v, _, window, cx| {
                            if let Some(t) = json(&v.text(cx)).and_then(|j| serde_json::to_string_pretty(&j).ok()) {
                                v.put(t, window, cx);
                            }
                        })))
                        .child(Button::new("v-compact").label("Compact").small().outline().on_click(cx.listener(|v, _, window, cx| {
                            if let Some(t) = json(&v.text(cx)).map(|j| j.to_string()) {
                                v.put(t, window, cx);
                            }
                        })))
                    })
                    .child(Button::new("v-copy").label("Copy").small().outline().on_click(cx.listener(|v, _, _, cx| {
                        let text = v.text(cx);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    })))
                    .when_some(self.save.clone(), |d, save| {
                        d.child(Button::new("v-save").label("Set value").small().primary().on_click(cx.listener(move |v, _, window, cx| {
                            let text = v.text(cx);
                            let text = if text == v.shown { v.original.clone() } else { text };
                            window.close_dialog(cx);
                            save(text, window, cx);
                        })))
                    }),
            )
    }
}
