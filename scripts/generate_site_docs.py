#!/usr/bin/env python3
"""Generate docs/*.html and *.md doc pages + llms.txt from repo sources."""
from __future__ import annotations

import html
import re
import subprocess
import sys
from pathlib import Path

import lawlib

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
STDLIB = ROOT / "stdlib"
sys.path.insert(0, str(ROOT / "scripts"))
from md_render import render as render_markdown  # noqa: E402
from site_urls import asset_href, canonical_url, page_href, write_pretty_page  # noqa: E402


def nav(active: str, from_slug: str) -> str:
    pages = [
        ("home", "Home", "home"),
        ("quickstart", "Quickstart", "quickstart"),
        ("docs-hub", "Docs", "docs"),
        ("spec", "Spec", "spec"),
        ("benchmarks", "Benchmarks", "benchmarks"),
        ("https://github.com/theHamdiz/super-lang", "GitHub", "github"),
        ("https://discord.gg/ZvgmreZsuY", "Discord", "discord"),
    ]
    links = []
    for href, label, key in pages:
        cur = ' aria-current="page"' if key == active else ""
        if href.startswith("http"):
            links.append(f'<a href="{href}" rel="noopener noreferrer"{cur}>{label}</a>')
        else:
            links.append(f'<a href="{page_href(from_slug, href)}"{cur}>{label}</a>')
    return f"""<header class="site-nav">
  <a class="mark" href="{page_href(from_slug, "home")}">Super</a>
  <nav>{"".join(links)}</nav>
  <a class="cta" href="{page_href(from_slug, "quickstart")}">Quickstart</a>
</header>"""


def head(title: str, desc: str, slug: str) -> str:
    url = canonical_url(slug)
    t = html.escape(title)
    d = html.escape(desc)
    css = asset_href(slug, "site.css")
    icon = asset_href(slug, "assets/favicon-32.png")
    return f"""<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<link rel="canonical" href="{url}"/>
<meta name="description" content="{d}"/>
<meta property="og:type" content="website"/>
<meta property="og:title" content="{t}"/>
<meta property="og:description" content="{d}"/>
<meta property="og:url" content="{url}"/>
<link rel="icon" type="image/png" sizes="32x32" href="{icon}"/>
<link rel="preconnect" href="https://fonts.googleapis.com"/>
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin/>
<link href="https://fonts.googleapis.com/css2?family=Bricolage+Grotesque:opsz,wght@12..96,400;12..96,500;12..96,600&amp;display=swap" rel="stylesheet"/>
<link rel="stylesheet" href="{css}"/>
<title>{t}</title>"""


def wrap(active: str, title: str, desc: str, slug: str, body: str) -> str:
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
{head(title, desc, slug)}
</head>
<body>
{nav(active, slug)}
<section class="section">
{body}
</section>
<footer class="site-footer"><p>Super 0.1.0 · <a href="{page_href(slug, "home")}">Home</a></p></footer>
</body>
</html>
"""


def stdlib_rows() -> tuple[list[str], int]:
    modules: list[tuple[str, str, bool, bool]] = []
    files = sorted(STDLIB.rglob("*.sr"))
    guarded = {lawlib.implementation(p) for p in lawlib.law_files()}
    for p in files:
        if p.name in ("mod.sr",) or p.name.endswith(".law.sr") or p.name.endswith(".proof.sr"):
            continue
        rel = p.relative_to(STDLIB).as_posix()
        mod = rel[:-3].replace("/", ".")
        proof = p.with_name(p.stem + ".proof.sr")
        modules.append((mod, rel, p in guarded, proof.is_file()))
    rows = []
    for mod, rel, has_law, has_proof in sorted(modules, key=lambda x: x[0]):
        badges = []
        if has_law:
            badges.append("law")
        if has_proof:
            badges.append("proof")
        badge = ", ".join(badges) if badges else "—"
        rows.append(
            f"<tr><td><code>{html.escape(mod)}</code></td>"
            f'<td><a href="https://github.com/theHamdiz/super-lang/blob/main/stdlib/{html.escape(rel)}">{html.escape(rel)}</a></td>'
            f"<td>{badge}</td></tr>"
        )
    return rows, len(modules)


def example_sources() -> list[Path]:
    """What the page shows of each example: the file that is run, and the laws beside it."""
    shown = []
    for folder in sorted((ROOT / "examples").iterdir()):
        if not folder.is_dir() or folder.name.startswith("stress_"):
            continue
        source = folder / "src" if (folder / "src").is_dir() else folder
        files = sorted(source.glob("*.sr"))
        main = [f for f in files if f.name == "main.sr"] or files[:1]
        shown += main + [f for f in files if f.name.endswith((".law.sr", ".proof.sr"))]
    return shown


def write_examples_page() -> int:
    """Put the current sources of `examples/` into the page; the rest of it is written by hand."""
    page = DOCS / "examples" / "index.html"
    links, blocks = [], []
    named = set()
    for file in example_sources():
        path = file.relative_to(ROOT).as_posix()
        name = path.split("/")[1]
        ident = f"ex-{name}-{file.name.removesuffix('.sr')}"
        title = name.replace("_", " ")
        if name not in named:
            links.append(f'<a href="#{ident}">{title}</a>')
            named.add(name)
        note = f'<a href="https://github.com/theHamdiz/super-lang/blob/main/{path}">{path}</a>'
        code = html.escape(file.read_text(encoding="utf-8").rstrip())
        blocks.append(
            f'  <article class="example-block" id="{ident}" data-reveal><div class="example-meta">'
            f'<span class="example-kind">Project</span><h3>{title}</h3><p class="note">{note}</p></div>'
            f'<pre class="sr-block"><code class="language-sr">{code}\n</code></pre></article>'
        )
    text = page.read_text(encoding="utf-8")
    for start, end, new in [
        ('<div class="example-nav" data-reveal>', "</div>\n", "".join(links)),
        ('<section class="section examples-stage">\n', "</section>", "\n".join(blocks) + "\n"),
        ("<h1>Examples</h1>\n  <p>", "</p>\n", EXAMPLES_INTRO),
    ]:
        before, rest = text.split(start, 1)
        after = rest[rest.index(end) :]
        text = before + start + new + after
    page.write_text(text, encoding="utf-8")
    return len(named)


EXAMPLES_INTRO = (
    "The main file of every program in "
    '<a href="https://github.com/theHamdiz/super-lang/tree/main/examples">examples/</a>. '
    "Many have more modules, and most have tests. The benchmark programs are in "
    '<a href="https://github.com/theHamdiz/super-lang/tree/main/benchmarks">benchmarks/</a>.'
)


def main() -> int:
    pages: dict[str, tuple[str, str, str, str]] = {
        "docs-hub.html": (
            "docs",
            "Super · Docs",
            "Documentation hub for Super 0.1.0.",
            """<h1>Documentation</h1>
