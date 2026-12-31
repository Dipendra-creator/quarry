# Crayon assets

The reference is the `website` branch at `ca4728f`. The app embeds these files
so switching themes works offline.

- `fiber`, `fibl`, `wax`, `waxt`, `rule` and `f1` through `f3` come from
  `site/img/wax`. Keep the pencil frames at 480 × 320 with 32-pixel slices.
- `crayons`, `carton`, `pencil`, `swash` and `teal` are transparent renders
  adapted from `site/js/wax.js` and the eleven colours in `site/js/hero.js`.
  Separate layers let GPUI lift the crayons and draw the underline.
- The fonts are the site's WOFF2 subsets decompressed to TrueType. The three
  Shantell Sans faces had identical internal names. They use the family
  `Quarry Shantell` and distinct Regular, SemiBold and ExtraBold names here.
  Keep both license files with the fonts. Preferences displays them in Crayon.
