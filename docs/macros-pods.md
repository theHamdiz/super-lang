# Super · Macros and Pods

<h1>Macros and Pods</h1>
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
<p><strong>Next:</strong> <a href="law-proof.html">Law &amp; proof</a> · <strong>Related:</strong> <a href="features.html">Pod features</a></p>
