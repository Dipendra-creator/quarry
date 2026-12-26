//! The looks of the app, each with a light and a dark side, plus the mapping
//! onto the component library's theme.

use gpui_kit::BorrowAppContext as _;
use gpui_kit::component::highlighter::{HighlightTheme, ThemeStyle};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, Pixels, Window, px, rgb};
#[cfg(test)]
use gpui_kit::white;

use crate::state::AppState;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// A 0xRRGGBB color.
pub fn hex(rgb: u32) -> Hsla {
    c(rgb)
}

/// Fill of a button that does harm, under light text, in every look.
const DANGER_FILL: u32 = 0xB23A2C;

const CHART_LIGHT: [u32; 8] = [0x0A8F80, 0xE0702C, 0x5560DB, 0xC99700, 0xC24C9E, 0x5C8A1E, 0x2C8FD1, 0xC8403F];
const CHART_DARK: [u32; 8] = [0x1FA596, 0xDC6F33, 0x7F88F0, 0xBE9216, 0xD564B0, 0x78A336, 0x3F9BDB, 0xDE5F5C];

#[derive(Clone)]
pub struct Palette {
    pub dark: bool,
    pub window: Hsla,
    pub window_secondary: Hsla,
    pub sidebar: Hsla,
    pub title_bar: Hsla,
    pub separator: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub data_text: Hsla,
    pub secondary_text: Hsla,
    pub icon: Hsla,
    pub capsule_hover: Hsla,
    pub button: Hsla,
    pub button_border: Hsla,
    pub button_hover: Hsla,
    pub segment_selected: Hsla,
    pub selection: Hsla,
    pub selection_text: Hsla,
    pub hover: Hsla,
    pub grid_header: Hsla,
    pub grid_header_border: Hsla,
    pub grid_row: Hsla,
    pub grid_alt_row: Hsla,
    pub added: Hsla,
    pub deleted: Hsla,
    pub modified: Hsla,
    pub primary_key: Hsla,
    pub null_value: Hsla,
    pub tab: Hsla,
    pub tab_selected: Hsla,
    pub workspace_tab_selected: Hsla,
    pub accent: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    /// Fill of a control that says "careful", under white text.
    pub warning: Hsla,
    pub syntax: Syntax,
    /// Series colors of charts, always used in this order. Checked for
    /// neighbors that color-blind readers can tell apart.
    pub chart: [Hsla; 8],
    /// Title-bar status background, index = connection status color.
    pub status: [Hsla; 6],
    /// Title-bar status text, index = connection status color.
    pub status_text: [Hsla; 6],
}

/// Colors of SQL and JSON text.
#[derive(Clone)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub comment: Hsla,
    pub function: Hsla,
    pub type_: Hsla,
}

/// A look, each with a light and a dark side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Stone greys with a teal accent.
    #[default]
    Quarry,
    /// Cool greys with a blue accent, close to what many desktop clients use.
    Classic,
}

impl Look {
    pub const ALL: [Look; 2] = [Look::Quarry, Look::Classic];

    pub fn label(self) -> &'static str {
        match self {
            Look::Quarry => "Quarry",
            Look::Classic => "Classic",
        }
    }
}

impl Palette {
    /// Behind a cell that holds the text that is looked for.
    pub fn found(&self) -> Hsla {
        self.chart[3].opacity(0.35)
    }

    pub fn of(look: Look, dark: bool) -> Self {
        match (look, dark) {
            (Look::Quarry, false) => Self::quarry_light(),
            (Look::Quarry, true) => Self::quarry_dark(),
            (Look::Classic, false) => Self::classic_light(),
            (Look::Classic, true) => Self::classic_dark(),
        }
    }

