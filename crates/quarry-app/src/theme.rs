//! All built-in themes. Register a theme once here and define its values in
//! theme/<module>.rs. Views consume the resolved palette and semantic styles.

mod elements;
pub use elements::Themed;
use elements::Artwork;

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

#[derive(Clone)]
pub struct Palette {
    pub dark: bool,
    style: &'static Style,
    pub mono: &'static str,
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
    pub switch_selected: Hsla,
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
    pub danger_fill: Hsla,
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

// The variant name is also the stable, lowercase settings key. A label may
// change without invalidating saved preferences.
macro_rules! themes {
    (default $default:ident => $base:ident, $($variant:ident => $module:ident),* $(,)?) => {
        mod $base;
        $(mod $module;)*

        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Look {
            $($variant,)*
            // Opening settings from a build with other themes should preserve
            // the rest of the preferences. Serde requires this variant last.
            #[default]
            #[serde(other)]
            $default,
        }

        impl Look {
            pub const ALL: &'static [Self] = &[Self::$default, $(Self::$variant,)*];

            fn definition(self) -> &'static Definition {
                match self {
                    Self::$default => &$base::THEME,
                    $(Self::$variant => &$module::THEME,)*
                }
            }

            pub fn label(self) -> &'static str {
                self.definition().label
            }
        }
    };
}

themes! {
    default Quarry => quarry,
    Classic => classic,
    Crayon => crayon,
}

struct Definition {
    label: &'static str,
    colors: Colors,
    style: Style,
}

struct Style {
    ui_font: &'static str,
    mono_font: &'static str,
    mono_grid: bool,
    font_licenses: Option<&'static str>,
    /// Optional asset initialization. False selects platform fonts.
    load: Option<fn(&mut App) -> bool>,
    artwork: Option<&'static Artwork>,
    /// Use palette colors for the component library's secondary controls.
    custom_controls: bool,
    radius: f32,
    radius_lg: f32,
    shadow: bool,
}

impl Style {
    const STANDARD: Self = Self {
        ui_font: ".SystemUIFont",
        mono_font: MONO,
        mono_grid: false,
        font_licenses: None,
        load: None,
        artwork: None,
        custom_controls: false,
        radius: 4.,
        radius_lg: 8.,
        shadow: false,
    };
}

/// The two values in each pair are the light and dark appearances respectively.
struct Colors {
    window: [u32; 2],
    window_secondary: [u32; 2],
    sidebar: [u32; 2],
    title_bar: [u32; 2],
    separator: [u32; 2],
    border: [u32; 2],
    text: [u32; 2],
    data_text: [u32; 2],
    secondary_text: [u32; 2],
    icon: [u32; 2],
    capsule_hover: [u32; 2],
    button: [u32; 2],
    button_border: [u32; 2],
    button_hover: [u32; 2],
    segment_selected: [u32; 2],
    switch_selected: [u32; 2],
    selection: [u32; 2],
    selection_text: [u32; 2],
    hover: [u32; 2],
    grid_header: [u32; 2],
    grid_header_border: [u32; 2],
    grid_row: [u32; 2],
    grid_alt_row: [u32; 2],
    added: [u32; 2],
    deleted: [u32; 2],
    modified: [u32; 2],
    primary_key: [u32; 2],
    null_value: [u32; 2],
    tab: [u32; 2],
    tab_selected: [u32; 2],
    workspace_tab_selected: [u32; 2],
    accent: [u32; 2],
    danger: [u32; 2],
    danger_fill: [u32; 2],
    success: [u32; 2],
    warning: [u32; 2],
    keyword: [u32; 2],
    string: [u32; 2],
    number: [u32; 2],
    comment: [u32; 2],
    function: [u32; 2],
    type_: [u32; 2],
    chart: [[u32; 8]; 2],
    status: [[u32; 6]; 2],
    status_text: [[u32; 6]; 2],
}

impl Palette {
    /// Behind a cell that holds the text that is looked for.
    pub fn found(&self) -> Hsla {
        self.chart[3].opacity(0.35)
    }

