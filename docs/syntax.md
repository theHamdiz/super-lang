# Super · Language reference

<h1>Language reference (0.1.0)</h1>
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
<tr><td>text with values in it</td><td><code>"{name} is {age + 1}"</code>. <code>\{</code> is a brace</td></tr>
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
<p><strong>Next:</strong> <a href="spec.html">Full spec</a> · <strong>Related:</strong> <a href="book.html">Book</a></p>
