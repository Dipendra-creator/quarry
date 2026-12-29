# Quarry website

The files of https://quarry.revvlabs.tech, in `site/`. Plain HTML, CSS and JavaScript: no build step, no tracking, nothing loaded from other sites.

- `site/js/quarry3d.js`: the 3D quarry, in WebGL2 without a library
- `site/js/site.js`: the scroll animations (GSAP and ScrollTrigger, in `site/vendor/`) and the interactive parts
- To see it: `python3 -m http.server 8080 -d site`, then open http://localhost:8080

On the server, nginx serves `site/` as it is.