    fn quarry_light() -> Self {
        Self {
            dark: false,
            window: c(0xFCFBF9),
            window_secondary: c(0xF4F1EC),
            sidebar: c(0xF4F1EC),
            title_bar: c(0xFAF8F5),
            separator: c(0xDDD7CD),
            border: c(0xE4DED4),
            text: c(0x1F1C18),
            data_text: c(0x2A2621),
            secondary_text: c(0x6F675C),
            icon: c(0x453F37),
            capsule_hover: c(0xECE7DF),
            button: c(0xFFFEFC),
            button_border: c(0xDAD3C7),
            button_hover: c(0xE3EFEC),
            segment_selected: c(0xDED7CB),
            selection: c(0x0B7A6E),
            selection_text: c(0xFFFEFC),
            hover: c(0xE4F0EC),
            grid_header: c(0xF7F4EF),
            grid_header_border: c(0xEAE5DC),
            grid_row: c(0xFCFBF9),
            grid_alt_row: c(0xF7F5F0),
            added: c(0xD3EBCB),
            deleted: c(0xF3C4BB),
            modified: c(0xF8E2A6),
            primary_key: c(0xA95410),
            null_value: c(0x7A5FA0),
            tab: c(0xEFEBE4),
            tab_selected: c(0xFCFBF9),
            workspace_tab_selected: c(0xE9E4DB),
            accent: c(0x0B7A6E),
            danger: c(0xB93A2B),
            success: c(0x2F7A35),
            warning: c(0xB9500A),
            syntax: Syntax { keyword: c(0x7A3E9D), string: c(0x2F7A35), number: c(0xA84E1A), comment: c(0x736B5F), function: c(0x0B6A85), type_: c(0x0B7568) },
            chart: CHART_LIGHT.map(c),
            status: [c(0xFCFBF9), c(0xD3EBCB), c(0xE9E6E1), c(0xCFE3F2), c(0xF6E9B8), c(0xF6D3CC)],
            status_text: [c(0x2A2621), c(0x1F5E2A), c(0x55504A), c(0x1D4E78), c(0x6B4E0A), c(0x7E2318)],
        }
    }

    fn quarry_dark() -> Self {
        Self {
            dark: true,
            window: c(0x1C1B19),
            window_secondary: c(0x242220),
            sidebar: c(0x22201E),
            title_bar: c(0x282623),
            separator: c(0x100F0E),
            border: c(0x3B3834),
            text: c(0xF1EDE6),
            data_text: c(0xDAD5CC),
            secondary_text: c(0xA8A196),
            icon: c(0xDDD7CC),
            capsule_hover: c(0x3A3731),
            button: c(0x302D2A),
            button_border: c(0x45413C),
            button_hover: c(0x23403B),
            segment_selected: c(0x4A4640),
            selection: c(0x17695F),
            selection_text: c(0xF7F4EF),
            hover: c(0x2C3A37),
            grid_header: c(0x272522),
            grid_header_border: c(0x36332F),
            grid_row: c(0x1C1B19),
            grid_alt_row: c(0x23211F),
            added: c(0x355E33),
            deleted: c(0x7A332B),
            modified: c(0x71551A),
            primary_key: c(0xE9A15C),
            null_value: c(0xB79DDB),
            tab: c(0x2B2926),
            tab_selected: c(0x211F1D),
            workspace_tab_selected: c(0x343130),
            accent: c(0x167D70),
            danger: c(0xF0806F),
            success: c(0x86C47A),
            warning: c(0xB2510F),
            syntax: Syntax { keyword: c(0xC79BE8), string: c(0x9CCB86), number: c(0xF0A878), comment: c(0x968F83), function: c(0x7CC3DC), type_: c(0x6CCDBE) },
            chart: CHART_DARK.map(c),
            status: [c(0x282623), c(0x2F5531), c(0x46433E), c(0x1F4A6B), c(0x6A5115), c(0x742B22)],
            status_text: [c(0xF1EDE6), c(0xD6EFCF), c(0xEAE6DF), c(0xCFE5F5), c(0xF7E7B4), c(0xF9D8D1)],
        }
    }

    fn classic_light() -> Self {
        Self {
            dark: false,
            window: c(0xFDFDFE),
            window_secondary: c(0xF2F3F6),
            sidebar: c(0xEFF1F4),
            title_bar: c(0xF8F9FB),
            separator: c(0xD3D7DD),
            border: c(0xE1E4E9),
            text: c(0x16181D),
            data_text: c(0x1D2026),
            secondary_text: c(0x626975),
            icon: c(0x3C424C),
            capsule_hover: c(0xE9ECF1),
            button: c(0xFEFEFF),
            button_border: c(0xD7DBE2),
            button_hover: c(0xE2ECF9),
            segment_selected: c(0xD9DDE5),
            selection: c(0x2C67C8),
            selection_text: c(0xFDFDFE),
            hover: c(0xE5EEFB),
            grid_header: c(0xF6F7F9),
            grid_header_border: c(0xE8EAEE),
            grid_row: c(0xFDFDFE),
            grid_alt_row: c(0xF4F6F9),
            added: c(0xCFEAD3),
            deleted: c(0xF4C3C7),
            modified: c(0xFBE3A2),
            primary_key: c(0xA95804),
            null_value: c(0x4A6FA8),
            tab: c(0xE9ECF0),
            tab_selected: c(0xFDFDFE),
            workspace_tab_selected: c(0xE4E8EE),
            accent: c(0x2C67C8),
            danger: c(0xC23038),
            success: c(0x2B7D44),
            warning: c(0xBC5209),
            syntax: Syntax { keyword: c(0x1F5FBF), string: c(0x23793F), number: c(0xAE4C0E), comment: c(0x666E7D), function: c(0x7446B8), type_: c(0x0C7280) },
            chart: CHART_LIGHT.map(c),
            status: [c(0xFDFDFE), c(0xCFEAD3), c(0xE6E9ED), c(0xC9DDF7), c(0xFAEBB5), c(0xF8D2D3)],
            status_text: [c(0x1D2026), c(0x1C5F33), c(0x4F5661), c(0x1B4A85), c(0x6B500B), c(0x801E26)],
        }
    }