<ul>
<li><a href="quickstart.html">Quickstart</a></li>
<li><a href="comptime.html">Compile time</a></li>
<li><a href="macros-pods.html">Macros and Pods</a></li>
<li><a href="law-proof.html">Law and proof</a></li>
<li><a href="testing.html">Testing</a></li>
<li><a href="http-server.html">HTTP server</a></li>
<li><a href="data-stacks.html">Memory and ownership</a></li>
<li><a href="https://github.com/theHamdiz/super-lang/blob/main/docs/COMPARISON.md">Super, Rust and Rattle</a></li>
<li><a href="stdlib-ref.html">Stdlib reference</a></li>
<li><a href="versioning.html">Versioning</a></li>
<li><a href="install-security.html">Install security</a></li>
<li><a href="syntax.html">Language reference</a></li>
<li><a href="cfg.html">Conditional compilation and Pod features</a></li>
<li><a href="features.html">Pod feature selection</a></li>
<li><a href="api-style.html">API Style Guide</a></li>
<li><a href="platform.html">Platform support</a></li>
<li><a href="safety-claims.html">Safety claims</a></li>
<li><a href="reproduce-benchmarks.html">Reproduce benchmarks (community)</a></li>
<li><a href="verifying-releases.html">Verifying releases</a></li>
<li><a href="https://github.com/theHamdiz/super-lang/blob/main/ROADMAP.md">Roadmap</a></li>
<li><a href="https://github.com/theHamdiz/super-lang/blob/main/SECURITY.md">Security</a></li>
</ul>
<p><strong>Next:</strong> <a href="quickstart.html">Quickstart</a> · <strong>Related:</strong> <a href="spec.html">Spec</a></p>""",
        ),
        "comptime.html": (
            "docs",
            "Super · Compile time",
            "Running Super code while the program is compiled.",
            """<h1>Compile time</h1>
<p>A name with <code>#</code> is computed while the program is compiled. The code is ordinary Super: loops, functions, structs, text. The result is a constant of the program.</p>
<pre class="sr-block"><code class="language-sr">squares(n: i64) : _ {
    out = []
    for 0..n { @out.push(it * it) }
    out
}

#SQUARES = squares(16)

Point = {
    x: f64
    y: f64
}

to_text(p: Point) : str {
    out = ""
    #for f in Point.fields { out += "{#f}={p.(#f)} " }
    out
}

