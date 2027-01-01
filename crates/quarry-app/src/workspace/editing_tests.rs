//! Typing in a table and in the pane beside it, with real keys in a window that
//! nobody sees: `cargo test -p quarry-app --features ui-tests`.

use gpui_kit::base::Root;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::table::TableEvent;
use gpui_kit::{App, AppContext as _, Bounds, Entity, Focusable as _, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point, TestAppContext, Window, WindowBounds, WindowHandle, WindowOptions, px, size};
use quarry_core::{ConnectionConfig, DriverKind, Item, ItemKind, Session, Value};

use super::{ConnWorkspace, TabContent};
use crate::data_view::{DataView, Grid};
use crate::state::AppState;

struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: WindowHandle<Root>,
    workspace: Entity<ConnWorkspace>,
}

const NAME: usize = 1;
const NOTE: usize = 2;

impl<'a> Ui<'a> {
    /// A window on a new database with a table of three rows.
    fn open(cx: &'a mut TestAppContext) -> Self {
        static CONFIG: std::sync::Once = std::sync::Once::new();
        let dir = std::env::temp_dir().join(format!("quarry-ui-{}", std::process::id()));
        CONFIG.call_once(|| {
            std::fs::create_dir_all(&dir).unwrap();
            // Before anything reads it: every test comes through here first.
            unsafe { std::env::set_var("QUARRY_CONFIG_DIR", &dir) };
        });
        // The database answers from threads of its own.
        cx.executor().allow_parking();
        static FILES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let file = dir.join(format!("{}.db", FILES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let config = ConnectionConfig {
            id: file.to_string_lossy().into(),
            driver: DriverKind::Sqlite,
            file_path: file.to_string_lossy().into(),
            startup_commands: "CREATE TABLE books (id INTEGER PRIMARY KEY, name TEXT, note TEXT DEFAULT 'new');
                INSERT INTO books VALUES (1, 'Alpha', NULL), (2, 'Beta', 'one' || char(10) || 'two'), (3, 'Gamma', 'x');"
                .into(),
            ..Default::default()
        };
        let session = quarry_core::runtime().block_on(async {
            let s = Session::connect(config).await.unwrap();
            s.set_read_only(false).await.unwrap();
            s
        });
        let (window, workspace) = cx.update(|cx| {
            gpui_kit::init(cx);
            // Its approvals are for AI tools, which nothing here uses.
            std::mem::forget(AppState::init(cx).unwrap());
            crate::theme::apply(None, cx);
            crate::actions::init(cx);
            let bounds = Bounds { origin: Point::default(), size: size(px(1280.), px(800.)) };
            let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
            let (window, view) = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| ConnWorkspace::new(session.clone(), window, cx))).unwrap();
            (window.downcast::<Root>().unwrap(), view)
        });
        // Only the window in front tells its fields that they lost the focus.
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        Self { cx, window, workspace }
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut ConnWorkspace, &mut Window, &mut gpui_kit::Context<ConnWorkspace>) -> R) -> R {
        let w = self.workspace.clone();
        let r = self.cx.update_window(self.window.into(), |_, window, cx| w.update(cx, |w, cx| f(w, window, cx))).unwrap();
        self.settle();
        r
    }

    fn window<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let r = self.cx.update_window(self.window.into(), |_, window, cx| f(window, cx)).unwrap();
        self.settle();
        r
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
        self.cx.update_window(self.window.into(), |_, window, _| window.refresh()).unwrap();
        self.cx.run_until_parked();
    }

    fn until(&mut self, what: &str, done: impl Fn(&ConnWorkspace, &App) -> bool) {
        for _ in 0..500 {
            self.settle();
            if self.workspace.read_with(self.cx, |w, cx| done(w, cx)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("waited in vain for {what}");
    }

    fn table(cx: &'a mut TestAppContext) -> Self {
        let mut ui = Self::open(cx);
        ui.with(|w, window, cx| {
            let table = w.session.table_ref(None, "books");
            w.open_item(Item { table, kind: ItemKind::Table, comment: None }, vec![], true, window, cx);
        });
        ui.until("the rows", |w, cx| w.active_data().is_some_and(|d| d.read(cx).table.read(cx).delegate().rows.len() == 3));
        ui
    }

    fn query(cx: &'a mut TestAppContext, sql: &str) -> Self {
        let mut ui = Self::open(cx);
        ui.with(|w, window, cx| w.open_sql("Query".into(), sql.into(), None, window, cx));
        ui.key("secondary-enter");
        ui.until("the result", |w, cx| grid(w, cx).is_some_and(|t| t.read(cx).delegate().editable));
        ui
    }

    fn data(&mut self) -> Entity<DataView> {
        self.workspace.read_with(self.cx, |w, _| w.active_data()).unwrap()
    }

    /// A click on a cell, as far as the grid tells: focus first, then the selection.
    fn click_cell(&mut self, row: usize, col: usize) {
        let t = self.workspace.read_with(self.cx, |w, cx| grid(w, cx)).unwrap();
        self.window(|window, cx| {
            window.focus(&t.focus_handle(cx), cx);
            t.update(cx, |t, cx| t.set_selected_cell(row, col, cx));
        });
    }

    fn double_click_cell(&mut self, row: usize, col: usize) {
        self.click_cell(row, col);
        let t = self.workspace.read_with(self.cx, |w, cx| grid(w, cx)).unwrap();
        self.window(|_, cx| t.update(cx, |_, cx| cx.emit(TableEvent::DoubleClickedCell(row, col))));
    }

    fn click_field(&mut self, col: usize) {
        let at = self.workspace.read_with(self.cx, |w, cx| w.row_detail.read(cx).place(col, cx));
        self.window(|window, cx| mouse(window, MouseDownEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1, first_mouse: false }, cx));
        self.window(|window, cx| mouse(window, MouseUpEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1 }, cx));
    }

    fn key(&mut self, key: &str) {
        let key = Keystroke::parse(key).unwrap();
        self.window(|window, cx| window.dispatch_keystroke(key, cx));
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            // As a keyboard sends it: the space bar has a name, and a capital its Shift.
            let key = match c {
                ' ' => "space".to_string(),
                c if c.is_uppercase() => format!("shift-{}", c.to_lowercase()),
                c => c.to_string(),
            };
            self.key(&key);
        }
    }

    fn replace(&mut self, text: &str) {
        self.key("secondary-a");
        self.type_text(text);
    }

    fn cell(&mut self, row: usize, col: usize) -> Value {
        self.workspace.read_with(self.cx, |w, cx| grid(w, cx).unwrap().read(cx).delegate().rows[row].value(col).clone())
    }

    fn field(&mut self, col: usize) -> Option<String> {
        self.workspace.read_with(self.cx, |w, cx| w.row_detail.read(cx).text(col, cx))
    }

    fn popup(&mut self) -> bool {
        self.window(|window, cx| window.has_active_dialog(cx))
    }
}

