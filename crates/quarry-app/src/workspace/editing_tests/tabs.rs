//! Use real pointer events for menu entry points, and the same commands as the
//! menu for operations where the relevant state is off screen.
use super::*;
use crate::workspace::Tab;
use crate::workspace::tab_bar::{Close, Command};

impl Ui<'_> {
    fn add_queries(&mut self, titles: &[&str]) {
        self.with(|w, window, cx| {
            for title in titles {
                w.open_sql(title.to_string(), format!("select '{title}'"), None, window, cx);
            }
        });
    }

    fn tab_click(&mut self, i: usize, button: MouseButton, count: usize) {
        let position = self.workspace.read_with(self.cx, |w, _| w.tab_scroll.bounds_for_item(i).unwrap().center());
        self.window(|window, cx| {
            mouse(window, MouseDownEvent { button, position, modifiers: Modifiers::default(), click_count: count, first_mouse: false }, cx)
        });
        self.window(|window, cx| mouse(window, MouseUpEvent { button, position, modifiers: Modifiers::default(), click_count: 1 }, cx));
    }

    fn command(&mut self, i: usize, action: Command) {
        self.with(|w, window, cx| w.tab_command(w.tabs[i].id, action, window, cx));
    }

    fn check_tabs(&mut self, names: &[&str], active: Option<usize>) {
        self.with(|w, _, cx| {
            let names_in_view: Vec<_> = w
                .tabs
                .iter()
                .map(|tab| {
                    let title = match &tab.content {
                        TabContent::Query(q) => q.read(cx).title.clone(),
                        TabContent::Later(quarry_core::tabs::OpenTab::Sql { title, .. }) => title.clone(),
                        _ => tab.content.item(cx).unwrap().name().to_string(),
                    };
                    match &tab.group {
                        Some(group) => format!("{group}/{title}"),
                        None => title,
                    }
                })
                .collect();
            assert_eq!(names_in_view, names);
            assert_eq!(w.active_tab, active);
        });
    }

    fn reopen(&mut self) {
        self.with(|w, window, cx| w.reopen_tab(window, cx));
    }
}

#[gpui_kit::test]
fn right_click_and_double_press_open_the_same_tab_menu(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.add_queries(&["One", "Two"]);
    ui.tab_click(0, MouseButton::Right, 1);
    ui.with(|w, _, _| assert!(w.tab_menu.is_some()));
    ui.check_tabs(&["One", "Two"], Some(1));
    ui.key("escape");
    ui.with(|w, _, _| assert!(w.tab_menu.is_none()));
    ui.tab_click(0, MouseButton::Left, 1);
    ui.with(|w, _, _| assert!(w.tab_menu.is_none()));
    ui.tab_click(0, MouseButton::Left, 2);
    ui.with(|w, _, _| assert!(w.tab_menu.is_some()));
    ui.key("down");
    ui.key("enter");
    ui.check_tabs(&["One", "One copy", "Two"], Some(1));
    ui.with(|w, _, _| assert!(w.tab_menu.is_none()));
}

#[gpui_kit::test]
fn close_relative_to_the_clicked_tab_and_restore_batches(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.add_queries(&["One", "Two", "Three", "Four"]);
    ui.command(1, Command::Close(Close::This));
    ui.check_tabs(&["One", "Three", "Four"], Some(2));
    ui.command(1, Command::Close(Close::Left));
    ui.check_tabs(&["Three", "Four"], Some(1));
    ui.add_queries(&["Five", "Six"]);
    ui.command(1, Command::Close(Close::Right));
    ui.check_tabs(&["Three", "Four"], Some(1));
    ui.reopen();
    ui.check_tabs(&["Three", "Four", "Five", "Six"], Some(3));
    ui.command(1, Command::Close(Close::Others));
    ui.check_tabs(&["Four"], Some(0));
    ui.reopen();
    ui.check_tabs(&["Three", "Four", "Five", "Six"], Some(3));
    ui.command(1, Command::Close(Close::All));
    ui.check_tabs(&[], None);
    ui.reopen();
    ui.check_tabs(&["Three", "Four", "Five", "Six"], Some(3));
}