    fn classic_dark() -> Self {
        Self {
            dark: true,
            window: c(0x1D2025),
            window_secondary: c(0x252930),
            sidebar: c(0x23272D),
            title_bar: c(0x292D34),
            separator: c(0x121418),
            border: c(0x3A3F48),
            text: c(0xF0F2F5),
            data_text: c(0xD3D8DF),
            secondary_text: c(0xA0A8B4),
            icon: c(0xD5DAE2),
            capsule_hover: c(0x373C45),
            button: c(0x30353D),
            button_border: c(0x434954),
            button_hover: c(0x263A57),
            segment_selected: c(0x48505C),
            selection: c(0x2A5596),
            selection_text: c(0xF5F7FA),
            hover: c(0x2B3644),
            grid_header: c(0x272B32),
            grid_header_border: c(0x343942),
            grid_row: c(0x1D2025),
            grid_alt_row: c(0x23272D),
            added: c(0x2E5E3D),
            deleted: c(0x7A2F38),
            modified: c(0x6C561C),
            primary_key: c(0xEBA75A),
            null_value: c(0x8FB1E6),
            tab: c(0x2B3037),
            tab_selected: c(0x22262C),
            workspace_tab_selected: c(0x343A44),
            accent: c(0x316CCB),
            danger: c(0xF07F83),
            success: c(0x7CC68D),
            warning: c(0xB2510F),
            syntax: Syntax { keyword: c(0x7FB0F5), string: c(0x93CF98), number: c(0xF2AE72), comment: c(0x8F97A4), function: c(0xC3A3F0), type_: c(0x6FC9D4) },
            chart: CHART_DARK.map(c),
            status: [c(0x292D34), c(0x28553A), c(0x454B56), c(0x20487C), c(0x665317), c(0x712834)],
            status_text: [c(0xF0F2F5), c(0xD0EFD8), c(0xE7EAEE), c(0xCDE0FA), c(0xF8E9B6), c(0xFAD6D9)],
        }
    }

    /// Color of an environment tag shown next to a connection name.
    pub fn tag(&self, tag: quarry_core::ConnTag) -> Hsla {
        use quarry_core::ConnTag::*;
        let (light, dark) = match tag {
            Production => (0xBC362A, 0xEE7A69),
            Local => (0x3A7A3F, 0x82C07B),
            Staging => (0x3565C0, 0x7EA6EE),
            Development => (0x137670, 0x5DBDB3),
            Testing => (0x9A580C, 0xE3A04E),
            None => (0x6F6A62, 0xA39C91),
        };
        c(if self.dark { dark } else { light })
    }

    /// Badge color standing in for each vendor logo.
    pub fn driver(&self, driver: quarry_core::DriverKind) -> Hsla {
        use quarry_core::DriverKind::*;
        match driver {
            Postgres => c(0x35648C),
            MySql => c(0x1E6E86),
            MariaDb => c(0x8A5F3E),
            Sqlite => c(0x2A74AE),
            SqlServer => c(0xB03A35),
            CockroachDb => c(0x6246D6),
            YugabyteDb => c(0xC24C1B),
            TiDb => c(0xC22A2F),
            ClickHouse => c(0x8A6D00),
            Redis => c(0xB8382B),
            MongoDb => c(0x1F6B4A),
        }
    }

}

impl Global for Palette {}