    pub fn font_licenses(&self) -> Option<&'static str> {
        self.style.font_licenses
    }

    pub fn of(look: Look, dark: bool) -> Self {
        let theme = look.definition();
        let colors = &theme.colors;
        let side = usize::from(dark);
        let color = |pair: [u32; 2]| c(pair[side]);
        Self {
            style: &theme.style,
            dark,
            mono: theme.style.mono_font,
            window: color(colors.window),
            window_secondary: color(colors.window_secondary),
            sidebar: color(colors.sidebar),
            title_bar: color(colors.title_bar),
            separator: color(colors.separator),
            border: color(colors.border),
            text: color(colors.text),
            data_text: color(colors.data_text),
            secondary_text: color(colors.secondary_text),
            icon: color(colors.icon),
            capsule_hover: color(colors.capsule_hover),
            button: color(colors.button),
            button_border: color(colors.button_border),
            button_hover: color(colors.button_hover),
            segment_selected: color(colors.segment_selected),
            switch_selected: color(colors.switch_selected),
            selection: color(colors.selection),
            selection_text: color(colors.selection_text),
            hover: color(colors.hover),
            grid_header: color(colors.grid_header),
            grid_header_border: color(colors.grid_header_border),
            grid_row: color(colors.grid_row),
            grid_alt_row: color(colors.grid_alt_row),
            added: color(colors.added),
            deleted: color(colors.deleted),
            modified: color(colors.modified),
            primary_key: color(colors.primary_key),
            null_value: color(colors.null_value),
            tab: color(colors.tab),
            tab_selected: color(colors.tab_selected),
            workspace_tab_selected: color(colors.workspace_tab_selected),
            accent: color(colors.accent),
            danger: color(colors.danger),
            danger_fill: color(colors.danger_fill),
            success: color(colors.success),
            warning: color(colors.warning),
            syntax: Syntax {
                keyword: color(colors.keyword),
                string: color(colors.string),
                number: color(colors.number),
                comment: color(colors.comment),
                function: color(colors.function),
                type_: color(colors.type_),
            },
            chart: colors.chart[side].map(c),
            status: colors.status[side].map(c),
            status_text: colors.status_text[side].map(c),
        }
    }

    pub fn switch_idle_text(&self) -> Hsla {
        if self.dark { self.secondary_text } else { self.icon }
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
    let mut p = Palette::of(look, dark);
    let style = p.style;
    let mut ui_font = style.ui_font;
    if style.load.is_some_and(|load| !load(cx)) {
        p.mono = MONO;
        ui_font = Style::STANDARD.ui_font;
    }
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
        t.button_danger = p.danger_fill;
        t.button_danger_hover = p.danger_fill.opacity(0.9);
        t.button_danger_active = p.danger_fill.opacity(0.8);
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
        // Theme::change only resets the family if the base theme specifies one.
        t.font_family = ui_font.into();
        t.mono_font_family = p.mono.into();
        if style.custom_controls {
            t.button = p.button;
            t.button_foreground = p.text;
            t.button_hover = p.button_hover;
            t.button_active = p.segment_selected;
            t.button_secondary = p.window_secondary;
            t.button_secondary_hover = p.button_hover;
            t.button_secondary_active = p.segment_selected;
            t.button_secondary_foreground = p.text;
            t.muted = p.window_secondary;
            t.secondary = p.window_secondary;
            t.secondary_foreground = p.text;
            t.list_even = p.grid_alt_row;
            t.list_head = p.grid_header;
            t.tab_active_foreground = p.text;
            t.tab_foreground = p.secondary_text;
            t.input = p.button_border;
        }
        t.mono_font_size = text.0 + px(1.);
        t.radius = px(style.radius);
        t.radius_lg = px(style.radius_lg);
        t.shadow = style.shadow;
    });
    cx.set_global(p);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_theme_keys_stay_compatible() {
        use crate::state::Settings;
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap().look, Look::Quarry);
        for (key, look) in [("quarry", Look::Quarry), ("classic", Look::Classic), ("crayon", Look::Crayon)] {
            let settings: Settings = serde_json::from_value(serde_json::json!({ "look": key })).unwrap();
            assert_eq!(settings.look, look);
            assert_eq!(serde_json::to_value(settings).unwrap()["look"], key);
        }
    }

    #[test]
    fn unavailable_theme_preserves_other_preferences() {
        use crate::state::{Appearance, Settings};
        let settings: Settings = serde_json::from_str(r#"{"look":"unavailable","appearance":"dark","text_size":16,"check_updates":false}"#).unwrap();
        assert_eq!(settings.look, Look::Quarry);
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.text_size, 16);
        assert!(!settings.check_updates);
    }

    #[test]
    fn registered_themes_are_distinct_and_round_trip() {
        use crate::state::{Appearance, Settings};
        let mut names = std::collections::HashSet::new();
        for &look in Look::ALL {
            let label = look.label().trim();
            assert!(!label.is_empty() && names.insert(label.to_lowercase()), "Invalid theme label {label:?}");
            for appearance in Appearance::ALL {
                let settings = Settings { look, appearance, text_size: 18, ..Settings::default() };
                let saved = serde_json::to_vec(&settings).unwrap();
                let restored: Settings = serde_json::from_slice(&saved).unwrap();
                assert_eq!((restored.look, restored.appearance, restored.text_size), (look, appearance, 18));
            }
        }
    }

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
        for &look in Look::ALL {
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
                for (what, fill) in [("selection", p.selection), ("accent", p.accent), ("warning", p.warning), ("danger button", p.danger_fill)] {
                    check(what, p.selection_text, fill, 4.5);
                }
                for on in [p.button, p.button_hover, p.segment_selected, p.switch_selected, p.tab_selected, p.workspace_tab_selected] {
                    check("control text", p.text, on, 4.5);
                }
                check("idle switch", p.switch_idle_text(), p.sidebar, 4.5);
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