#[gpui_kit::test]
fn groups_stay_together_and_restore_with_the_connection(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.add_queries(&["One", "Two", "Three", "Four"]);
    ui.command(0, Command::NewGroup);
    ui.type_text("Sales");
    ui.key("enter");
    ui.check_tabs(&["Sales/One", "Two", "Three", "Four"], Some(3));
    ui.command(2, Command::Move(Some("Sales".into())));
    ui.command(3, Command::Move(Some("Sales".into())));
    ui.check_tabs(&["Sales/One", "Sales/Three", "Sales/Four", "Two"], Some(2));
    ui.command(0, Command::Rename);
    ui.replace("Reports");
    ui.key("enter");
    ui.command(1, Command::Move(None));
    ui.check_tabs(&["Reports/One", "Reports/Four", "Three", "Two"], Some(1));
    ui.with(|w, window, cx| {
        w.keep_tabs(cx);
        w.restore_tabs(window, cx);
        assert!(matches!(w.tabs[0].content, TabContent::Later(_)));
        assert!(matches!(w.tabs[1].content, TabContent::Query(_)));
    });
    ui.check_tabs(&["Reports/One", "Reports/Four", "Three", "Two"], Some(1));
    ui.command(0, Command::Close(Close::Group));
    ui.check_tabs(&["Three", "Two"], Some(0));
    ui.reopen();
    ui.check_tabs(&["Reports/One", "Reports/Four", "Three", "Two"], Some(1));
    ui.command(1, Command::Ungroup);
    ui.check_tabs(&["One", "Four", "Three", "Two"], Some(1));
}

#[gpui_kit::test]
fn cancel_close_all_keeps_clean_tabs_and_staged_rows(cx: &mut TestAppContext) {
    let mut ui = Ui::table(cx);
    ui.double_click_cell(0, NAME);
    ui.replace("Unsaved");
    ui.key("enter");
    ui.add_queries(&["One", "Two"]);
    ui.command(2, Command::Close(Close::All));
    assert!(ui.popup());
    ui.key("escape");
    ui.check_tabs(&["books", "One", "Two"], Some(2));
    ui.with(|w, window, cx| {
        assert!(w.closed.is_empty());
        w.activate(0, window, cx);
    });
    assert_eq!(ui.cell(0, NAME), text("Unsaved"));
    ui.command(0, Command::Close(Close::Others));
    assert!(!ui.popup());
    ui.check_tabs(&["books"], Some(0));
    assert_eq!(ui.cell(0, NAME), text("Unsaved"));
}

#[gpui_kit::test]
fn closing_a_restored_edited_file_requires_confirmation(cx: &mut TestAppContext) {
    use quarry_core::tabs::OpenTab;
    let mut ui = Ui::open(cx);
    ui.add_queries(&["One"]);
    ui.with(|w, _, _| {
        w.tabs.push(Tab::new(
            TabContent::Later(OpenTab::Sql {
                title: "unsaved.sql".into(),
                sql: "select 42".into(),
                file: Some("unsaved.sql".into()),
                edited: true,
                saved_id: None,
            }),
            false,
        ));
    });
    ui.command(0, Command::Close(Close::Others));
    assert!(ui.popup());
    ui.key("escape");
    ui.check_tabs(&["One", "unsaved.sql"], Some(0));
    ui.command(0, Command::Close(Close::Others));
    ui.key("enter");
    ui.check_tabs(&["One"], Some(0));
}