/// The size of text in tables, as set in Preferences.
#[derive(Clone, Copy)]
struct DataText(Pixels);
impl Global for DataText {}

/// How much wider columns are than at the usual size of text.
pub fn text_scale(cx: &App) -> f32 {
    (data_text(cx) / UI_TEXT).max(1.)
}

/// Gives a table its column widths again when the size of its text changes.
pub fn follow_text_size(cx: &mut gpui_kit::Context<gpui_kit::component::table::TableState<crate::grid::GridDelegate>>) {
    let mut last = data_text(cx);
    cx.observe_global::<DataText>(move |t, cx| {
        let now = data_text(cx);
        if std::mem::replace(&mut last, now) != now {
            t.refresh(cx);
        }
    })
    .detach();
}

pub fn data_text(cx: &App) -> Pixels {
    cx.try_global::<DataText>().map_or(UI_TEXT, |t| t.0)
}

/// Makes it one step larger or smaller, and keeps it so.
pub fn step_text(larger: bool, cx: &mut App) {
    use crate::state::TEXT_SIZES;
    cx.update_global::<AppState, _>(|st, _| {
        let now = st.settings.text_size;
        let next = if larger { TEXT_SIZES.iter().find(|s| **s > now) } else { TEXT_SIZES.iter().rev().find(|s| **s < now) };
        st.settings.text_size = next.copied().unwrap_or(now);
        st.settings.save();
    });
    apply(None, cx);
}

pub trait PaletteExt {
    fn palette(&self) -> &Palette;
}

impl PaletteExt for App {
    fn palette(&self) -> &Palette {
        self.global::<Palette>()
    }
}

/// Monospace font every platform ships: Consolas does not exist on macOS or
/// Linux, where text set in it fell back to a proportional font.
#[cfg(windows)]
pub const MONO: &str = "Consolas";
#[cfg(target_os = "macos")]
pub const MONO: &str = "Menlo";
#[cfg(not(any(windows, target_os = "macos")))]
pub const MONO: &str = "DejaVu Sans Mono";
pub const UI_TEXT: Pixels = px(12.);

/// The editor's colors, in the shape the component library reads.
fn highlight_theme(p: &Palette) -> HighlightTheme {
    let base = if p.dark { HighlightTheme::default_dark() } else { HighlightTheme::default_light() };
    let mut theme = (*base).clone();
    let style = |color: Hsla| serde_json::from_value::<ThemeStyle>(serde_json::json!({ "color": css(color) })).ok();
    theme.style.editor_background = Some(p.window);
    theme.style.editor_foreground = Some(p.data_text);
    theme.style.editor_active_line = Some(p.grid_alt_row);
    theme.style.editor_line_number = Some(p.secondary_text);
    theme.style.editor_active_line_number = Some(p.text);
    let s = &mut theme.style.syntax;
    s.keyword = style(p.syntax.keyword);
    s.string = style(p.syntax.string);
    s.string_escape = style(p.syntax.number);
    s.string_special = style(p.syntax.string);
    s.number = style(p.syntax.number);
    s.boolean = style(p.syntax.number);
    s.constant = style(p.syntax.number);
    s.comment = style(p.syntax.comment);
    s.comment_doc = style(p.syntax.comment);
    s.function = style(p.syntax.function);
    s.type_ = style(p.syntax.type_);
    s.attribute = style(p.syntax.type_);
    s.property = style(p.data_text);
    s.variable = style(p.data_text);
    s.operator = style(p.secondary_text);
    theme
}

/// "#RRGGBB"
fn css(color: Hsla) -> String {
    let c = color.to_rgb();
    let part = |v: f32| (v * 255.).round() as u8;
    format!("#{:02X}{:02X}{:02X}", part(c.r), part(c.g), part(c.b))
}