fn mouse(window: &mut Window, event: impl gpui_kit::InputEvent, cx: &mut App) {
    window.dispatch_event(event.to_platform_input(), cx);
}

/// The grid in view: of a table, or of a query's result.
fn grid(w: &ConnWorkspace, cx: &App) -> Option<Entity<gpui_kit::component::table::TableState<crate::grid::GridDelegate>>> {
    match &w.tabs.get(w.active_tab?)?.content {
        TabContent::Data(d) => Some(d.read(cx).table.clone()),
        TabContent::Query(q) => q.read(cx).table_in_view(),
        _ => None,
    }
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

#[gpui_kit::test]
fn a_space_is_typed_into_a_cell(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.double_click_cell(0, NAME);
    ui.replace("Test Book");
    assert!(!ui.popup(), "a space opened the value");
    ui.key("enter");
    assert_eq!(ui.cell(0, NAME), text("Test Book"));
    assert_eq!(ui.field(NAME).as_deref(), Some("Test Book"), "the pane shows it too");
    // On a cell that is only selected it still shows the whole value.
    ui.click_cell(0, NAME);
    ui.key("space");
    assert!(ui.popup());
}

#[gpui_kit::test]
fn the_popup_shows_what_was_just_typed(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.double_click_cell(0, NAME);
    ui.replace("a");
    let t = ui.data().read_with(ui.cx, |d, _| d.table.clone());
    ui.window(|window, cx| crate::grid::show_value(&t, window, cx));
    assert!(ui.popup());
    ui.key("secondary-a");
    ui.key("secondary-c");
    let shown = ui.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(shown.as_deref(), Some("a"));
    assert_eq!(ui.cell(0, NAME), text("a"), "and the cell has it");
}

#[gpui_kit::test]
fn a_value_with_lines_is_not_put_on_one_line(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.double_click_cell(1, NOTE);
    assert!(ui.popup(), "it opens where lines can be seen");
    ui.window(|window, cx| window.close_dialog(cx));
    assert_eq!(ui.cell(1, NOTE), text("one\ntwo"));
    assert!(!ui.data().read_with(ui.cx, |d, cx| d.has_changes(cx)));
}

#[gpui_kit::test]
fn the_pane_keeps_an_edit_when_another_row_is_clicked(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.click_cell(1, 0);
    ui.click_field(NAME);
    ui.replace("Two words");
    ui.click_cell(2, 0);
    assert_eq!(ui.cell(1, NAME), text("Two words"));
    assert_eq!(ui.cell(2, NAME), text("Gamma"), "and only there");
    assert_eq!(ui.field(NAME).as_deref(), Some("Gamma"), "the clicked row is in view");
    // Typed back to what it was, there is nothing left to save.
    ui.click_cell(1, 0);
    ui.click_field(NAME);
    ui.replace("Beta");
    assert!(!ui.data().read_with(ui.cx, |d, cx| d.has_changes(cx)));
}

#[gpui_kit::test]
fn an_edit_in_a_cell_does_not_take_the_pane_from_the_clicked_row(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.double_click_cell(0, NAME);
    ui.replace("a b");
    ui.click_cell(2, NAME);
    assert_eq!(ui.cell(0, NAME), text("a b"));
    assert_eq!(ui.field(NAME).as_deref(), Some("Gamma"));
    // Nor the keys from a field that was clicked.
    ui.double_click_cell(2, NAME);
    ui.replace("c");
    ui.click_field(NOTE);
    ui.replace("d e");
    assert_eq!((ui.cell(2, NAME), ui.cell(2, NOTE)), (text("c"), text("d e")));
}

#[gpui_kit::test]
fn enter_in_the_pane_ends_the_edit(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.click_cell(0, 0);
    ui.click_field(NAME);
    ui.replace("Test Book");
    ui.key("enter");
    assert_eq!(ui.cell(0, NAME), text("Test Book"), "without a line break");
    // The keys are the grid's again.
    ui.key("down");
    assert_eq!(ui.field(NAME).as_deref(), Some("Beta"));
}

#[gpui_kit::test]
fn the_pane_takes_lines_and_tab_goes_on(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.click_cell(0, 0);
    ui.click_field(NAME);
    ui.replace("one");
    ui.key("shift-enter");
    ui.type_text("two");
    ui.key("tab");
    ui.type_text("n");
    ui.key("shift-tab");
    ui.replace("1");
    ui.key("shift-enter");
    ui.type_text("2");
    assert_eq!((ui.cell(0, NAME), ui.cell(0, NOTE)), (text("1\n2"), text("n")));
    // An empty field that was NULL is NULL again.
    ui.click_field(NOTE);
    ui.key("backspace");
    assert_eq!(ui.cell(0, NOTE), Value::Null);
}

#[gpui_kit::test]
fn what_is_typed_in_the_pane_is_saved_and_discarded_with_the_rest(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.click_cell(2, 0);
    ui.click_field(NAME);
    ui.replace("Delta d");
    ui.with(|w, window, cx| w.active_data().unwrap().update(cx, |d, cx| d.discard(window, cx)));
    assert_eq!((ui.cell(2, NAME), ui.field(NAME).as_deref()), (text("Gamma"), Some("Gamma")));
    // A new row gets the default of a field that was typed in and emptied again.
    ui.with(|w, window, cx| w.active_data().unwrap().update(cx, |d, cx| d.add_row_to(Grid::Data, window, cx)));
    ui.click_cell(3, 0);
    ui.click_field(NAME);
    ui.type_text("Fourth row");
    ui.click_field(NOTE);
    ui.type_text("a");
    ui.key("backspace");
    // Saved from within the field.
    ui.with(|w, window, cx| w.active_data().unwrap().update(cx, |d, cx| d.commit(window, cx)));
    ui.until("the saved rows", |w, cx| w.active_data().is_some_and(|d| !d.read(cx).has_changes(cx) && d.read(cx).table.read(cx).delegate().rows.len() == 4));
    assert_eq!((ui.cell(3, NAME), ui.cell(3, NOTE)), (text("Fourth row"), text("new")));
}

#[gpui_kit::test]
fn a_sorted_result_is_not_edited_in_another_row(cx: &mut TestAppContext) {
    let mut ui = Ui::query(cx, "select id, name, note from books");
    ui.click_cell(0, NAME);
    ui.click_field(NAME);
    ui.replace("First one");
    ui.click_cell(1, NAME);
    assert_eq!((ui.cell(0, NAME), ui.field(NAME).as_deref()), (text("First one"), Some("Beta")));
    let t = ui.workspace.read_with(ui.cx, |w, cx| grid(w, cx)).unwrap();
    for _ in 0..2 {
        ui.window(|window, cx| {
            t.update(cx, |t, cx| {
                use gpui_kit::component::table::{ColumnSort, TableDelegate as _};
                t.delegate_mut().perform_sort(0, ColumnSort::Default, window, cx)
            })
        });
    }
    assert_eq!(ui.cell(2, NAME), text("First one"), "sorted from the last to the first");
    assert_eq!(ui.field(NAME), None, "no row is selected, so none can be edited by mistake");
}

#[gpui_kit::test]
fn switching_themes_keeps_pending_edits_and_restores_fonts(cx: &mut TestAppContext) {
    use crate::state::Appearance;
    use crate::theme::{self, Look, Palette, PaletteExt as _};
    use gpui_kit::component::Theme;

    let mut ui = Ui::table(cx);
    // The test text system may resolve the normal monospace to a fallback.
    let (original, mono) = ui.window(|_, cx| {
        let t = Theme::global(cx);
        (t.font_family.clone(), t.mono_font_family.clone())
    });
    let switch = |ui: &mut Ui<'_>, look, appearance| {
        ui.window(|window, cx| {
            cx.set_reduce_motion(true);
            let settings = &mut cx.global_mut::<AppState>().settings;
            settings.look = look;
            settings.appearance = appearance;
            theme::apply(Some(window), cx);
            let expected = Palette::of(look, appearance.is_dark(cx));
            let p = cx.palette();
            assert_eq!((p.dark, p.mono), (expected.dark, expected.mono));
            let t = Theme::global(cx);
            assert_eq!(t.background, expected.window);
            assert_eq!(t.table_even, expected.grid_alt_row);
            assert_eq!(t.button_primary, expected.accent);
            assert_eq!(t.highlight_theme.style.editor_background, Some(expected.window));
            if look == Look::Crayon {
                assert_eq!(t.font_family.as_ref(), "Quarry Shantell");
                assert_eq!(t.mono_font_family.as_ref(), "Comic Mono");
            } else if look == Look::Quarry || look == Look::Classic {
                assert_eq!((&t.font_family, &t.mono_font_family), (&original, &mono));
            }
        });
    };
    switch(&mut ui, Look::Crayon, Appearance::Light);
    ui.double_click_cell(0, NAME);
    ui.replace("Paper");
    ui.key("enter");
    for appearance in Appearance::ALL {
        for &look in Look::ALL {
            switch(&mut ui, look, appearance);
            assert_eq!(ui.cell(0, NAME), text("Paper"), "{look:?} {appearance:?}");
        }
    }
    switch(&mut ui, Look::Quarry, Appearance::Light);
    ui.with(|w, _, cx| assert!(w.active_data().unwrap().read(cx).has_changes(cx)));
}

mod tabs;