test "computed while compiling" {
    assert_eq(#SQUARES[5], 25)
    assert_eq(to_text(Point{x: 1.0, y: 2.5}), "x=1 y=2.5 ")
}</code></pre>
<ul>
<li><code>#for</code> writes its body once for each element, and <code>#if</code> keeps one of its branches. A type knows its <code>name</code>, <code>fields</code>, <code>field_types</code>, <code>variants</code>, <code>size</code> and <code>align</code>.</li>
<li><code>#f(args)</code> calls a function while compiling.</li>
<li><code>'{ … }</code> is a piece of code as a value, and <code>${…}</code> puts it into the program:</li>
</ul>
<pre class="sr-block"><code class="language-sr">power(base: _, n: i64) {
    if n == 0 { return '{ 1 } }
    rest = power(base, n - 1)
    '{ ${base} * ${rest} }
}

cube(x: i64) : i64 =&gt; #power('{ x }, 3)   // x * x * x * 1

test "code that writes code" {
    assert_eq(cube(3), 27)
}</code></pre>
<p>What depends on the running program is an error here (E0501): <code>state</code>, printing, files, the network. <code>embed "logo.svg"</code> puts the bytes of a file into the program. The rules are in <code>SPECIFICATION.md</code> §3.9.4.</p>
<p><strong>Next:</strong> <a href="macros-pods.html">Macros &amp; Pods</a> · <strong>Related:</strong> <a href="spec.html">Spec</a></p>""",
        ),
        "macros-pods.html": (
            "docs",
            "Super · Macros and Pods",
            "Macros written with rules, and Pods as packages.",
            """<h1>Macros and Pods</h1>
<h2>Macros</h2>
<p>A macro rewrites tokens before types are checked. It is a list of rules, each a pattern and what to write instead. Names that a macro introduces do not clash with yours. Use a macro only for what a function cannot do, such as changing the variables it is given:</p>
<pre class="sr-block"><code class="language-sr">#swap {
    ($a:ident, $b:ident) =&gt; { $a, $b = $b, $a }
}

test "a macro" {
    x, y = 1, 2
    #swap(x, y)
    assert_eq([x, y], [2, 1])
}</code></pre>
<p><code>#assert</code>, <code>#assert_err</code>, <code>#dbg</code>, <code>#todo</code> and <code>#unreachable</code> need no import.</p>
<h2>Pods</h2>
<p>A Pod is a directory with a <code>Pod.toml</code>: a program (<code>kind = "bin"</code>), a library (<code>"lib"</code>) or a set of macros (<code>"macro"</code>).</p>
<pre><code>super new shop              # shop/Pod.toml and shop/src/main.sr
cd shop
super add github:acme/router@v1.4.0
super test
super build --release       # target/release/shop
super install               # onto your PATH</code></pre>
<p>Dependencies are paths or Git repositories, always as source. <code>Pod.lock</code> records the exact commits. <code>super pod pack</code> makes one <code>.pod</code> file (tar and zstd) of a Pod, after it has compiled and tested a fresh copy, and <code>super pod verify</code> checks such a file. The details are in <code>SPECIFICATION.md</code> §8.</p>
<p><strong>Next:</strong> <a href="law-proof.html">Law &amp; proof</a> · <strong>Related:</strong> <a href="features.html">Pod features</a></p>""",
        ),
        "law-proof.html": (
            "docs",
            "Super · Law and proof",
            "Law and proof sidecars beside modules.",
            """<h1>Law and proof tier</h1>
<p><code>*.law.sr</code> states what must hold for all inputs; <code>*.proof.sr</code> adds lemmas. <code>super verify</code> runs beside <code>super test</code> and does not replace it.</p>
<pre class="sr-block"><code>super verify examples/04_law_verify/src/main.sr</code></pre>
<p>Each law ends in one outcome:</p>
<ul>
<li><code>proved</code>: holds for all inputs.</li>
<li><code>checked</code>: has no parameters and was executed.</li>
<li><code>bounded</code>: holds for all inputs up to the size that is shown; larger ones were only tried. <code>--require-proved</code> rejects these.</li>
<li><code>tested</code>: held on the sampled inputs. The report says how many. <code>--require-proved</code> rejects these too.</li>
<li><code>falsified</code>: fails on the printed counterexample (E0502).</li>
<li><code>unproved</code>: nothing was established (E0503).</li>
</ul>
<p>The last line counts them: <code>super verify: 2 proved, 2 checked, 0 bounded, 0 tested, 0 falsified, 0 unproved</code>. The rules, and what a proof still trusts, are in <code>SPECIFICATION.md</code> §7.1.</p>
<h2>Contracts</h2>
<p>A law about one function can stand on the function. <code>#ensures</code> becomes the law <code>limit.contract</code>; <code>#requires</code> is checked at every call, in every build.</p>
<pre class="sr-block"><code class="language-sr">#requires(low &lt;= high)
#ensures(result &gt;= low &amp;&amp; result &lt;= high)
+limit(x: i64, low: i64, high: i64) : i64 {
    if x &lt; low { return low }
    if x &gt; high { return high }
    x
}

main() { print(limit(15, 0, 10)) }      // 10</code></pre>
<p><code>result</code> is the returned value. For an <code>@</code> parameter <code>x</code>, <code>x</code> is the value after the call and <code>old_x</code> the one before it.</p>
<h2>Loops</h2>
<p><code>#invariant</code> says what holds whenever a round of a loop gets there. It is shown for the first round, and for each next one from the one before, so the law holds for any number of rounds.</p>
<pre class="sr-block"><code class="language-sr">square(n: i64) : i64 {
    sum = 0
    odd = 1
    for i in 0..n {
        #invariant(sum == i * i &amp;&amp; odd == 2 * i + 1)
        sum += odd
        odd += 2
    }
    sum
}

#law("the first n odd numbers add up to n * n")
odd_numbers_make_squares(n: i64) {
    ensure n &gt;= 0 else { return }
    #assert(square(n) == n * n)
}

main() { print(square(5)) }      // 25</code></pre>
<p>A <code>while</code> or <code>loop</code> needs <code>#decreases(n)</code> too: a number that becomes less in every round and is never below zero, so that the loop ends. Programs do without both lines.</p>
<p><strong>Next:</strong> <a href="testing.html">Testing</a> · <strong>Related:</strong> <a href="stdlib-ref.html">Stdlib</a></p>""",
        ),
        "testing.html": (
            "docs",
            "Super · Testing",
            "First-class test blocks.",
            """<h1>Testing</h1>
<p><code>test "name" { ... }</code> blocks live beside implementation and run with <code>super test</code>. Stripped from <code>super build --release</code>.</p>
<pre class="sr-block"><code class="language-sr">use std.core.str

parse_port(text: str) : i64! {
    ensure text != "" else { fail "empty port" }
    text.to_i64() or fail "not a number: {text}"
}

test "parses a port" {
    port = parse_port("8080") or 0
    #assert(port &gt; 0)
    assert_eq(port, 8080)
    #assert_err(parse_port(""), "empty port")
}</code></pre>
<p><code>#assert(expr)</code> evaluates captured operands once and includes their values in a failure. Use <code>assert_eq(actual, expected)</code> when equality is the intent. <code>#assert_err(expr)</code> requires an error; its optional second argument requires the exact error text.</p>
<pre><code>super test examples/doc_test/</code></pre>
<p><strong>Next:</strong> <a href="data-stacks.html">Memory</a> · <strong>Related:</strong> <a href="law-proof.html">Law/proof</a></p>""",
        ),
        "http-server.html": (
            "docs",
            "Super · HTTP server",
            "Typed routes and the App.serve path.",
            """<h1>Build an HTTP server</h1>
<p>Route handlers have the static type <code>Fn[http.Request, http.Response]</code>. A route with the wrong arity or return type is rejected before the server starts.</p>
<pre class="sr-block"><code class="language-sr">use std.net.http

main() {
    app = #routes {
        get "/health" { http.ok({status: "ok"}) }
    }
    @app.serve("127.0.0.1:8080") or err { print("cannot serve: {err}") }
}</code></pre>
<p><code>#routes { ... }</code> builds an <code>App</code> through typed calls and rejects duplicate method/path pairs. The methods are <code>get</code>, <code>post</code>, <code>put</code>, <code>patch</code>, <code>delete</code>, <code>head</code>, <code>options</code> and <code>any</code>. <code>/users/:id</code> matches one part of the path, and <code>req.param_int("id", 0)</code> reads it.</p>
<p><code>App.serve(address)</code> is the normal serving path. It installs graceful signal handling and uses the default server limits. Use <code>serve_with(address, ServeConfig)</code> to override limits. Applications that need direct lifecycle control may use <code>http.Server</code> and <code>sys.signal.Notify</code>.</p>
<h2>What runs where</h2>
<p>One event loop watches all connections (epoll on Linux, kqueue on macOS and FreeBSD, IOCP on Windows) and hands complete requests to your handlers, so idle and slow clients do not delay others. Handlers run one after another; use <a href="#workers">workers</a> for more than one CPU core.</p>
<p><strong>Native binaries</strong> from <code>super build</code> behave the same: they use the same event loop, with HTTPS, workers, streaming and WebSocket. It comes from the runtime library <code>libsuper_rt.a</code>, which is installed with Super and linked in only when a program needs it. To build a server for another system, you need that library for the other system. A server can also be built without it; then it serves plain HTTP only and takes one connection at a time.</p>
<h2>HTTPS</h2>
<pre class="sr-block"><code class="language-sr">use std.net.http

main() {
    app = #routes {
        get "/health" { http.ok({status: "ok"}) }
    }
    @app.serve_tls("0.0.0.0:8443", "cert.pem", "key.pem") or err { print("cannot serve: {err}") }
}</code></pre>
<p>The certificate file holds the chain in PEM form, leaf first. TLS 1.2 and 1.3 are offered, with HTTP/1.1. The files are checked every second: replace them and new connections use the new certificate, without a restart. If the new files cannot be used, the old certificate stays in use. Files that cannot be used at start make <code>serve</code> fail with their name.</p>
<p>The other settings are in a <code>ServeConfig</code>, which <code>serve_with</code> takes:</p>
<pre class="sr-block"><code class="language-sr">use std.net.http