/// Applies the look and side that the settings ask for.
pub fn apply(window: Option<&mut Window>, cx: &mut App) {
    let (look, dark, text) = {
        let s = &AppState::get(cx).settings;
        (s.look, s.appearance.is_dark(cx), DataText(px(s.text_size.clamp(9, 32) as f32)))
    };
    let p = Palette::of(look, dark);
    cx.set_global(text);
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, window, cx);
    Theme::update(cx, |t| {
        t.background = p.window;
        t.foreground = p.text;
        t.border = p.border;
        t.input = p.border;
        t.muted_foreground = p.secondary_text;
        t.title_bar = p.title_bar;
        t.title_bar_border = p.separator;
        t.sidebar = p.sidebar;
        t.sidebar_border = p.separator;
        t.popover = p.window;
        t.popover_foreground = p.text;
        t.primary = p.accent;
        t.primary_hover = p.accent.opacity(0.9);
        t.primary_active = p.accent.opacity(0.8);
        t.primary_foreground = p.selection_text;
        t.button_primary = p.accent;
        t.button_primary_hover = p.accent.opacity(0.9);
        t.button_primary_active = p.accent.opacity(0.8);
        t.button_primary_foreground = p.selection_text;
        t.button_danger = c(DANGER_FILL);
        t.button_danger_hover = c(DANGER_FILL).opacity(0.9);
        t.button_danger_active = c(DANGER_FILL).opacity(0.8);
        t.button_danger_foreground = p.selection_text;
        t.ring = p.accent;
        t.progress_bar = p.accent;
        t.link = p.accent;
        t.link_hover = p.accent;
        t.link_active = p.accent;
        t.danger = p.danger;
        t.success = p.success;
        t.highlight_theme = std::sync::Arc::new(highlight_theme(&p));
        t.accent = p.hover;
        t.accent_foreground = p.text;
        t.list_active = p.selection;
        t.list_active_border = p.selection;
        t.list_hover = p.hover;
        t.table = p.grid_row;
        t.table_even = p.grid_alt_row;
        t.table_head = p.grid_header;
        t.table_head_foreground = p.text;
        t.table_hover = p.grid_row;
        // Drawn over the cell, so it must let the text show through.
        t.table_active = p.selection.opacity(0.28);
        t.table_active_border = p.selection;
        t.table_row_border = p.grid_header_border;
        t.tab_bar = p.tab;
        t.tab_active = p.tab_selected;
        t.selection = p.accent.opacity(if dark { 0.45 } else { 0.25 });
        t.font_size = px(13.);
        t.mono_font_family = MONO.into();
        t.mono_font_size = text.0 + px(1.);
        t.radius = px(4.);
        t.radius_lg = px(8.);
        t.shadow = false;
    });
    cx.set_global(p);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG contrast ratio.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let light = |c: Hsla| {
            let c = c.to_rgb();
            let part = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
        };
        let (x, y) = (light(a), light(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_is_readable_in_every_look() {
        use quarry_core::{ConnTag, DriverKind};
        let mut bad = vec![];
        for look in Look::ALL {
            for dark in [false, true] {
                let p = Palette::of(look, dark);
                let mut check = |what: &str, text: Hsla, on: Hsla, least: f32| {
                    let r = contrast(text, on);
                    if r < least {
                        bad.push(format!("{} dark={dark} {what}: {r:.2} < {least}", look.label()));
                    }
                };
                for on in [p.window, p.window_secondary, p.sidebar, p.title_bar, p.grid_row, p.grid_alt_row, p.grid_header, p.tab] {
                    check("text", p.text, on, 7.);
                    check("data", p.data_text, on, 7.);
                    check("secondary", p.secondary_text, on, 4.5);
                }
                for (what, color) in [("danger", p.danger), ("success", p.success), ("primary key", p.primary_key), ("null", p.null_value)] {
                    check(what, color, p.window, 4.5);
                    check(what, color, p.grid_alt_row, 4.5);
                }
                for s in [p.syntax.keyword, p.syntax.string, p.syntax.number, p.syntax.comment, p.syntax.function, p.syntax.type_] {
                    check("syntax", s, p.window, 4.5);
                }
                for (what, fill) in [("selection", p.selection), ("accent", p.accent), ("warning", p.warning), ("danger button", c(DANGER_FILL))] {
                    check(what, p.selection_text, fill, 4.5);
                }
                check("accent icon", p.accent, p.window, 3.);
                for on in [p.added, p.deleted, p.modified, p.hover, p.button_hover] {
                    check("row color", p.data_text, on, 4.5);
                }
                for (i, (text, on)) in p.status_text.into_iter().zip(p.status).enumerate() {
                    check(&format!("status {i}"), text, on, 4.5);
                }
                for tag in ConnTag::ALL {
                    check(tag.label(), p.tag(tag), p.window, 4.5);
                }
                for d in DriverKind::ALL {
                    check(d.label(), white(), p.driver(d), 4.5);
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn css_colors() {
        assert_eq!(css(c(0x0B7A6E)), "#0B7A6E");
        assert_eq!(css(c(0xFFFEFC)), "#FFFEFC");
    }
}
