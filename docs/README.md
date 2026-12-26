# Super language site (GitHub Pages)

Canonical marketing / benchmark site for Super. This `docs/` folder is the
**GitHub Pages** source (Jekyll + generated HTML).

Most pages are generated. Change their source, not the page:

| Pages | Source |
|---|---|
| `quickstart` | `QUICKSTART.md`, through `scripts/generate_site_docs.py` |
| `docs-hub`, `comptime`, `macros-pods`, `law-proof`, `testing`, `http-server`, `data-stacks`, `versioning`, `install-security`, `syntax`, `platform`, `cfg`, `features`, `api-style`, `stdlib-ref`, `llms.txt`, `llms-full.txt` | the text in `scripts/generate_site_docs.py`, and `stdlib/` |
| `safety-claims`, `reproduce-benchmarks`, `verifying-releases` | `SAFETY_CLAIMS.md`, `REPRODUCE_BENCHMARKS.md`, `VERIFYING_RELEASES.md`, through the same script |
| `index.html`, `language`, `install`, `examples`, `spec`, `book`, `benchmarks`, `report`, `winners`, `charts`, `site.css` | `benchmarks/report_page.sr` and `benchmarks/report/`, with `results.json`, `examples/`, `SPECIFICATION.md` and the PDF of the book |
| `facts.json` | `scripts/generate_facts.py` |

The benchmark numbers are frozen: see `REPORT.md`.

## Tree

| Path | Role |
|------|------|
| `_config.yml` | Pages config, `remote_theme: pages-themes/primer`, plugins |
| `_includes/` | `head.html`, `nav.html`, `footer.html` |
| `_layouts/` | `default.html`, `page.html` |
| `_sass/` | Product tokens + thin Jekyll layer |
| `assets/` | Fonts, JS mirrors, compiled CSS |
| `index.html` / `report.html` | Live scoreboard (generator) |
| `winners.html` / `charts.html` | Focus pages (generator) |
| `book.html`, `language.html`, … | Product pages (generator) |
| `guide.md` | Jekyll layout demo / operator guide |
| `site.css` | Brand stylesheet (copy of `benchmarks/report/static/site.css`) |


## Regenerate (keeps bench runner working)

```bash
python3 scripts/generate_site_docs.py     # the guide pages
super run benchmarks/report_page.sr       # the others
super test benchmarks/report              # runs the shown samples and compares their output
```

Both write only into this repository. `SUPER_SITE_MIRROR` and `SUPER_MANDARA_ROOT` name directories for
copies of the site; the second one gets it as `super/`:

```bash
SUPER_MANDARA_ROOT=../mandara ./scripts/publish_site.sh
```

The Super code on the landing page is the file `benchmarks/report/samples/landing.sr`.

`runner.sr --rescore` still calls `render_html` → same pipeline.

## Serve / build for Pages

```bash
# Static preview (no additional site runtime required)
python3 -m http.server 8765 --bind 127.0.0.1 --directory docs

# Jekyll (GitHub Pages parity; needs Bundler)
cd docs
bundle install
bundle exec jekyll serve --baseurl ""
# open http://127.0.0.1:4000/
```

On GitHub: Settings → Pages → Source = Deploy from branch → `/docs` folder.

Project URL: `https://thehamdiz.github.io/super-lang/` (`baseurl:
/super-lang` in `_config.yml`).
