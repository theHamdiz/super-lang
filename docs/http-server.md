# Super · HTTP server

<h1>Build an HTTP server</h1>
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
<p><strong>Next:</strong> <a href="testing.html">Test the API</a> · <strong>Related:</strong> <a href="api-style.html">API style</a> · <a href="platform.html">Platform support</a></p>