#[gpui_kit::test]
fn group_menu_and_move_submenu_work_in_crayon(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.window(|window, cx| {
        cx.set_reduce_motion(true);
        cx.global_mut::<AppState>().settings.look = crate::theme::Look::Crayon;
        crate::theme::apply(Some(window), cx);
    });
    ui.add_queries(&["One", "Two", "Three"]);
    ui.tab_click(0, MouseButton::Right, 1);
    for key in ["down", "down", "enter"] {
        ui.key(key);
    }
    assert!(ui.popup());
    ui.type_text("Tests");
    ui.key("enter");
    ui.tab_click(2, MouseButton::Right, 1);
    for key in ["down", "down", "down", "right", "enter"] {
        ui.key(key);
    }
    ui.check_tabs(&["Tests/One", "Tests/Three", "Two"], Some(1));
    ui.with(|w, _, _| assert!(w.tab_menu.is_none()));
    // Click the group label at the leading edge of the first scroll item.
    let mut position = ui.workspace.read_with(ui.cx, |w, _| w.tab_scroll.bounds_for_item(0).unwrap().origin);
    position.x += px(12.);
    position.y += px(12.);
    let button = MouseButton::Left;
    ui.window(|window, cx| mouse(window, MouseDownEvent { button, position, modifiers: Modifiers::default(), click_count: 1, first_mouse: false }, cx));
    ui.window(|window, cx| mouse(window, MouseUpEvent { button, position, modifiers: Modifiers::default(), click_count: 1 }, cx));
    ui.key("down");
    ui.key("enter");
    ui.check_tabs(&["Tests/One", "Tests/Three", "Tests/SQL Query", "Two"], Some(2));
    ui.command(0, Command::Close(Close::OutsideGroup));
    ui.check_tabs(&["Tests/One", "Tests/Three", "Tests/SQL Query"], Some(2));
    ui.command(1, Command::Close(Close::Group));
    ui.check_tabs(&[], None);
    ui.key("secondary-shift-t");
    ui.check_tabs(&["Tests/One", "Tests/Three", "Tests/SQL Query"], Some(2));
}

#[gpui_kit::test]
fn duplicate_is_independent_of_a_saved_query_and_file(cx: &mut TestAppContext) {
    use quarry_core::tabs::OpenTab;
    let mut ui = Ui::open(cx);
    ui.with(|w, _, _| {
        w.tabs.push(Tab::new(
            TabContent::Later(OpenTab::Sql {
                title: "Report".into(),
                sql: "select 1".into(),
                file: Some("report.sql".into()),
                edited: true,
                saved_id: Some("a".into()),
            }),
            false,
        ));
    });
    ui.command(0, Command::Move(Some("Daily".into())));
    ui.command(0, Command::Duplicate);
    ui.check_tabs(&["Daily/Report", "Daily/Report copy"], Some(1));
    ui.with(|w, _, cx| {
        assert!(matches!(w.tabs[0].snapshot(cx).content, OpenTab::Sql { file: Some(_), saved_id: Some(_), edited: true, .. }));
        assert!(matches!(w.tabs[1].snapshot(cx).content, OpenTab::Sql { file: None, saved_id: None, edited: false, sql, .. } if sql == "select 1"));
        assert!(!w.active_query().unwrap().read(cx).running());
    });
}

#[gpui_kit::test]
fn preview_table_can_be_kept_or_grouped_and_reopened(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.window(|window, cx| {
        cx.global_mut::<AppState>().settings.look = crate::theme::Look::Classic;
        crate::theme::apply(Some(window), cx);
    });
    let preview = |ui: &mut Ui<'_>| {
        ui.with(|w, window, cx| {
            let table = w.session.table_ref(None, "books");
            w.open_item(Item { table, kind: ItemKind::Table, comment: None }, vec![], false, window, cx);
            assert!(w.tabs[0].preview);
        });
    };
    preview(&mut ui);
    ui.tab_click(0, MouseButton::Left, 2);
    ui.with(|w, _, _| {
        assert!(!w.tabs[0].preview);
        assert!(w.tab_menu.is_some());
    });
    ui.key("escape");
    ui.key("secondary-w");
    ui.check_tabs(&[], None);
    preview(&mut ui);
    ui.command(0, Command::Move(Some("Inventory".into())));
    ui.with(|w, _, _| assert!(!w.tabs[0].preview));
    ui.command(0, Command::Duplicate);
    ui.check_tabs(&["Inventory/books", "Inventory/books"], Some(1));
    ui.command(0, Command::Close(Close::Group));
    ui.reopen();
    ui.check_tabs(&["Inventory/books", "Inventory/books"], Some(1));
    ui.until("reopened table", |w, cx| w.active_data().is_some_and(|d| d.read(cx).table.read(cx).delegate().rows.len() == 3));
}
