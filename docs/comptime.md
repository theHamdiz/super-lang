# Super · Compile time

<h1>Compile time</h1>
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
<p><strong>Next:</strong> <a href="macros-pods.html">Macros &amp; Pods</a> · <strong>Related:</strong> <a href="spec.html">Spec</a></p>
