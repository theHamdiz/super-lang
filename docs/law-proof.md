# Super · Law and proof

<h1>Law and proof tier</h1>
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
<p><strong>Next:</strong> <a href="testing.html">Testing</a> · <strong>Related:</strong> <a href="stdlib-ref.html">Stdlib</a></p>