main() {
    app = #routes {
        get "/health" { http.ok({status: "ok"}) }
    }
    config = ServeConfig.defaults()
    config = @config.tls("cert.pem", "key.pem").client_ca("clients.pem").redirect_http("0.0.0.0:8080")
    config = @config.workers(4)             // 0 = one per CPU
    config = @config.restart_on_crash()
    @app.serve_with("0.0.0.0:8443", config) or err { print("cannot serve: {err}") }
}</code></pre>
<p><code>client_ca</code> accepts only clients with a certificate from that authority. <code>redirect_http</code> opens a second, plain listener that answers every request with a 308 to the HTTPS address.</p>
<h2 id="workers">Workers</h2>
<p><code>config.workers(4)</code> serves with four processes, <code>workers(0)</code> with one per CPU. The program is started again for each worker, and the workers share the address. The first process only supervises: it restarts a worker that ends, waiting longer when that keeps happening, and passes a stop on to all of them. When it dies, the workers finish and exit.</p>
<p>On Linux and FreeBSD the system spreads new connections over the workers. On macOS and Windows all workers take them from one listener, and one that is busy lets the others go first, for longer the longer its request takes or when it has no room for another connection. Measured on shared CI machines with work in the handler, four workers did 3.5 times as much as one on Linux, 3.7 times on Windows Server 2025 and 3.1 times on an Intel Mac; three workers did 2.3 times as much on a Mac with Apple silicon and three processors, where three plain threads did 2.1 to 2.8 times as much as one.</p>
<ul>
<li>Workers share no memory. Counters, sessions and caches in variables exist once per worker; keep shared state in a database.</li>
<li>Everything before <code>serve</code> runs in every worker, and standard input is not available there.</li>
<li>Limits such as <code>connection_limit</code> apply per worker.</li>
</ul>
<h2>When a handler crashes</h2>
<p>A panic in a handler ends its process, because nothing says what state it left behind. Before that, the client whose request it was gets a 500, and clients that wait for their turn get a 503 with <code>Retry-After</code>. With several workers the others go on and a new one replaces it. A server with one worker ends, unless you ask for a successor with <code>config.restart_on_crash()</code>; clients that connect in between wait for it.</p>
<p>Errors that you expect belong in the response: return <code>http.server_error(…)</code> or another status instead of a panic.</p>
<h2>Limits</h2>
<div class="table-wrap"><table class="data"><thead><tr><th><code>ServeConfig</code></th><th>Default</th><th>When it is reached</th></tr></thead><tbody>
<tr><td><code>connection_limit</code></td><td>10,000</td><td>503 with <code>Retry-After</code>; TLS clients are disconnected</td></tr>
<tr><td><code>header_limit</code></td><td>64 KiB</td><td>431, connection closed</td></tr>
<tr><td><code>body_limit</code></td><td>10 MiB</td><td>413, connection closed</td></tr>
<tr><td>fields of a form (<code>HTTP_MAX_FIELDS</code>, fixed)</td><td>10,000</td><td>413</td></tr>
<tr><td><code>buffer_limit</code> (all connections together)</td><td>512 MiB</td><td>503, connection closed</td></tr>
<tr><td><code>queue_timeout</code></td><td>10 s</td><td>503 with <code>Retry-After</code> for a request that has waited this long for a handler. The connection stays open. Set it to what your clients are willing to wait</td></tr>
<tr><td><code>read_timeout</code></td><td>30 s</td><td>408. The whole header must arrive in this time; a body must keep making progress</td></tr>
<tr><td><code>write_timeout</code></td><td>30 s</td><td>A client that does not take its response is disconnected</td></tr>
<tr><td><code>idle_timeout</code></td><td>60 s</td><td>Closed</td></tr>
<tr><td><code>drain_timeout</code></td><td>10 s</td><td>Requests still running after a stop are cut off</td></tr>
</tbody></table></div>
<p>The system must allow as many open files as you want connections: check <code>ulimit -n</code>.</p>
<h2>Behind a proxy</h2>
<p><code>req_client_ip(req)</code> is the address the connection comes from, and <code>use_rate_limit</code> counts by it. Behind a proxy that is the proxy, for every client. Name your proxies, and the address they report in <code>X-Forwarded-For</code> counts instead. The same header from anybody else is ignored, since a client can write into it what it likes.</p>
<pre class="sr-block"><code class="language-sr">use std.net.http

main() {
    app = #routes {
        get "/whoami" |req| { http.ok({ip: req_client_ip(req)}) }
    }
    app = @app.trust_proxies(["10.0.0.0/8", "127.0.0.1"])
    @app.serve("127.0.0.1:8080") or err { print("cannot serve: {err}") }
}</code></pre>
<h2>Streaming and WebSocket</h2>
<p>A handler that wants the connection itself returns <code>takeover</code>. It runs beside the other requests, and the connection is closed when it returns.</p>
<pre class="sr-block"><code class="language-sr">use std.net.http

main() {
    app = App.new()
    app = @app.get("/events", |_req| {
        takeover(|conn| {
            @conn.begin_sse() or -1
            @conn.write_event("tick", "1", "") or -1
            @conn.end_stream() or -1
        })
    })
    @app.serve("127.0.0.1:8080") or err { print("cannot serve: {err}") }
}</code></pre>
<p>For WebSocket, call <code>WsConn.accept(conn, req)</code> from <code>std.net.ws</code> inside it; over HTTPS this is <code>wss</code>. Any number of these handlers can wait for their clients at the same time; each uses a thread. A panic in one is reported on standard error and ends only its own connection.</p>
<h2>Stopping</h2>
<p>SIGINT and SIGTERM, and on Windows Ctrl-C, stop the server: it closes the port, finishes the requests that have begun, and returns. <code>serve</code> answers how many requests this process handled.</p>
<h2>Measured</h2>
<p>See the <a href="https://github.com/theHamdiz/super-lang/blob/main/docs/reports/http-benchmark.md">benchmark report</a> for latency, throughput and connection counts, and for how to repeat it with <code>scripts/bench_http.sh</code>.</p>
<p><strong>Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.</strong></p>
<p><strong>Next:</strong> <a href="testing.html">Test the API</a> · <strong>Related:</strong> <a href="api-style.html">API style</a> · <a href="platform.html">Platform support</a></p>""",
        ),
        "data-stacks.html": (
            "docs",
            "Super · Memory and ownership",
            "How Super manages memory without a garbage collector and without free.",
            """<h1>Memory and ownership</h1>
