# Quarry website

A static site, drawn in pencil and crayon. Plain HTML, CSS and JavaScript: no build step, no tracking, nothing loaded from other sites.

## Run it

```
python3 -m http.server 8080 -d site
```

Then open http://localhost:8080.

## Deploy it

Serve the `site/` folder as it is. With nginx, inside the server block of the domain:

```
root /var/www/quarry-site/site;
index index.html;
gzip on;
gzip_types text/css text/javascript application/javascript image/svg+xml;
```

Serve the folder at the domain root, with directory indexes enabled. On nginx, redirect explicit index filenames to the canonical URLs. Match the original request so the internal directory index still works.

```nginx
if ($request_uri ~ "^(/(?:(?:guides/join-postgresql-mysql-excel|tableplus-alternative|database-client-alternatives)/)?)index[.]html(?:[?]|$)") {
    return 301 https://quarry.revvlabs.tech$1$is_args$args;
}
```

## Search and release checks

The homepage, [SQL guide](site/guides/join-postgresql-mysql-excel/index.html), [TablePlus comparison](site/tableplus-alternative/index.html) and [database client comparison](site/database-client-alternatives/index.html) have their own canonical URLs, social previews and JSON-LD. Keep the public URLs in sync with `site/sitemap.xml`, `site/robots.txt` and the base URL in `scripts/check_site.py`. Only add pages that should appear in search. Keep the list of supported databases in the homepage HTML. The illustrations use the matching names in `site/js/hero.js`.

Keep comparisons in the HTML so the directory works without JavaScript. Give each client a stable section ID, a heading linked to that ID and a link to the vendor or project's source. Keep the client count in the homepage, directory and metadata in sync. Recheck the comparison pages against their linked sources before updating the review date. When database support changes, update the compatibility checklist and the summary below it.

Run `python3 scripts/check_site.py --update` after changing site files to refresh the CSS and JavaScript version strings and file checksums. Run `python3 scripts/check_site.py` to check the sitemap, canonical links, page metadata, local paths, fragments and checksums without writing files. No Python packages are required.

`SHA256SUMS.txt` lists every file: run `sha256sum -c SHA256SUMS.txt` (on macOS, `shasum -a 256 -c SHA256SUMS.txt`).

## What is where

- `site/js/wax.js`: draws wax crayon and pencil on canvas
- `site/js/hero.js`: the opening, a crayon box that draws the app
- `site/js/site.js`: the other sections and their interactive parts
- `site/css/site.css`: the styles, with the texture tiles in `site/img/wax/`
- `site/vendor/`: GSAP and ScrollTrigger, with their license note
- `site/fonts/`: Shantell Sans and Comic Mono, with their licenses

## Desktop theme previews

The home page's [theme picker](site/js/themes.js) shows the desktop app rendered
from `main` at `cad6774`, with the dashboard from `v0.9.0`. The SQLite fixture uses the categories and monthly
revenue from `site/js/hero.js` and a sample products table. The images contain
no user data. The default preview links directly to the full screenshot when
JavaScript is off.

For a new desktop theme, add a radio label with its saved key and crayon color
in `#themes` in `site/index.html`. Capture the same SQL chart, products grid and dashboard
in each appearance. In `site/img/themes/`, use
`{chart,grid,dashboard}-<key>-{light,dark}.webp` at 2048 × 1280 and a `-960.webp` copy at
960 × 600. The site check verifies every combination in the picker.
