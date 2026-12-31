use super::{Colors, Definition, Style};

mod art;

pub(super) const THEME: Definition = Definition {
    label: "Crayon",
    style: Style {
        ui_font: "Quarry Shantell",
        mono_font: "Comic Mono",
        mono_grid: true,
        custom_controls: true,
        load: Some(art::load),
        artwork: Some(&art::ARTWORK),
        font_licenses: Some(concat!(
            "Comic Mono\n\n", include_str!("../../assets/crayon/Comic-Mono-LICENSE.txt"),
            "\n\nShantell Sans\n\n", include_str!("../../assets/crayon/Shantell-Sans-LICENSE.txt"),
        )),
        ..Style::STANDARD
    },
    colors: Colors {
        // [light, dark], in 0xRRGGBB.
        window: [0xFFFEFB, 0x26272C],
        window_secondary: [0xF6F3EA, 0x303137],
        sidebar: [0xF6F3EA, 0x303137],
        title_bar: [0xFDFCF8, 0x292A30],
        separator: [0x918E88, 0x74757B],
        border: [0xC9C6BD, 0x54555D],
        text: [0x26262B, 0xFFFDF6],
        data_text: [0x26262B, 0xF4F1E8],
        secondary_text: [0x55545A, 0xC2C1BC],
        icon: [0x3A3A40, 0xF4F1E8],
        capsule_hover: [0xFFE699, 0x61552F],
        button: [0xFFFEFB, 0x36373E],
        button_border: [0x747379, 0xA19F9A],
        button_hover: [0xFFF0BB, 0x534A2F],
        segment_selected: [0xFFDA5B, 0x755616],
        switch_selected: [0xFFDA5B, 0x755616],
        selection: [0x096D62, 0x12695F],
        selection_text: [0xFFFFFF, 0xFFFFFF],
        hover: [0xD6F2E9, 0x244841],
        grid_header: [0xF6F3EA, 0x35363C],
        grid_header_border: [0xCDCBC4, 0x4A4B51],
        grid_row: [0xFFFEFB, 0x26272C],
        grid_alt_row: [0xFAF8F0, 0x2C2D33],
        added: [0xBDE6A3, 0x325630],
        deleted: [0xFAB3A7, 0x6E3430],
        modified: [0xFFDA5B, 0x70541D],
        primary_key: [0xA34309, 0xFFB877],
        null_value: [0x7B3FA6, 0xDAB1FF],
        tab: [0xF3EFE4, 0x323338],
        tab_selected: [0xFFFEFB, 0x414248],
        workspace_tab_selected: [0xFFE599, 0x645023],
        accent: [0x0B7A6E, 0x138579],
        danger: [0xB8321F, 0xFF9785],
        success: [0x2D7133, 0xA9D98B],
        warning: [0xAE4209, 0xAD430E],
        // SQL and JSON
        keyword: [0x7B3FA6, 0xD7A8FF],
        string: [0x27733F, 0xA9D98B],
        number: [0xB4450D, 0xFFAB6A],
        comment: [0x66656A, 0xABAAB2],
        function: [0x344AB0, 0x91BFFF],
        type_: [0x0B7568, 0x68DBC3],
        ..super::quarry::THEME.colors
    },
};
