# Adding a desktop theme

Each built-in theme has a single `THEME` constant under
[`crates/quarry-app/src/theme/`](../crates/quarry-app/src/theme).
[Quarry](../crates/quarry-app/src/theme/quarry.rs) defines every color.
[Classic](../crates/quarry-app/src/theme/classic.rs) inherits some of them.
[Crayon](../crates/quarry-app/src/theme/crayon.rs) also supplies fonts and animated artwork.

## Add a theme in two steps

1. Create `crates/quarry-app/src/theme/fern.rs`. This example changes the accent
   and uses Quarry's remaining colors. Each pair holds light and dark values in
   that order, written as `0xRRGGBB`.

   ```rust
   use super::{Colors, Definition, Style};

   pub(super) const THEME: Definition = Definition {
       label: "Fern",
       style: Style { custom_controls: true, ..Style::STANDARD },
       colors: Colors {
           accent: [0x1C6949, 0x307758],
           ..super::quarry::THEME.colors
       },
   };
   ```

2. Add `Fern => fern,` to the registry in
   [`theme.rs`](../crates/quarry-app/src/theme.rs).

   ```rust
   themes! {
       default Quarry => quarry,
       Classic => classic,
       Crayon => crayon,
       Fern => fern,
   }
   ```

Preferences lists themes in registry order. The picker switches to a scrollable
menu for more than four themes or labels longer than eight characters.
The lowercase variant name (`fern`) is the saved key. Keep it stable when
renaming the visible label. A missing or unknown key selects the default theme.

## Styling and artwork

Use `Style::STANDARD` for system fonts and standard component controls.
Set `custom_controls` to apply the palette to secondary buttons, inputs,
lists and tabs. Override `ui_font`, `mono_font`, `mono_grid`, corner radii
and shadows in the same constant as needed.

For custom drawing, keep the rendering code under the theme's own module.
See [Crayon's artwork](../crates/quarry-app/src/theme/crayon/art.rs) for
asset loading, font notices and motion handling. Shared views read
`cx.palette()` and use the [`Themed` helpers](../crates/quarry-app/src/theme/elements.rs).
Keep theme-specific decisions inside the theme module.

## Verify a change

Run `cargo test --locked -p quarry-app --features ui-tests`. Tests iterate
over the registry to check contrast, saved settings, switching with a pending
SQLite edit and the editor's colors.

Open Preferences with a workspace visible. Switch themes and appearances,
then restart the app to check persistence. For animated themes, check
the controls again with Reduce Motion enabled.
