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

The page names its own address, https://quarry.revvlabs.tech/, in the `<head>` of `site/index.html` (canonical link and link previews). Change those lines if you use another address.

`SHA256SUMS.txt` lists every file: run `sha256sum -c SHA256SUMS.txt` (on macOS, `shasum -a 256 -c SHA256SUMS.txt`).

## What is where

- `site/js/wax.js`: draws wax crayon and pencil on canvas
- `site/js/hero.js`: the opening, a crayon box that draws the app
- `site/js/site.js`: the other sections and their interactive parts
- `site/css/site.css`: the styles, with the texture tiles in `site/img/wax/`
- `site/vendor/`: GSAP and ScrollTrigger, with their license note
- `site/fonts/`: Shantell Sans and Comic Mono, with their licenses