<p>Super has no garbage collector, and there is nothing to free. Every variable, field, array element and map entry owns the value it holds, and the compiler decides where each value is released.</p>
<pre class="sr-block"><code class="language-sr">largest_first(xs: _) : _ {
    sorted = xs               // two owners of one array
    @sorted.sort()            // `sorted` changes, so it gets its own copy here
    @sorted.reverse()
    sorted                    // moves to the caller
}

test "the original does not change" {
    xs = [2, 9, 4]
    assert_eq(largest_first(xs), [9, 4, 2])
    assert_eq(xs, [2, 9, 4])
}</code></pre>
<ul>
<li>The last use of a variable <strong>moves</strong> its value. Nothing is copied.</li>
<li>When there really are two owners, they <strong>share</strong> the memory until one of them writes; the writer then gets its own copy. No owner ever sees another's change.</li>
<li>Overwriting a variable or leaving its block <strong>releases</strong> the value at once.</li>
<li>Values cannot contain themselves, so counting the owners is enough to release everything.</li>
</ul>
<p>Arrays, maps, structs, texts, slices and closures are all values. Return them, store them, or send them to another task: there are no lifetimes to write. Only <code>@</code> refers to a place instead of a value, and it lasts for one call.</p>
<h2>Servers</h2>
<p>What a request makes is gone when the request is answered, and what a handler stores in <code>state</code> stays. Native servers keep the short-lived values of a request and of a connection in two arenas that are emptied at once. You do not see them and cannot get them wrong: a value that has to live longer is copied out.</p>
<h2>What you still decide</h2>
<ul>
<li>A <code>state</code> map that only grows uses more and more memory. Give caches a limit.</li>
<li>Files, sockets and database connections are not memory. Close them.</li>
</ul>
<p><a href="https://github.com/theHamdiz/super-lang/blob/main/docs/MEMORY_MODEL.md">The memory model</a> describes how the VM and native code carry this out.</p>
<p><strong>Next:</strong> <a href="stdlib-ref.html">Stdlib</a> · <strong>Related:</strong> <a href="http-server.html">HTTP server</a></p>""",
        ),
        "versioning.html": (
            "docs",
            "Super · Versioning",
            "Super 0.1.0 language and product version policy.",
            """<h1>Versioning and stability</h1>
<p>The product, crates, CLI, installers, site, and release tag are <strong>0.1.0</strong>. The language specification documents the Round 5 revision of Super 0.1.0; that revision is not a separate product version. The published benchmarks remain the frozen 0.1.0 measurement, taken on a single machine. Breaking syntax or stdlib changes may land until a future <strong>1.0</strong> stability promise. Releases follow <code>vMAJOR.MINOR.PATCH</code> tags; see <code>CHANGELOG.md</code>.</p>
<p><strong>Next:</strong> <a href="install-security.html">Install security</a> · <strong>Related:</strong> <a href="https://github.com/theHamdiz/super-lang/blob/main/CONTRIBUTING.md">Contributing</a></p>""",
        ),
        "install-security.html": (
            "docs",
            "Super · Install security",
            "curl|sh safety and manual install.",
            """<h1>Installer security</h1>
<ol>
<li>Download and read first: <code>curl -fsSL https://thehamdiz.github.io/super-lang/install.sh -o install.sh && less install.sh</code></li>
<li>Release SHA256: verify <code>SHA256SUMS</code> on GitHub release <code>v0.1.0</code> (see release assets).</li>
<li>Manual path: download <code>super-0.1.0-*.tar.gz</code>, copy its <code>bin/</code> and <code>lib/</code> to <code>~/.super/</code> and its <code>stdlib/</code> to <code>~/.super/lib/stdlib/</code>.</li>
<li>Installer touches: <code>~/.super/bin</code>, <code>~/.super/lib/stdlib</code>, optional registry/cache dirs — never <code>~/.cargo</code>.</li>
</ol>
<p><strong>Next:</strong> <a href="install.html">Install</a> · <strong>Related:</strong> <a href="quickstart.html">Quickstart</a></p>""",
        ),
        "syntax.html": (
            "docs",
            "Super · Language reference",
            "The syntax of Super on one page.",
            """<h1>Language reference (0.1.0)</h1>
