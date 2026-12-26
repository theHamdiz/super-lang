# Super · Platform support

<h1>Platform support</h1>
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
<p><strong>Paths:</strong> programs write <code>/</code> between the parts of a path on every system, and <code>std.sys.fs</code> gives paths that way. On Windows, <code>C:/x</code> is an absolute path for <code>std.sys.path</code>, and <code>path_slashes</code> turns a path written with <code>\</code> into one with <code>/</code>. Paths of network shares need a drive letter.</p>
<p><strong>Release archive reproducibility:</strong> only <code>x86_64-unknown-linux-gnu</code> and <code>x86_64-unknown-linux-musl</code> are claimed byte-identical. <strong>macOS, FreeBSD, and Windows archives are not reproducible</strong> — see <a href="REPRODUCE_BUILDS.md"><code>docs/REPRODUCE_BUILDS.md</code></a>.</p>
<p><code>super build --target wasm32-wasi</code> makes a WebAssembly program for the command line, <code>--target wasm32-unknown-unknown</code> one for a browser or another host without a system (<a href="spec.html">SPEC §6.2</a>). Neither is an installer bundle.</p>
<p><strong>Next:</strong> <a href="install.html">Install</a> · <a href="cfg.html">Conditional compilation</a> · <a href="spec.html">Spec</a></p>
