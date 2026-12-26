# Super · Law and proof

<h1>Law and proof tier</h1>
<p><code>*.law.sr</code> states what must hold for all inputs; <code>*.proof.sr</code> adds lemmas. <code>super verify</code> runs beside <code>super test</code> and does not replace it.</p>
<pre class="sr-block"><code>super verify examples/04_law_verify/src/main.sr</code></pre>
<p>Each law ends in one outcome:</p>
<ul>
<li><code>proved</code>: holds for all inputs.</li>
<li><code>checked</code>: has no parameters and was executed.</li>
<li><code>bounded</code>: holds for all inputs whose arrays and ASCII texts have at most the length shown (up to 4). <code>--require-proved</code> rejects these.</li>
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
<p><strong>Next:</strong> <a href="testing.html">Testing</a> · <strong>Related:</strong> <a href="stdlib-ref.html">Stdlib</a></p>