<p>One page to look things up. The <a href="quickstart.html">quickstart</a> explains them, and the <a href="spec.html">specification</a> has the exact rules.</p>
<div class="table-wrap"><table class="data"><thead><tr><th>You want</th><th>You write</th></tr></thead><tbody>
<tr><td>a variable</td><td><code>port = 8080</code>, <code>port: u16 = 8080</code></td></tr>
<tr><td>to export something</td><td><code>+</code> in front of a top-level definition. Without it, only this file sees it</td></tr>
<tr><td>a function</td><td><code>area(w: f64, h: f64) =&gt; w * h</code>, or <code>area(w: f64, h: f64) : f64 { … }</code>. The last expression is the result</td></tr>
<tr><td>a closure</td><td><code>|x| =&gt; x + 1</code>, <code>|x| { … }</code>, <code>|| { … }</code></td></tr>
<tr><td>a struct</td><td><code>User = { id: i64, name: str, active: bool = true }</code>, built with <code>User{id: 1, name: "Amina"}</code>, or <code>.{id, name}</code> where the type is known</td></tr>
<tr><td>a sum type</td><td><code>Status = { Pending, Paid(amount: f64) }</code>, built with <code>Status.Paid(2.5)</code></td></tr>
<tr><td>a trait</td><td><code>Shape = trait { area(self) : f64 }</code>, named after the type: <code>Square: Shape = { … }</code>. A method with a body is a default</td></tr>
<tr><td>a trait that asks for a type or a constant</td><td><code>Container = trait { Item: type, LIMIT: i64 = 100, at(self, i: i64) : Item }</code>. The type says <code>Item: type = str</code>; elsewhere it is <code>Names.Item</code>, <code>C.Item</code>, <code>Names.LIMIT</code></td></tr>
<tr><td>a trait for a type that exists already</td><td><code>User: Loud = extend { shout(self) : str =&gt; self.name + "!" }</code>, in any file</td></tr>
<tr><td>a type or function for any type</td><td><code>Stack[T] = { items: [T] = [] }</code>, used as <code>Stack[i64]{}</code>; <code>largest[T: Ord](items: [T]) : T?</code></td></tr>
<tr><td>arrays, maps, slices</td><td><code>[1, 2, 3]</code>, <code>[0; 100]</code>, <code>{http: 80, "x-id": 7, [key]: 1}</code>, <code>xs[1..3]</code></td></tr>
<tr><td>text with values in it</td><td><code>"{name} is {age + 1}"</code>. <code>\\{</code> is a brace</td></tr>
<tr><td>to change an argument</td><td><code>@xs.sort()</code>, <code>grow(@xs)</code>. The function declares it: <code>grow(@xs: _)</code>, <code>sort(@self)</code></td></tr>
<tr><td>a decision</td><td><code>if a { … } else { … }</code>, <code>a ? b : c</code>, <code>when x { 0 =&gt; … it &gt; 9 =&gt; … else =&gt; … }</code>, <code>return 0 if x &lt; 0</code></td></tr>
<tr><td>a loop</td><td><code>for xs { print(it) }</code>, <code>for x in xs { … }</code>, <code>for @x in xs { x.n += 1 }</code>, <code>for 0..10 { … }</code>, <code>while c { … }</code>, <code>loop { … }</code>. <code>index</code> is the position</td></tr>
<tr><td>a pipeline</td><td><code>xs.keep(it &gt; 0).map(it * 2).sum()</code></td></tr>
<tr><td>a value that may be missing</td><td>type <code>i64?</code>, value <code>none</code>; use it with <code>x or 0</code> or after <code>if x != none</code></td></tr>
<tr><td>a value that may be an error</td><td>type <code>i64!</code>, made with <code>fail "message"</code>; use it with <code>f() or err { … }</code></td></tr>
<tr><td>a condition that must hold</td><td><code>ensure n &gt; 0 else { return none }</code></td></tr>
<tr><td>tasks</td><td><code>t = spawn f(x)</code>, <code>await t</code>, <code>scope { … }</code>, <code>chan[i64](8)</code>, <code>select { … }</code>, <code>shared 0</code>, <code>par i in 0..n { … }</code></td></tr>
<tr><td>a module</td><td><code>use std.net.http</code>, <code>use models.{User, Task as Job}</code>, <code>+use inner</code> to pass exports on</td></tr>
<tr><td>a test</td><td><code>test "name" { assert_eq(a, b) }</code></td></tr>
<tr><td>something computed while compiling</td><td><code>#TABLE = squares(16)</code>, <code>#for</code>, <code>#if</code>, <code>#cfg(…)</code></td></tr>
<tr><td>an HTTP route</td><td><code>#get("/users/{id}")</code> in front of a function, or <code>#routes { get "/users/:id" |req| { … } }</code></td></tr>
<tr><td>a variable of the module</td><td><code>state hits = 0</code>. It keeps its value when <code>super run --watch</code> loads new code</td></tr>
</tbody></table></div>
<p>There are no semicolons between statements. <code>x.f(y)</code> calls a method of <code>x</code>, or else the function <code>f(x, y)</code>.</p>
<p><strong>Next:</strong> <a href="spec.html">Full spec</a> · <strong>Related:</strong> <a href="book.html">Book</a></p>""",
        ),
        "platform.html": (
            "docs",
            "Super · Platform support",
            "Super 0.1.0 platform support tiers, PAL backends, where the JIT works, and release artifacts.",
            """<h1>Platform support</h1>
<p>Super <strong>0.1.0</strong> assigns Tier 1 to platforms with native CI host tests, Pod feature configurations, and a C23 hello-world. Tier 2 receives compile and native smoke coverage without the full production networking or release-runner guarantees. <strong>Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.</strong></p>
<div class="table-wrap"><table class="data"><thead><tr><th>Platform</th><th>Tier</th><th>PAL (runtime)</th><th>AOT sockets</th><th>JIT</th><th>Archive suffix</th></tr></thead><tbody>
<tr><td>Linux x86_64 glibc</td><td>1</td><td>epoll + io_uring</td><td>supported (C23)</td><td>numeric code</td><td><code>x86_64-unknown-linux-gnu.tar.gz</code></td></tr>
<tr><td>Linux ARM64 glibc</td><td>1</td><td>epoll + io_uring</td><td>supported (C23)</td><td>numeric code</td><td><code>aarch64-unknown-linux-gnu.tar.gz</code></td></tr>
<tr><td>Linux x86_64 musl</td><td>1</td><td>epoll + io_uring</td><td>supported (C23)</td><td>numeric code</td><td><code>x86_64-unknown-linux-musl.tar.gz</code></td></tr>
<tr><td>macOS x86_64</td><td>1</td><td>kqueue</td><td>supported (C23)</td><td>numeric code</td><td><code>x86_64-apple-darwin.tar.gz</code></td></tr>
<tr><td>macOS ARM64</td><td>1</td><td>kqueue</td><td>supported (C23)</td><td>numeric code</td><td><code>aarch64-apple-darwin.tar.gz</code></td></tr>
<tr><td>Windows x86_64</td><td>1</td><td>IOCP (HTTP server, VM); WSAPoll otherwise</td><td>Winsock2 (WSAPoll).</td><td>numeric code</td><td><code>x86_64-pc-windows-gnu.zip</code></td></tr>
<tr><td>FreeBSD x86_64</td><td>2</td><td>kqueue</td><td>supported (C23)</td><td>numeric code</td><td><code>x86_64-unknown-freebsd.tar.gz</code></td></tr>
</tbody></table></div>
<p>The JIT compiles hot functions and loops over numbers and dense arrays while the VM runs. Its tests run in CI on Linux and macOS, each on x86_64 and ARM64, on Windows x86_64 and on FreeBSD x86_64. A system that refuses executable memory gets the interpreter. <code>SUPER_JIT=off</code> turns it off.</p>
<p>The Linux glibc bundles need glibc 2.39 or later (Ubuntu 24.04, Debian 13, Fedora 40). On an older system the installer changes nothing and names the way to build from source. <code>super build</code> also needs a C compiler: GCC 13 or Clang 18 (Xcode 16.3) or later.</p>
<p><code>install.sh</code> supports Linux, macOS, and FreeBSD. Windows PowerShell 5.1 and 7+ use <code>install.ps1</code>. Both require SHA256 verification and abort on corrupt input. <code>SUPER_REF=main</code> makes <code>install.sh</code> build that branch or tag from source; it needs git, Rust and a C compiler.</p>
<p>Generated C23 avoids Linux-only headers on other targets. <strong>Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.</strong> C23 AOT binaries link Winsock2 (<code>-lws2_32</code>) and use <code>WSAPoll</code> for readiness. Programs that link the runtime library for Windows use the same event loop as <code>super run</code>, with IOCP.</p>
<h2>HTTP server and TLS</h2>
<p>The event-driven HTTP server, HTTPS, the HTTPS client, <code>std.net.tls</code> and workers work under <code>super run</code> and <code>super test</code>, and in native binaries, which link the runtime library <code>libsuper_rt.a</code> for them. Building for another system needs the library of that system. Native binaries built without the library serve plain HTTP one connection at a time and have no TLS yet.</p>
<div class="table-wrap"><table class="data"><thead><tr><th>System</th><th>Readiness</th><th>Workers share the port through</th><th>Stop events</th><th>Checked by</th></tr></thead><tbody>
<tr><td>Linux</td><td>epoll</td><td><code>SO_REUSEPORT</code></td><td>SIGINT, SIGTERM</td><td>All tests on x86_64 and ARM64, with <code>curl</code> and <code>openssl</code> as clients</td></tr>
<tr><td>Windows</td><td>IOCP</td><td>a duplicated socket</td><td>Ctrl-C, Ctrl-Break, closing the console, log-off, shutdown</td><td>All tests on Windows Server 2025: HTTPS, workers, restarts, Ctrl-C. Only Ctrl-C has a test among the stop events</td></tr>
<tr><td>macOS</td><td>kqueue</td><td>an inherited socket</td><td>SIGINT, SIGTERM</td><td>All tests, on macOS 15 on x86_64 and ARM64</td></tr>
<tr><td>FreeBSD</td><td>kqueue</td><td><code>SO_REUSEPORT_LB</code></td><td>SIGINT, SIGTERM</td><td>Tests of the server kernel and the JIT, and a native program. Not the whole suite</td></tr>
</tbody></table></div>
<p><strong>Paths:</strong> programs write <code>/</code> between the parts of a path on every system, and <code>std.sys.fs</code> gives paths that way. On Windows, <code>C:/x</code> is an absolute path for <code>std.sys.path</code>, and <code>path_slashes</code> turns a path written with <code>\\</code> into one with <code>/</code>. Paths of network shares need a drive letter.</p>
<p><strong>Release archive reproducibility:</strong> only <code>x86_64-unknown-linux-gnu</code> and <code>x86_64-unknown-linux-musl</code> are claimed byte-identical. <strong>macOS, FreeBSD, and Windows archives are not reproducible</strong> — see <a href="REPRODUCE_BUILDS.md"><code>docs/REPRODUCE_BUILDS.md</code></a>.</p>
<p><code>super build --target wasm32-wasi</code> makes a WebAssembly program for the command line, <code>--target wasm32-unknown-unknown</code> one for a browser or another host without a system (<a href="spec.html">SPEC §6.2</a>). Neither is an installer bundle.</p>
<p><strong>Next:</strong> <a href="install.html">Install</a> · <a href="cfg.html">Conditional compilation</a> · <a href="spec.html">Spec</a></p>""",
        ),
        "cfg.html": (
            "docs",
            "Super · Conditional compilation",
            "Super #cfg predicates and Pod feature selection.",
            """<h1>Conditional compilation and Pod features</h1>
<p>Super 0.1.0 evaluates <code>#cfg(...)</code> on complete items before imports, macros, type checking, laws/proofs, and code generation.</p>
<pre class="sr-block"><code class="language-sr">#cfg(target_os = "linux")
use std.sys.io_uring

#cfg(feature = "tls")
+scheme() : str =&gt; "https"

#cfg(not(feature = "tls"))
+scheme() : str =&gt; "http"

main() { print("{scheme()}://localhost") }      // http://localhost</code></pre>
<h2>Predicates</h2>
<p><code>all(...)</code>, <code>any(...)</code>, <code>not(...)</code>, <code>unix</code>, <code>windows</code>, <code>debug_assertions</code>, <code>test</code>, and value predicates for <code>target_os</code>, <code>target_arch</code>, <code>target_env</code>, <code>target_family</code>, and <code>feature</code>.</p>
<h2>Pod features</h2>
<pre><code>[features]
default = ["tls"]
tls = []
full-io = ["tls"]</code></pre>
<p>Build with <code>--features tls,full-io</code>, <code>--all-features</code>, or <code>--no-default-features</code>. Unknown features and malformed predicates fail the build. Disabled imports and law/proof items are removed before macro execution.</p>
<p><strong>Related:</strong> <a href="spec.html#311-conditional-compilation">Normative specification</a> · <a href="platform.html">Platform matrix</a></p>""",
        ),
        "features.html": (
            "docs",
            "Super · Pod features",
            "Declare Pod features and select them from the Super CLI.",
            """<h1>Pod features</h1>
<p>Pod manifests declare a closed feature set. Defaults are enabled unless <code>--no-default-features</code> is present, and feature dependencies are expanded transitively before <code>#cfg(feature = "...")</code> is evaluated.</p>
<pre><code>[features]
default = ["tls"]
tls = []
full-io = ["tls"]</code></pre>
<pre><code>super check --features tls,full-io src/main.sr
super test --all-features .
super build --no-default-features src/main.sr</code></pre>
<p><code>--features</code>, <code>--all-features</code>, and <code>--no-default-features</code> are accepted by feature-aware build, check, run, and test commands. Unknown feature names, dependency cycles, and malformed declarations fail before compilation.</p>
<p>Use <code>#cfg(feature = "tls")</code> on complete items. Disabled items are stripped before imports, macro expansion, semantic analysis, laws/proofs, and code generation.</p>
<p><strong>Related:</strong> <a href="cfg.html">Conditional compilation</a> · <a href="spec.html#311-conditional-compilation">Normative specification</a></p>""",
        ),
        "api-style.html": (
            "docs",
            "Super · API Style Guide",
            "Canonical names and cost-transparent APIs for Super contributors.",
            """<h1>API Style Guide</h1>
<p>Super uses one short canonical name for one concept. Receiver context avoids stutter: <code>users.len()</code>, <code>app.get(...)</code>, and <code>map.get(key)</code>.</p>
<ul>
<li>Use <code>snake_case</code> values/functions and <code>UpperCamelCase</code> types/variants.</li>
<li>Use verbs for actions and nouns or adjectives for values and predicates.</li>
<li>Let types constrain meaning: <code>len(text)</code> and <code>len(items)</code>, never type-prefixed duplicates.</li>
<li>Canonical collection operations are <code>len</code>, <code>get</code>, and <code>contains</code>.</li>
<li>Scope methods to their owning type. Use macros only for syntax, source capture, item generation, or comptime structure.</li>
<li>Do not hide allocation, blocking I/O, global mutation, or unrelated linear work behind a cheap-looking accessor.</li>
<li>Callback APIs statically constrain arity and return types; runtimes never silently discard callback values.</li>
</ul>
<p>During 0.x, canonical APIs may change in a breaking release. Complete each rename across compiler, stdlib, examples, tests, book, specification, site, agent text, and editor tooling. Do not retain aliases or shims.</p>
<p><strong>Full contributor policy:</strong> <a href="https://github.com/theHamdiz/super-lang/blob/main/CONTRIBUTING.md#api-style-guide">CONTRIBUTING.md</a></p>""",
        ),
    }

    extra_md = [
        ("safety-claims", "Safety claims", "What Super 0.1.0 does and does not verify.", "SAFETY_CLAIMS.md"),
        (
            "reproduce-benchmarks",
            "Reproduce benchmarks",
            "Community harness runs without overwriting frozen scores.",
            "REPRODUCE_BENCHMARKS.md",
        ),
        (
            "verifying-releases",
            "Verifying releases",
            "SHA256SUMS and planned attestations for 0.1.0 bundles.",
            "VERIFYING_RELEASES.md",
        ),
    ]
    for slug, short, desc, filename in extra_md:
        md_path = DOCS / filename
        if md_path.is_file():
            body = render_markdown(md_path.read_text(encoding="utf-8"))
            pages[f"{slug}.html"] = (
                "docs",
                f"Super · {short}",
                desc,
                body + f'<p><strong>Related:</strong> <a href="platform.html">Platform</a> · <a href="install-security.html">Install security</a></p>',
            )

    rows, mod_count = stdlib_rows()
    stdlib_body = f"""<h1>Standard library</h1>
<p><strong>{mod_count}</strong> implementation modules ({len(list(STDLIB.rglob('*.sr')))} <code>.sr</code> files including law/proof sidecars). Generated from <code>stdlib/</code>.</p>
<p><code>len(value)</code> and <code>value.len()</code> are the canonical length operations for arrays, strings, maps, buffers, and vectors. String length is measured in UTF-8 bytes; use <code>char_count(text)</code> for Unicode scalar values.</p>
<div class="table-wrap"><table class="data"><thead><tr><th>Module</th><th>Source</th><th>Law / proof</th></tr></thead><tbody>
{''.join(rows)}
</tbody></table></div>
<p><strong>Next:</strong> <a href="syntax.html">Syntax</a> · <strong>Related:</strong> <a href="spec.html">Spec</a></p>"""
    pages["stdlib-ref.html"] = ("docs", "Super · Stdlib", f"{mod_count} modules", stdlib_body)

    qs = (ROOT / "QUICKSTART.md").read_text(encoding="utf-8")
    pages["quickstart.html"] = (
        "quickstart",
        "Super · Quickstart",
        "Install, run, test, verify.",
        render_markdown(qs) + '<p><strong>Next:</strong> <a href="syntax.html">Language</a></p>',
    )

    for fname, (active, title, desc, body) in pages.items():
        slug = fname.replace(".html", "")
        html_out = wrap(active, title, desc, slug, body)
        write_pretty_page(DOCS, slug, html_out)
        md_path = DOCS / f"{slug}.md"
        md_path.write_text(f"# {title}\n\n{body}\n", encoding="utf-8")

    llms = f"""# Super (llms.txt)

Super 0.1.0 — a compiled, statically typed language without garbage collector or manual memory management. `super run` uses a VM with a JIT for numeric code; `super build` makes native executables through C23.

- Quickstart: https://thehamdiz.github.io/super-lang/quickstart/
- Language: https://thehamdiz.github.io/super-lang/syntax/
- HTTP server: https://thehamdiz.github.io/super-lang/http-server/
- API style: https://thehamdiz.github.io/super-lang/api-style/
- Conditional compilation: https://thehamdiz.github.io/super-lang/cfg/
- Pod features: https://thehamdiz.github.io/super-lang/features/
- Platforms: https://thehamdiz.github.io/super-lang/platform/
- Spec: https://thehamdiz.github.io/super-lang/spec/
- Stdlib ({mod_count} modules): https://thehamdiz.github.io/super-lang/stdlib-ref/
- Law/proof: https://thehamdiz.github.io/super-lang/law-proof/
- Memory and ownership: https://thehamdiz.github.io/super-lang/data-stacks/
- Home: https://thehamdiz.github.io/super-lang/
- Benchmarks: https://thehamdiz.github.io/super-lang/benchmarks/
- Reproduce: https://github.com/theHamdiz/super-lang/blob/main/benchmarks/REPRODUCE.md
- Community reproduce: https://thehamdiz.github.io/super-lang/reproduce-benchmarks/
- Safety claims: https://thehamdiz.github.io/super-lang/safety-claims/
- Roadmap: https://github.com/theHamdiz/super-lang/blob/main/ROADMAP.md
- Security: https://github.com/theHamdiz/super-lang/blob/main/SECURITY.md
- Windows note: Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.
- REPORT: https://github.com/theHamdiz/super-lang/blob/main/docs/REPORT.md
- results.json: https://github.com/theHamdiz/super-lang/blob/main/docs/results.json
"""
    (DOCS / "llms.txt").write_text(llms, encoding="utf-8")
    full = llms + "\n\n---\n\n" + (ROOT / "SPECIFICATION.md").read_text(encoding="utf-8")[:120000]
    (DOCS / "llms-full.txt").write_text(full, encoding="utf-8")

    print(f"Examples page: {write_examples_page()} programs")
    print(f"Wrote {len(pages)} HTML pages; stdlib modules={mod_count}")
    return 0


if __name__ == "__main__":
    sys.exit(main())