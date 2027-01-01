"""Check the static site. Use --update to refresh asset versions and checksums."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET
from html.parser import HTMLParser
from urllib.parse import urljoin, urlsplit

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
BASE = "https://quarry.revvlabs.tech/"
NS = {"s": "http://www.sitemaps.org/schemas/sitemap/0.9",
      "image": "http://www.google.com/schemas/sitemap-image/1.1"}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def require(condition, message):
    if not condition:
        raise SystemExit(message)


class Page(HTMLParser):
    def __init__(self, html):
        super().__init__()
        self.nodes = []
        self.client_links = {}
        self.current_client = None
        self.feed(html)
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        self.nodes.append((tag, attrs))
        if tag == "section" and attrs.get("class") == "client":
            key = attrs.get("id")
            require(key and key not in self.client_links, f"Missing or duplicate client id: {key}")
            self.current_client = key
            self.client_links[key] = []
        if self.current_client and tag == "a":
            self.client_links[self.current_client].append(attrs.get("href", ""))

    def handle_endtag(self, tag):
        if tag == "section":
            self.current_client = None

    def tags(self, tag):
        return [attrs for name, attrs in self.nodes if name == tag]


def check_directory(page, html, home):
    groups = [a["id"] for a in page.tags("section") if a.get("class") == "group"]
    filters = [a["value"] for a in page.tags("option") if a.get("value")]
    require(groups and groups == filters, "Category options differ from client groups")
    for section in page.tags("section"):
        if "data-category" in section:
            require(section["data-category"] in groups, f"Unknown category for {section['id']}")
    for key, links in page.client_links.items():
        require("#" + key in links, f"Missing permalink for {key}")
        require(any(link.startswith("https://") and not link.startswith(BASE) for link in links),
                f"Missing external source for {key}")
    count = len(page.client_links)
    counts = re.findall(r"\b(\d+) (?:database )?clients\b", html + home, re.I)
    require(count and counts and set(counts) == {str(count)}, f"Expected {count} clients in comparison copy")


def check_pages(update):
    sitemap = ET.parse(SITE / "sitemap.xml")
    urls = [node.text for node in sitemap.findall("s:url/s:loc", NS)]
    require(f"Sitemap: {BASE}sitemap.xml" in (SITE / "robots.txt").read_text(), "Missing sitemap directive")
    for node in sitemap.findall(".//image:loc", NS):
        require(node.text.startswith(BASE) and (SITE / node.text[len(BASE):]).is_file(), node.text)

    pages = {}
    titles = set()
    descriptions = set()
    for path in SITE.rglob("index.html"):
        url = urljoin(BASE, path.relative_to(SITE).as_posix()[:-len("index.html")])
        html = path.read_text()

        def version(match):
            asset = match[1]
            file = SITE / urlsplit(urljoin(url, asset)).path.lstrip("/")
            return f'"{asset}?v={digest(file)[:10]}"'

        refreshed = re.sub(r'"(/?(?:css|js)/[^"?]+\.(?:css|js))(?:\?v=[a-f0-9]+)?"', version, html)
        if refreshed != html:
            require(update, f"{path}: stale asset version, run with --update")
            path.write_text(refreshed)
        page = pages[url] = Page(refreshed)
        require(len(page.tags("title")) == len(page.tags("h1")) == 1, f"{url}: title or h1")
        canonical = [a["href"] for a in page.tags("link") if a.get("rel") == "canonical"]
        require(canonical == [url], f"{url}: canonical")
        meta = {a.get("property", a.get("name")): a.get("content") for a in page.tags("meta")}
        require(meta.get("description") and meta.get("og:url") == url, f"{url}: description or og:url")
        require(all("alt" in a for a in page.tags("img")), f"{url}: missing image alt")
        title = meta.get("og:title")
        require(title and title not in titles and f"<title>{title}</title>" in html,
                f"{url}: duplicate or inconsistent title")
        require(meta["description"] not in descriptions, f"{url}: duplicate description")
        titles.add(title)
        descriptions.add(meta["description"])
        graph = re.findall(r'<script type="application/ld\+json">(.*?)</script>', html, re.S)
        require(graph and all(json.loads(g).get("@graph") for g in graph), f"{url}: JSON-LD")

    home = (SITE / "index.html").read_text()
    directory = pages[BASE + "database-client-alternatives/"]
    check_directory(directory, (SITE / "database-client-alternatives/index.html").read_text(), home)
    # Theme screenshot URLs are also built dynamically when a radio changes.
    def choices(name):
        values = [a["value"] for a in pages[BASE].tags("input")
                  if a.get("type") == "radio" and a.get("name") == name]
        require(values and len(values) == len(set(values)), f"Missing or duplicate {name} options")
        return values

    for screen in choices("screen"):
        for look in choices("look"):
            for appearance in choices("appearance"):
                for suffix in ("", "-960"):
                    asset = SITE / "img/themes" / f"{screen}-{look}-{appearance}{suffix}.webp"
                    require(asset.is_file(), f"Missing desktop preview: {asset.name}")

    engines = set(re.findall(r'<li><div class="wrap"><b>([^<]+)</b>', home))
    supported = [a["value"] for a in directory.tags("input")
                 if a.get("type") == "checkbox" and "data-unsupported" not in a]
    require(engines and sorted(engines) == sorted(supported), "Database checklist differs from homepage")
    require(sorted(urls) == sorted(pages), "Sitemap must list each canonical page once")
    for url, page in pages.items():
        for tag, attrs in page.nodes:
            link = attrs.get("href") or attrs.get("src")
            if not link and attrs.get("property", attrs.get("name")) in ("og:image", "twitter:image"):
                link = attrs.get("content")
            if not link:
                continue
            dest = urlsplit(urljoin(url, link))
            if dest.netloc != urlsplit(BASE).netloc:
                continue
            target = SITE / dest.path.lstrip("/")
            if target.is_file():
                continue
            key = urljoin(BASE, dest.path)
            require(key in pages, f"{url}: missing {link}")
            if dest.fragment:
                require(any(a.get("id") == dest.fragment for _, a in pages[key].nodes), f"{url}: missing {link}")
    return len(pages)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--update", action="store_true")
    args = parser.parse_args()
    count = check_pages(args.update)
    files = sorted(p for p in SITE.rglob("*") if p.is_file() and not any(part.startswith(".") for part in p.relative_to(SITE).parts))
    sums = "".join(f"{digest(p)}  {p.relative_to(ROOT).as_posix()}\n" for p in files)
    manifest = ROOT / "SHA256SUMS.txt"
    if args.update:
        manifest.write_text(sums)
    require(manifest.read_text() == sums, "Stale checksums, run with --update")
    print(f"Checked {count} pages and {len(files)} site files")


if __name__ == "__main__":
    main()
