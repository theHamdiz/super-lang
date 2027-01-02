# Super · Install security

<h1>Installer security</h1>
<ol>
<li>Download and read first: <code>curl -fsSL https://thehamdiz.github.io/super-lang/install.sh -o install.sh && less install.sh</code></li>
<li>Release SHA256: verify <code>SHA256SUMS</code> on GitHub release <code>v0.1.0</code> (see release assets).</li>
<li>Manual path: download <code>super-0.1.0-*.tar.gz</code>, copy its <code>bin/</code> and <code>lib/</code> to <code>~/.super/</code> and its <code>stdlib/</code> to <code>~/.super/lib/stdlib/</code>.</li>
<li>Installer touches: <code>~/.super/bin</code>, <code>~/.super/lib/stdlib</code>, optional registry/cache dirs — never <code>~/.cargo</code>.</li>
</ol>
<p><strong>Next:</strong> <a href="install.html">Install</a> · <strong>Related:</strong> <a href="quickstart.html">Quickstart</a></p>
