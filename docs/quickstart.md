# Super · Quickstart

<h1 id="super-010-in-60-minutes">Super 0.1.0 in 60 Minutes</h1>
<blockquote><p>A short, practical introduction. The full book is <a href="https://github.com/theHamdiz/super-lang/blob/main/BOOK.md"><code>BOOK.md</code></a> (<a href="https://thehamdiz.github.io/super-lang/downloads/SUPER_BOOK.pdf">PDF</a>); the exact rules are in <a href="https://github.com/theHamdiz/super-lang/blob/main/SPECIFICATION.md"><code>SPECIFICATION.md</code></a>, cited here as “SPEC §…”.</p></blockquote>
<p>Install the toolchain. It goes into <code>~/.super</code>:</p>
<pre><code class="language-bash">sh -c &#x27;f=$(mktemp) &amp;&amp; trap &quot;rm -f -- \&quot;$f\&quot;&quot; 0 &amp;&amp; curl --proto =https -fL https://thehamdiz.github.io/super-lang/install.sh -o &quot;$f&quot; &amp;&amp; sh &quot;$f&quot; &quot;$@&quot;&#x27; sh
# or from a checkout: ./scripts/install.sh</code></pre>
<p>Then try a few programs from a checkout of the repository:</p>
<pre><code class="language-bash">super run examples/doc_hello/hello.sr
super test examples/00_hello_api
super run examples/32_notes_api/</code></pre>
<p>You should know how to program in some language. Parts I and II teach Super itself and take most of the hour. Part III shows how larger programs are put together, Part IV is a map of the examples and benchmarks, and Part V covers the tools.</p>
<h1 id="part-i--first-steps">Part I — First steps</h1>
<h2 id="1-what-super-is">1. What Super is</h2>
<p>Super is a compiled language with static types for services, command-line tools, games and data processing. Source files end in <code>.sr</code>.</p>
<p>What you will notice first:</p>
<ul><li><strong>Little to type.</strong> No <code>fn</code>, <code>let</code> or semicolons. Types are inferred inside functions; you write them where they help.</li><li><strong>No memory management.</strong> There is no garbage collector, and nothing to free. The compiler decides where each value is released (§3).</li><li><strong>Values.</strong> Arrays, maps and structs behave like numbers: a copy is a copy. Nobody can change your value behind your back.</li><li><strong>Visible changes.</strong> A function that changes something of its caller takes it with <code>@</code>, and the call shows the <code>@</code> too.</li><li><strong>No hidden absence.</strong> A value that may be missing has type <code>T?</code>, one that may be an error <code>T!</code>. You cannot use either without dealing with that.</li><li><strong>Tests, HTTP routes, tasks and compile-time code</strong> are part of the language.</li></ul>
<p>What it does not have: classes and inheritance, exceptions, null references, lifetimes to write, or an <code>unsafe</code> mode.</p>
<h2 id="2-how-a-program-runs">2. How a program runs</h2>
<p>The same source can run in two ways:</p>
<div class="table-wrap"><table class="data"><thead><tr><th>Command</th><th>What happens</th><th>Use it for</th></tr></thead><tbody><tr><td><code>super run app.sr</code></td><td>A bytecode VM starts at once. It compiles hot functions and loops over numbers to machine code while they run</td><td>development, scripts, tests</td></tr><tr><td><code>super build --release app.sr</code></td><td>Super writes C23 and calls your C compiler. You get a native executable</td><td>shipping</td></tr></tbody></table></div>
<p>Both give the same results; the test suite compares them. The JIT of the VM covers integers, floats, <code>bool</code> and dense arrays of numbers on x86-64 and ARM64 with Linux, macOS and FreeBSD, and on x86-64 Windows (SPEC §6.3). Everything else is interpreted.</p>
<p><code>super build</code> needs a C compiler (<code>cc</code>, or the one you name): GCC 13 or later, or Clang 18 or later, which includes the one of Xcode 16.3. <code>super run</code> and <code>super test</code> do not.</p>
<h2 id="3-memory-in-two-minutes">3. Memory in two minutes</h2>
<p>Every variable, field, array element and map entry owns the value it holds.</p>
<pre class="sr-block"><code class="language-sr">test &quot;a copy is a copy&quot; {
    a = [1, 2, 3]
    b = a
    b[0] = 9
    assert_eq(a, [1, 2, 3])
    assert_eq(b, [9, 2, 3])
}</code></pre>
<p>The compiler turns that rule into cheap code:</p>
<ul><li>When a variable is used for the last time, its value <em>moves</em> to the new owner. Nothing is copied.</li><li>When there really are two owners, as with <code>a</code> and <code>b</code> above, they share the memory until one of them writes. The writer then gets its own copy.</li><li>When a variable is overwritten or its block ends, the memory is returned at once. There is no collector that runs later.</li></ul>
<p>So you can return arrays, store slices, send structs to other tasks and keep closures without thinking about who frees what. Values cannot contain themselves, so nothing leaks through a cycle. <a href="https://github.com/theHamdiz/super-lang/blob/main/docs/MEMORY_MODEL.md"><code>docs/MEMORY_MODEL.md</code></a> has the details.</p>
<h2 id="4-your-first-module">4. Your first module</h2>
<p>Every <code>.sr</code> file is a module. Save this as <code>hello.sr</code>:</p>
<pre class="sr-block"><code class="language-sr">/// Greets somebody by name.
+greet(name: str) =&gt; &quot;Hello, {name}!&quot;

suffix = &quot;Welcome to Super.&quot;

+main() {
    message = greet(&quot;Amina&quot;)
    print(&quot;{message} {suffix}&quot;)
}

test &quot;a greeting contains the name&quot; {
    assert_eq(greet(&quot;Amina&quot;), &quot;Hello, Amina!&quot;)
}</code></pre>
<p><code>+</code> exports a declaration: other files may use <code>greet</code>. <code>suffix</code> is private to this file. <code>///</code> starts a documentation comment.</p>
<pre><code class="language-bash">super check hello.sr    # find errors without running
super test hello.sr     # run the test blocks
super run hello.sr      # Hello, Amina! Welcome to Super.</code></pre>
<p>Errors carry a code, the exact place and usually the correction. E0101 is an unknown name, E0201 a type mismatch, E0202 a <code>T?</code> or <code>T!</code> used without handling it, E0301 a missing <code>@</code>. Unused variables, parameters and imports get a warning; a leading <code>_</code> says that you mean it.</p>
<h1 id="part-ii--the-language">Part II — The language</h1>
<h2 id="5-bindings-literals-and-operators">5. Bindings, literals, and operators</h2>
<p>A name followed by <code>=</code> creates a variable. Its type is that of the value, or the one you write:</p>
<pre class="sr-block"><code class="language-sr">+MAX_CLIENTS = 65_536        // exported constant

+main() {
    host = &quot;127.0.0.1&quot;
    port: u16 = 8080
    flags = 0xff_00 | 0b1010
    ratio = 1.5e2
    print(&quot;{host}:{port} {flags} {ratio} {MAX_CLIENTS}&quot;)   // 127.0.0.1:8080 65290 150 65536
}</code></pre>
<ul><li>Integers are <code>i64</code> unless you say otherwise, and wrap on overflow. Floats are <code>f64</code>. There are also <code>i8</code>…<code>i32</code>, <code>u8</code>…<code>u64</code>, <code>i128</code>, <code>f32</code>, <code>bool</code> and <code>str</code>. The width of an integer decides its space in a struct and its type in C; arithmetic is 64-bit and signed for all of them. <code>std.core.wide</code> has <code>U64</code>, <code>U128</code> and <code>I128</code> for larger numbers.</li><li>Assigning again (<code>port = 9090</code>) changes the variable. The new value must have the same type.</li><li><code>a, b = b, a</code> evaluates the right side first, so it swaps.</li><li>Text in <code>&quot;…&quot;</code> may contain any expression in braces. Escapes are <code>\n \r \t \0 \\ \&quot; \&#x27; \{ \}</code>, <code>\xNN</code> and <code>\u{1F600}</code>. In a raw string, <code>r&quot;C:\Users\me&quot;</code> or <code>r#&quot;say &quot;hi&quot;&quot;#</code>, nothing is special.</li><li><code>print(x)</code> writes a line. <code>print(1.0)</code> writes <code>1</code>.</li></ul>
<p>Operators are the usual ones: <code>+ - * / %</code>, comparisons, <code>&amp;&amp; || !</code>, and <code>&amp; | ^ ~ &lt;&lt; &gt;&gt;</code> on bits. As in C, <code>==</code> binds more tightly than <code>&amp;</code>: write <code>(n &amp; 1) == 1</code>. Conditions must be <code>bool</code>; numbers and text have no truth value. <code>+</code> joins two texts or two arrays, but never text and a number: write <code>&quot;{n}&quot;</code>.</p>
<p>A line that starts with <code>(</code> or <code>[</code> begins a new statement. To continue an expression on the next line, end the first line with the operator, or start the next with <code>.method</code>.</p>
<p>A condition may follow a statement:</p>
<pre class="sr-block"><code class="language-sr">clamp_nonnegative(x: i64) : i64 {
    return 0 if x &lt; 0
    x
}

test &quot;no negative numbers&quot; {
    assert_eq(clamp_nonnegative(-3), 0)
    assert_eq(clamp_nonnegative(8), 8)
}</code></pre>
<p>The last expression of a function is its result.</p>
<h2 id="6-arrays-maps-records-and-slices">6. Arrays, maps, records, and slices</h2>
<pre class="sr-block"><code class="language-sr">test &quot;arrays&quot; {
    primes = [2, 3, 5, 7]
    zeros = [0.0; 1000]               // a thousand times 0.0
    middle = primes[1..3]             // elements 1 and 2, as an array of its own
    assert_eq(middle, [3, 5])
    assert_eq(len(zeros), 1000)

    @primes.push(11)                  // `@`: this call changes `primes`
    last = @primes.pop() or 0
    assert_eq(last, 11)
    assert_eq(primes.contains(5), true)
    assert_eq(primes.index_of(4), -1)
    assert_eq(primes.find(|p| =&gt; p &gt; 3) or 0, 5)
}</code></pre>
<p>Arrays count from zero, and every index is checked. These methods need no import: <code>is_empty first last contains index_of binary_search find position count min_by max_by join take skip take_while skip_while partition sorted sorted_by reversed unique zip chunks windows flat flat_map</code>, and with <code>@</code>: <code>push pop extend insert remove truncate clear swap reverse sort sort_by</code>. Pipelines are in §10.</p>
<p>A <strong>map</strong> has keys that are text. A key that is a plain word needs no quotes, and <code>[expr]</code> computes one:</p>
<pre class="sr-block"><code class="language-sr">test &quot;maps&quot; {
    extra = &quot;x-id&quot;
    headers = {accept: &quot;json&quot;, &quot;content-type&quot;: &quot;text/plain&quot;, [extra]: &quot;7&quot;}
    headers[&quot;host&quot;] = &quot;example.org&quot;
    assert_eq(headers[&quot;x-id&quot;], &quot;7&quot;)
    assert_eq(headers.accept, &quot;json&quot;)
    assert_eq(headers.has(&quot;cookie&quot;), false)
    @headers.remove(&quot;host&quot;)
    assert_eq(len(headers), 3)

    seen = {}
    for &quot;banana&quot; { seen[it] = (seen[it] or 0) + 1 }
    assert_eq(seen, {a: 3, b: 1, n: 2})
}</code></pre>
<p>Reading a key that is not there gives <code>none</code>.</p>
<p>With plain names as keys, braces make a <strong>record</strong>: a small unnamed struct. <code>{host, port}</code> is short for <code>{host: host, port: port}</code>. A record keeps the fields it was written with; use <code>m[&quot;key&quot;] = value</code> for keys that come later.</p>
<pre class="sr-block"><code class="language-sr">connect() : _ {
    host, port = &quot;localhost&quot;, 5432
    {host, port, timeout: 30}
}

test &quot;records&quot; {
    config = connect()
    assert_eq(&quot;{config.host}:{config.port}&quot;, &quot;localhost:5432&quot;)
}</code></pre>
<p>A slice is a value like any other. You can return it, store it or send it, and later changes of the original do not reach it.</p>
<h2 id="7-structs-sum-types-and-traits">7. Structs, sum types, and traits</h2>
<p>A struct has typed fields, defaults and methods:</p>
<pre class="sr-block"><code class="language-sr">+Account = {
    id: i64
    balance: f64 = 0.0
    -token: str = &quot;&quot;              // private to this file

    deposit(@self, amount: f64) : f64 {
        self.balance += amount
        self.balance
    }

    is_empty(self) : bool =&gt; self.balance == 0.0
}

open(id: i64) : Account =&gt; .{id}   // the result type says which struct `.{…}` builds

test &quot;accounts&quot; {
    a = Account{id: 1}
    assert_eq(a.is_empty(), true)
    assert_eq(@a.deposit(20.0), 20.0)
    assert_eq(a.balance, 20.0)
    assert_eq(open(2).id, 2)
}</code></pre>
<p><code>self</code> reads the value, <code>@self</code> may change it. In an exported struct, fields and methods are public; <code>-</code> keeps one private to the file and its tests. A field without a default must be given.</p>
<p>A <strong>sum type</strong> is one of several cases, each with its own data. Its cases start with a capital letter:</p>
<pre class="sr-block"><code class="language-sr">Payment = {
    Pending
    Settled(amount: f64)
    Rejected(reason: str)

    amount_or(self, fallback: f64) : f64 {
        when self {
            Payment.Settled { amount } =&gt; amount
            else =&gt; fallback
        }
    }
}

describe(p: Payment) : str {
    when p {
        Payment.Pending =&gt; &quot;waiting&quot;
        Payment.Settled { amount } =&gt; &quot;paid {amount}&quot;
        Payment.Rejected { reason } =&gt; &quot;refused: {reason}&quot;
    }
}

test &quot;payments&quot; {
    p = Payment.Settled(49.95)
    assert_eq(describe(p), &quot;paid 49.95&quot;)
    assert_eq(p.amount_or(0.0), 49.95)
    assert_eq(describe(Payment.Pending), &quot;waiting&quot;)
    assert_eq(&quot;{p}&quot;, &quot;Payment.Settled\{amount: 49.95\}&quot;)
}</code></pre>
<p>A <code>when</code> over a sum type must name every case or have an <code>else</code>. Add a case later, and the compiler shows you every place that has to decide about it.</p>
<p>A <strong>trait</strong> is a list of methods. A type names its traits after a colon and must provide them all, exactly as declared (E0203 otherwise):</p>
<pre class="sr-block"><code class="language-sr">Shape = trait {
    area(self) : f64
}

Square: Shape = {
    side: f64
    area(self) : f64 =&gt; self.side * self.side
}

Disc: Shape, Display = {
    r: f64
    area(self) : f64 =&gt; 3.0 * self.r * self.r
    display(self) : str =&gt; &quot;disc of {self.r}&quot;
}

twice(s: Shape) : f64 =&gt; 2.0 * s.area()

test &quot;traits&quot; {
    assert_eq(twice(Square{side: 2.0}), 8.0)
    assert_eq(twice(Disc{r: 1.0}), 6.0)
    assert_eq(&quot;{Disc{r: 1.0}}&quot;, &quot;disc of 1&quot;)
    assert_eq(&quot;{Square{side: 2.0}}&quot;, &quot;Square\{side: 2\}&quot;)
}</code></pre>
<p>A method that has a body in the trait is a default: types that do not write their own get it.</p>
<p>A trait can also ask for a type and a constant. And a type that exists already, perhaps in another file, gets a trait with <code>extend</code>:</p>
<pre class="sr-block"><code class="language-sr">Container = trait {
    Item: type
    LIMIT: i64 = 100
    at(self, i: i64) : Item
}

Names = { items: [str] }

Names: Container = extend {
    Item: type = str
    at(self, i: i64) : str =&gt; self.items[i]
}

first[C: Container](of: C) : C.Item =&gt; of.at(0)

test &quot;a type and a constant of a type&quot; {
    assert_eq(first(Names{items: [&quot;Amina&quot;]}), &quot;Amina&quot;)
    assert_eq(Names.LIMIT, 100)
}</code></pre>
<p>A type can also have a <strong>condition</strong>. <code>where</code> says which values belong to it, and <code>it</code> is the value:</p>
<pre class="sr-block"><code class="language-sr">Month = i64 where 1 &lt;= it &amp;&amp; it &lt;= 12

next(m: Month) : Month =&gt; m == 12 ? 1 : m + 1

test &quot;months&quot; {
    assert_eq(next(12), 1)
    assert_eq(Month.of(13) or 0, 0)       // `of` gives a `Month!`
    december: Month = 12
    assert_eq(december + 1, 13)           // arithmetic gives a plain `i64`
}</code></pre>
<p>The condition is checked wherever a plain value becomes a <code>Month</code>: in a variable, a field, an argument, a result, and when JSON is decoded, which then gives an error. <code>m: Month = 13</code> does not compile. A wrong value that shows only when the program runs is a panic, so use <code>Month.of(n)</code> for input. SPEC §3.2 has the rules.</p>
<p>The language itself uses some traits, which need no import. <code>Display</code> decides how a value prints, <code>Eq</code> what <code>==</code> means, <code>Ord</code> how values are ordered and sorted, <code>Add</code> and its relatives what the operators do, <code>Iter</code> lets <code>for</code> walk over your type, and <code>Drop</code> says what happens when a value's last holder goes away. Files, sockets and database connections use it to close themselves. Without them you get sensible defaults: structs print and compare field by field. SPEC §3.2 has the list.</p>
<h2 id="8-functions-inference-and-closures">8. Functions, inference, and closures</h2>
<p>A body is one expression after <code>=&gt;</code>, or a block:</p>
<pre class="sr-block"><code class="language-sr">use std.math.core

square(x: f64) =&gt; x * x

distance(x1: f64, y1: f64, x2: f64, y2: f64) : f64 {
    dx = x2 - x1
    dy = y2 - y1
    (square(dx) + square(dy)).sqrt()
}

larger(a, b) =&gt; a &gt; b ? a : b      // works for all types that have an order

test &quot;functions&quot; {
    assert_eq(distance(0.0, 0.0, 3.0, 4.0), 5.0)
    assert_eq(larger(3, 7), 7)
    assert_eq(larger(&quot;pear&quot;, &quot;apple&quot;), &quot;pear&quot;)
}</code></pre>
<p>Leave out a parameter's type, and the function takes anything. The compiler makes a version for the types you call it with. Where a type cannot be known before the program runs, it is written <code>_</code>: such a value carries its type with it and is tested when it reaches a place with a declared type.</p>
<p>When a signature has to say that two places have the same type, name the type in brackets. <code>T: Ord</code> asks for a trait, <code>[T]</code> is a list and <code>{str: T}</code> a map. Types take parameters in the same way:</p>
<pre class="sr-block"><code class="language-sr">Stack[T] = {
    items: [T] = []
    push(@self, item: T) { @self.items.push(item) }
    pop(@self) : T? =&gt; @self.items.pop()
}

largest[T: Ord](items: [T]) : T? {
    if len(items) == 0 { return none }
    best = items[0]
    for items { if it &gt; best { best = it } }
    best
}

test &quot;types as parameters&quot; {
    names = Stack[str]{}
    @names.push(&quot;Amina&quot;)
    assert_eq(@names.pop(), &quot;Amina&quot;)
    assert_eq(largest([3, 9, 4]), 9)
}</code></pre>
<p><code>@names.push(3)</code> is an error, and so is <code>largest</code> of a type without <code>Ord</code>. A function that takes or gives a <code>Stack[T]</code> finds <code>T</code> from its arguments as well. The compiler makes a version for each type that is used; nothing is looked up while the program runs.</p>
<p><code>value.f(x)</code> calls a method, or else the function <code>f(value, x)</code>. Calls therefore chain from left to right, for your own functions too:</p>
<pre class="sr-block"><code class="language-sr">use std.math.core.{sqrt}

half(x: f64) =&gt; x / 2.0

test &quot;chains&quot; {
    assert_eq(49.0.sqrt().half(), 3.5)
    assert_eq(half(sqrt(49.0)), 3.5)
}</code></pre>
<p>Several functions may share a name if their parameters differ. The types of the arguments pick one.</p>
<p><strong>Closures</strong> are functions without a name: <code>|x| =&gt; x + 1</code>, <code>|x| { … }</code>, <code>|| { … }</code>. The name of a function is a value too.</p>
<pre class="sr-block"><code class="language-sr">adder(n: i64) : Fn[i64, i64] =&gt; |x| =&gt; x + n

apply(f: Fn[i64, i64], x: i64) : i64 =&gt; f(x)

test &quot;closures&quot; {
    add_five = adder(5)
    assert_eq(add_five(3), 8)
    assert_eq(apply(|x| =&gt; x * x, 6), 36)
    assert_eq([1, 2, 3].map(add_five), [6, 7, 8])
}</code></pre>
<p><code>Fn[i64, i64]</code> is a function that takes an <code>i64</code> and returns one; the last type is the result.</p>
<p>A closure captures <em>copies</em> of the variables it mentions, so it can outlive the function that made it. Changing such a copy would have no effect outside, so the compiler refuses it (E0306). Use a <code>shared</code> cell (§11) when closures have to add to something together.</p>
<h2 id="9-changing-things-with">9. Changing things with <code>@</code></h2>
<p>Assigning to your own variables, fields and elements needs no mark. <code>@</code> is for calls: it lets a function change something that belongs to the caller.</p>
<pre class="sr-block"><code class="language-sr">Player = {
    health: i64 = 100

    hit(@self, damage: i64) {
        self.health -= damage
    }
}

heal_all(@players: _, by: i64) {
    for @players { it.health += by }
}

test &quot;changes&quot; {
    team = [Player{}, Player{health: 40}]
    @team[1].hit(15)
    heal_all(@team, 5)
    assert_eq(team.map(it.health), [105, 30])
}</code></pre>
<p>The parameter says <code>@</code>, and so does the call. Leaving it out is E0301:</p>
<pre class="sr-block"><code class="language-sr">+main() {
    xs = [3, 1, 2]
    xs.sort()      // super check: error[E0301]
    print(xs)
}</code></pre>
<p>An <code>@</code> lasts for one call. It cannot be stored or returned, so there is never a reference that outlives its target. What a function should keep, it gets as a value.</p>
<p><code>for @xs { it += 5 }</code> and <code>for @x in xs { x.n += 1 }</code> change the elements in place.</p>
<h2 id="10-loops-and-pipelines">10. Loops and pipelines</h2>
<p><code>for</code> walks over a range, an array, the characters of a text or the keys of a map. Inside, <code>it</code> is the current element and <code>index</code> its position, or you choose a name:</p>
<pre class="sr-block"><code class="language-sr">+main() {
    scores = [10, 20, 30]
    for scores { print(&quot;{index}: {it}&quot;) }
    for @scores { it += 5 }
    for row in 0..2 {
        for col in 0..3 { print(&quot;{row},{col}&quot;) }
    }

    n = 0
    while n &lt; 10 {
        n += 1
        continue if n % 2 == 1
        break if n &gt; 6
        print(n)                     // 2, 4, 6
    }
    print(scores)                    // [15, 25, 35]
}</code></pre>
<p><code>0..3</code> is 0, 1, 2, and as a value it is the list <code>[0, 1, 2]</code>. A loop over a map gives its keys in alphabetical order. <code>loop { … }</code> repeats until <code>break</code> or <code>return</code>. The body of <code>for @xs</code> changes <code>it</code>, not <code>xs</code> itself (E0306).</p>
<p>Pipelines turn a collection into another one, or into a single value. In the parentheses you write an expression over <code>it</code>, or a function:</p>
<pre class="sr-block"><code class="language-sr">test &quot;pipelines&quot; {
    xs = [3, 8, 1, 9, 4]
    assert_eq(xs.keep(it &gt; 2).map(it * 10), [30, 80, 90, 40])
    assert_eq(xs.map(it * it).sum(), 171)
    assert_eq(xs.max(), 9)
    assert_eq(xs.any(it &gt; 8), true)
    assert_eq(xs.reduce(0, acc * 10 + it), 38194)
    assert_eq((1..5).map(it * it).sum(), 30)

    words = [&quot;tea&quot;, &quot;cup&quot;, &quot;milk&quot;]
    assert_eq(words.group_by(len(it))[&quot;3&quot;], [&quot;tea&quot;, &quot;cup&quot;])
    assert_eq(words.map(len(it)).max(), 4)
}</code></pre>
<p>The steps are <code>map</code> and <code>keep</code>. <code>group_by</code> makes a map from the text of each key to its elements. The ends are <code>sum</code>, <code>product</code>, <code>min</code>, <code>max</code>, <code>mean</code>, <code>any</code>, <code>all</code> and <code>reduce</code>. The steps before an end run one element at a time and build no arrays in between; <code>any</code> and <code>all</code> stop as soon as the answer is known.</p>
<p><code>it</code> also works wherever a function of one value is expected: <code>xs.find(it &gt; 8)</code>, <code>users.max_by(it.age)</code>, <code>xs.partition(it % 2 == 0)</code>. It is short for <code>|it| =&gt; it &gt; 8</code>. <code>sort_by</code> compares two elements and takes a function: <code>@xs.sort_by(|a, b| =&gt; a &gt; b)</code>.</p>
<h2 id="11-parallel-loops-tasks-and-channels">11. Parallel loops, tasks, and channels</h2>
<p><strong><code>par</code></strong> says that the rounds of a loop do not need each other. A native program (<code>super build</code>) spreads them over the cores when it knows the types of all values in the function and can show that no two rounds touch the same memory; otherwise, and in <code>super run</code>, they run in order. The result is the same. Each round may write to its own element:</p>
<pre class="sr-block"><code class="language-sr">cost(n: i64) : i64 {
    (0..n).map(it % 7).sum()
}

test &quot;a parallel loop&quot; {
    out = [0; 64]
    par i in 0..64 { out[i] = cost(i * 100) }
    assert_eq(out[1], cost(100))
}</code></pre>
<p><strong>Tasks</strong> run beside the rest of the program. <code>spawn</code> starts one and <code>await</code> takes its result. A <code>scope</code> ends only when all tasks started in it have ended:</p>
<pre class="sr-block"><code class="language-sr">load(name: str) : str =&gt; &quot;&lt;{name}&gt;&quot;

test &quot;tasks&quot; {
    scope {
        left = spawn load(&quot;left&quot;)
        right = spawn load(&quot;right&quot;)
        assert_eq((await left) + (await right), &quot;&lt;left&gt;&lt;right&gt;&quot;)
    }
}</code></pre>
<p><strong>Channels</strong> carry values from task to task. The receiver gets a value of its own. A channel has room for a fixed number of values (64 if you write just <code>chan[i64]</code>); a sender waits while it is full:</p>
<pre class="sr-block"><code class="language-sr">produce(out: chan[i64], n: i64) {
    for 0..n { out.send(it) }
    out.close()
}

test &quot;a channel&quot; {
    numbers = chan[i64](8)
    total = 0
    scope {
        spawn produce(numbers, 100)
        for n in numbers { total += n }     // ends when the channel is closed
    }
    assert_eq(total, 4950)
}</code></pre>
<p><code>select</code> waits for whichever comes first and has the value of the arm that runs:</p>
<pre class="sr-block"><code class="language-sr">next_event(events: chan[str]) : str {
    select {
        e = events.recv() =&gt; e or &quot;closed&quot;
        after 20.ms =&gt; &quot;timeout&quot;
    }
}

test &quot;select&quot; {
    events = chan[str](1)
    assert_eq(next_event(events), &quot;timeout&quot;)
    events.send(&quot;click&quot;)
    assert_eq(next_event(events), &quot;click&quot;)
}</code></pre>
<p>A <strong><code>shared</code></strong> cell is one of the few things that several tasks and closures reach together. <code>@cell += n</code> adds to it atomically, and <code>cell.load()</code> reads it:</p>
<pre class="sr-block"><code class="language-sr">test &quot;a shared counter&quot; {
    hits = shared 0
    scope {
        for 0..10 { spawn { @hits += 1 } }
    }
    assert_eq(hits.load(), 10)
}</code></pre>
<p>Everything else is copied into a task. Prefer sending values over a channel, and use shared cells for counters and flags. Tasks run on a pool of operating system threads that grows when they wait.</p>
<h2 id="12-if-when-and-ensure">12. <code>if</code>, <code>when</code>, and <code>ensure</code></h2>
<p><code>if</code> has a value, and so has the short form <code>a ? b : c</code>:</p>
<pre class="sr-block"><code class="language-sr">label(score: i64) : str =&gt; if score &gt; 100 { &quot;high&quot; } else { &quot;normal&quot; }
state_name(active: bool) : str =&gt; active ? &quot;on&quot; : &quot;off&quot;

+main() {
    print(&quot;{label(120)} {state_name(false)}&quot;)     // high off
}</code></pre>
<p><code>when</code> takes the first arm that fits. An arm is a value to compare with, a condition over <code>it</code>, or a case of a sum type:</p>
<pre class="sr-block"><code class="language-sr">speed(ms: i64) : str {
    when ms {
        0 =&gt; &quot;instant&quot;
        it &lt; 100 =&gt; &quot;fast&quot;
        it &lt; 1000 =&gt; &quot;normal&quot;
        else =&gt; &quot;slow&quot;
    }
}

test &quot;when&quot; {
    assert_eq([0, 5, 500, 5000].map(speed(it)), [&quot;instant&quot;, &quot;fast&quot;, &quot;normal&quot;, &quot;slow&quot;])
}</code></pre>
<p><code>ensure</code> states what has to be true to go on. Its <code>else</code> block has to leave the function or the loop, which keeps the normal path free of nesting:</p>
<pre class="sr-block"><code class="language-sr">User = {
    name: str
    active: bool = true
}

charge(user: User, cents: i64) : str {
    ensure user.active else { return &quot;inactive&quot; }
    ensure cents &gt; 0 else { return &quot;nothing to pay&quot; }
    &quot;{user.name} pays {cents}&quot;
}

test &quot;charging&quot; {
    amina = User{name: &quot;Amina&quot;}
    assert_eq(charge(amina, 250), &quot;Amina pays 250&quot;)
    assert_eq(charge(amina, 0), &quot;nothing to pay&quot;)
}</code></pre>
<h2 id="13-optionals-and-errors">13. Optionals and errors</h2>
<p><code>T?</code> is a <code>T</code> or <code>none</code>. <code>T!</code> is a <code>T</code> or an error, which <code>fail</code> makes. <code>or</code> says what happens otherwise:</p>
<pre class="sr-block"><code class="language-sr">use std.core.str

find_port(name: str) : i64? {
    when name {
        &quot;http&quot; =&gt; 80
        &quot;https&quot; =&gt; 443
        else =&gt; none
    }
}

parse_port(text: str) : i64! {
    n = text.to_i64() or err { fail &quot;not a number: {text}&quot; }
    ensure n &gt; 0 &amp;&amp; n &lt; 65536 else { fail &quot;out of range: {n}&quot; }
    n
}

test &quot;or&quot; {
    assert_eq(find_port(&quot;gopher&quot;) or 70, 70)
    assert_eq(parse_port(&quot;8080&quot;) or 0, 8080)

    message = &quot;&quot;
    parse_port(&quot;99999&quot;) or err { message = err }
    assert_eq(message, &quot;out of range: 99999&quot;)
    #assert_err(parse_port(&quot;abc&quot;), &quot;not a number: abc&quot;)
}</code></pre>
<p>After <code>or</code> you can write a value, a block, or a way out: <code>or return none</code>, <code>or fail &quot;…&quot;</code>, <code>or break</code>, <code>or continue</code>. In <code>or err { … }</code>, <code>err</code> is the error.</p>
<p>You cannot forget this. Using a <code>T?</code> or <code>T!</code> where a <code>T</code> is needed is E0202. Testing works as well: after <code>if x != none { … }</code> or <code>ensure x != none else { … }</code>, <code>x</code> counts as a plain <code>T</code>.</p>
<p><code>panic &quot;message&quot;</code> is for bugs. It prints the message to standard error and ends the program with status 1.</p>
<h2 id="14-modules-pods-tests-routes-and-state">14. Modules, Pods, tests, routes, and state</h2>
<p><strong>Modules.</strong> A file <code>models.sr</code> is the module <code>models</code> for the files next to it:</p>
<pre class="sr-block"><code class="language-sr">// models.sr
+User = {
    name: str
}

+Task = {
    title: str
    owner: User
}</code></pre>
<pre class="sr-block"><code class="language-sr">// main.sr, next to models.sr
use models.{User, Task as Job}
use std.core.{regex, str}

+main() {
    job = Job{title: &quot;tea&quot;, owner: User{name: &quot;Amina&quot;}}
    print(&quot;{job.owner.name.to_upper()}: {job.title}&quot;)     // AMINA: tea
    print(regex.is_valid(&quot;[a-z]+&quot;))                       // true
}</code></pre>
<p>The braces say which names come from a file. A macro is written with its <code>#</code>: <code>use std.net.http.{App, #routes}</code>. A name that the file does not export is an error. <code>use models</code> alone imports everything that the file exports, and <code>models.User</code> is the same type as <code>User</code>. If two imports export the same name, you have to say <code>module.name</code>. <code>+use other</code> passes the exports of another module on.</p>
<p><strong>Pods.</strong> A project is a <em>Pod</em>: a directory with a <code>Pod.toml</code>.</p>
<pre><code class="language-bash">super new shop            # makes shop/Pod.toml and shop/src/main.sr
cd shop
super run                 # finds Pod.toml by itself
super test
super build --release     # target/release/shop
super install             # builds and copies the program onto your PATH</code></pre>
<pre><code class="language-toml">[pod]
name = &quot;shop&quot;
version = &quot;0.1.0&quot;
kind = &quot;bin&quot;              # or &quot;lib&quot;, &quot;macro&quot;

[dependencies]
geo = { path = &quot;../geo&quot; }
router = { git = &quot;https://github.com/acme/router.git&quot;, tag = &quot;v1.4.0&quot; }</code></pre>
<p><code>Pod.lock</code> records the exact commit of each dependency; commit it with an application. SPEC §8 describes the rest: features, profiles, targets, workspaces.</p>
<p><strong>Tests</strong> are blocks next to the code. They see private names, start with fresh <code>state</code>, and are left out of release builds:</p>
<pre class="sr-block"><code class="language-sr">double(n: i64) =&gt; n * 2

test &quot;doubling&quot; {
    assert_eq(double(21), 42)
    #assert(double(3) &gt; 5)
}</code></pre>
<p>When <code>#assert</code> fails, it shows the condition and the values in it.</p>
<p><strong>Routes.</strong> <code>#get(&quot;/path&quot;)</code> in front of a function makes it an HTTP handler; <code>#post</code>, <code>#put</code>, <code>#patch</code>, <code>#delete</code>, <code>#head</code>, <code>#options</code> and <code>#any</code> do the same for other methods. §21 builds a whole service.</p>
<p><strong>State.</strong> A module-level name is a constant. <code>state</code> is a variable of the module that functions may change:</p>
<pre class="sr-block"><code class="language-sr">state visits = 0

visit() : i64 {
    visits += 1
    visits
}

test &quot;state&quot; {
    visit()
    assert_eq(visit(), 2)
}</code></pre>
<p>A task has its own copy of the module's <code>state</code>, so changing one there is an error (E0302). Tasks share data through channels, <code>shared</code> cells or their results (§11).</p>
<p><code>super run --watch app.sr</code> swaps in new code when you save a file. The program keeps running, and every <code>state</code> keeps its value (SPEC §6.5).</p>
<h2 id="15-compile-time">15. Compile time</h2>
<p>A name with <code>#</code> is computed while the program is compiled. The code is ordinary Super: loops, functions, structs, text.</p>
<pre class="sr-block"><code class="language-sr">squares(n: i64) : _ {
    out = []
    for 0..n { @out.push(it * it) }
    out
}

#TABLE = squares(16)
#MASK = 0xff

Point = {
    x: f64
    y: f64
}

to_text(p: Point) : str {
    out = &quot;&quot;
    #for f in Point.fields { out += &quot;{#f}={p.(#f)} &quot; }
    out
}

test &quot;compile time&quot; {
    assert_eq(#TABLE[5], 25)
    assert_eq(300 &amp; #MASK, 44)
    assert_eq(to_text(Point{x: 1.0, y: 2.5}), &quot;x=1 y=2.5 &quot;)
}</code></pre>
<ul><li><code>#for</code> writes its body once for each element, and <code>#if</code> keeps one of its branches. A type knows its <code>fields</code>, <code>field_types</code>, <code>variants</code>, <code>name</code> and <code>size</code>.</li><li><code>#f(args)</code> calls a function while compiling. <code>&#x27;{ … }</code> is a piece of code as a value, and <code>${…}</code> puts it into the program (SPEC §3.9.4).</li><li>What depends on the running program, such as <code>state</code>, printing or files, is an error there (E0501). <code>embed &quot;logo.svg&quot;</code> puts a file into the program.</li></ul>
<p>A <strong>macro</strong> rewrites tokens and is written with rules. Use one only when a function cannot do it:</p>
<pre class="sr-block"><code class="language-sr">#swap {
    ($a:ident, $b:ident) =&gt; { $a, $b = $b, $a }
}

test &quot;a macro&quot; {
    x, y = 1, 2
    #swap(x, y)
    assert_eq([x, y], [2, 1])
}</code></pre>
<p><code>#assert</code>, <code>#assert_err</code>, <code>#dbg(expr)</code> (prints an expression and gives its value), <code>#todo</code> and <code>#unreachable</code> are macros that are always there.</p>
<p><code>#inline</code>, <code>#unroll(4)</code> and <code>#simd</code> in front of a function or loop are hints for the native build. They never change a result; <code>#simd</code> is an error if the rounds of the loop depend on each other.</p>
<p><code>#cfg(target_os = &quot;linux&quot;)</code> in front of a declaration keeps it only there (SPEC §3.11).</p>
<h2 id="16-standard-library-map">16. Standard library map</h2>
<p>The library is written in Super, under <a href="https://github.com/theHamdiz/super-lang/tree/main/stdlib"><code>stdlib/</code></a>: 160 modules. <code>use std.core.str</code> imports one; <code>use std.fmt.{json, csv}</code> several.</p>
<div class="table-wrap"><table class="data"><thead><tr><th>Layer</th><th>Modules</th><th>What for</th></tr></thead><tbody><tr><td><code>std.core</code></td><td><code>str</code> <code>bytes</code> <code>collections</code> <code>list</code> <code>regex</code> <code>unicode</code> <code>uuid</code> <code>decimal</code> <code>int</code> <code>bitset</code> <code>reduce</code> <code>traits</code> <code>own</code> <code>macros</code> <code>wide</code> <code>tasks</code> <code>cache</code> <code>trie</code> <code>fuzzy</code> <code>graph</code> <code>sketch</code></td><td>text, byte arrays, sets, queues, exact decimals, groups of tasks, caches, searches, graphs, estimates</td></tr><tr><td><code>std.fmt</code></td><td><code>json</code> <code>csv</code> <code>toml</code> <code>yaml</code> <code>xml</code> <code>xlsx</code> <code>msgpack</code> <code>protobuf</code> <code>cbor</code> <code>bin</code> <code>compress</code> <code>snappy</code> <code>zstd</code> <code>mime</code> <code>markdown</code> <code>diff</code> <code>semver</code></td><td>reading and writing formats</td></tr><tr><td><code>std.sys</code></td><td><code>fs</code> <code>path</code> <code>env</code> <code>proc</code> <code>time</code> <code>signal</code> <code>sync</code> <code>mem</code> <code>mmap</code> <code>ffi</code> <code>platform</code> <code>cli</code> <code>epoll</code> <code>io_uring</code></td><td>the operating system</td></tr><tr><td><code>std.io</code></td><td><code>stdio</code> <code>console</code> <code>fs</code> <code>buf</code> <code>poll</code> <code>socket</code> <code>archive</code> <code>walk</code> <code>watch</code></td><td>streams, files, sockets, tar and zip, walking and watching directories</td></tr><tr><td><code>std.datetime</code></td><td><code>core</code> <code>cron</code> <code>local</code></td><td>dates, time zones, schedules</td></tr><tr><td><code>std.net</code></td><td><code>http</code> <code>ws</code> <code>sse</code> <code>url</code> <code>ip</code> <code>dns</code> <code>tcp</code> <code>udp</code> <code>tls</code> <code>smtp</code> <code>grpc</code> <code>oauth2</code> <code>quic</code> <code>radix</code> <code>retry</code> <code>ratelimit</code> <code>jsonrpc</code></td><td>servers, clients, protocols</td></tr><tr><td><code>std.db</code></td><td><code>sqlite</code> <code>postgres</code> <code>mysql</code> <code>redis</code> <code>clickhouse</code> <code>migrate</code> <code>sql</code></td><td>databases</td></tr><tr><td><code>std.sec</code></td><td><code>crypto</code> <code>hash</code> <code>sha2</code> <code>argon2</code> <code>csprng</code> <code>secret</code> <code>sign</code> <code>jwt</code> <code>otp</code> <code>passkey</code> <code>encoding</code> <code>x509</code> <code>vault</code> <code>vault_client</code> <code>pq</code> <code>merkle</code></td><td>hashes, encryption, signatures, passwords, passkeys, tokens</td></tr><tr><td><code>std.math</code></td><td><code>core</code> <code>linalg</code> <code>stats</code> <code>rand</code> <code>special</code> <code>complex</code> <code>quat</code> <code>geom</code> <code>fft</code> <code>noise</code> <code>algebra</code> <code>ad</code> <code>optimize</code> <code>integrate</code> <code>interp</code> <code>poly</code> <code>bigint</code> <code>rational</code> <code>color</code></td><td>numbers, colors</td></tr><tr><td><code>std.data</code></td><td><code>frame</code> <code>column</code> <code>expr</code> <code>plan</code> <code>io</code></td><td>data frames</td></tr><tr><td><code>std.html</code></td><td><code>core</code> <code>template</code> <code>parse</code></td><td>building, templating and reading HTML</td></tr><tr><td><code>std.cli</code>, <code>std.tui</code>, <code>std.gui</code></td><td><code>cli.cmd</code>; <code>tui.ui</code>; <code>gui.ui</code> <code>gui.widgets</code> <code>gui.window</code> <code>gui.alias</code></td><td>command lines, terminal screens, windows</td></tr><tr><td><code>std.game</code></td><td><code>ecs</code> <code>physics2d</code> <code>ai</code> <code>app</code> <code>assets</code> <code>tilemap</code> <code>fx</code> <code>audio</code> <code>netcode</code></td><td>games</td></tr><tr><td><code>std.ai</code></td><td><code>client</code> <code>mcp_client</code> <code>tokenizer</code> <code>tensor</code> <code>embed</code></td><td>language models and vectors</td></tr><tr><td><code>std.diag</code></td><td><code>test</code> <code>log</code> <code>metrics</code> <code>bench</code> <code>sim</code> <code>model</code> <code>trace</code></td><td>tests, logs, metrics, timing, simulated disks and clocks, checked designs, traces</td></tr></tbody></table></div>
<p><code>list</code> and <code>own</code> hold the methods and traits that need no import; you never name them. <code>std.net.quic</code> encodes and decodes packets only; it is not a QUIC client or server. Each module begins with a comment that shows its use, and <code>super doc</code> prints the documentation of a file.</p>
<p>A program that counts words in a file:</p>
<pre class="sr-block"><code class="language-sr">use std.core.str
use std.sys.env.{env_get_or}
use std.sys.fs.{fs_read_str}

count_words(text: str) : _ {
    counts = {}
    for text.to_lower().fields() { counts[it] = (counts[it] or 0) + 1 }
    counts
}

+main() {
    path = env_get_or(&quot;INPUT&quot;, &quot;words.txt&quot;)
    text = fs_read_str(path) or err {
        print(&quot;cannot read {path}: {err}&quot;)
        return
    }
    counts = count_words(text)
    for word in counts { print(&quot;{word}: {counts[word]}&quot;) }
}

test &quot;words are counted without regard to case&quot; {
    assert_eq(count_words(&quot;Tea and\ntea&quot;), {and: 1, tea: 2})
}</code></pre>
<p>The database clients talk to real databases. SQLite needs no server:</p>
<pre class="sr-block"><code class="language-sr">use std.db.sqlite.{Sqlite}

add_tea(db: Sqlite, name: str, grams: i64) : bool! {
    db.run(&quot;INSERT INTO tea (name, grams) VALUES (?, ?)&quot;, [name, grams]) or err { fail err }
    true
}

+main() {
    db = Sqlite.open(&quot;shop.db&quot;) or err { return print(err) }
    db.exec(&quot;CREATE TABLE IF NOT EXISTS tea (id INTEGER PRIMARY KEY, name TEXT, grams INT)&quot;) or err { return print(err) }
    add_tea(db, &quot;sencha&quot;, 100) or err { return print(err) }
    rows = db.query(&quot;SELECT name, grams FROM tea WHERE grams &gt;= ?&quot;, [50]) or err { return print(err) }
    for rows { print(&quot;{it.name}: {it.grams} g&quot;) }
}</code></pre>
<p><code>Pg.open(&quot;postgres://user:secret@host/db&quot;, 8)</code> and <code>Mysql.open</code> take the same calls and hold a pool of connections. All of this works under <code>super run</code>, <code>super test</code> and in native binaries.</p>
<p>Clients for hosted services (<code>openai</code>, <code>claude</code>, <code>gemini</code>, <code>openrouter</code>, <code>deepseek</code>, <code>elevenlabs</code>, <code>seedance</code>, <code>supabase</code>, <code>neon</code>, <code>cockroachdb</code>, <code>mariadb</code>, <code>meilisearch</code>) are Pods under <a href="https://github.com/theHamdiz/super-lang/tree/main/pods"><code>pods/</code></a>, which you add as dependencies.</p>
<h1 id="part-iii--putting-programs-together">Part III — Putting programs together</h1>
<h2 id="17-data-layout-for-hot-loops">17. Data layout for hot loops</h2>
<p>A list of structs is the natural choice for most data. If one loop touches one or two fields of very many elements, separate arrays are faster: the numbers it needs lie side by side, and arrays of plain numbers are stored without a tag per element.</p>
<pre class="sr-block"><code class="language-sr">integrate(@x: _, @y: _, vx: _, vy: _, dt: f64) {
    for i in 0..len(x) {
        x[i] += vx[i] * dt
        y[i] += vy[i] * dt
    }
}

test &quot;integration&quot; {
    x, y = [0.0, 1.0], [0.0, 0.0]
    integrate(@x, @y, [2.0, 4.0], [1.0, 1.0], 0.5)
    assert_eq(x, [1.0, 3.0])
    assert_eq(y, [0.5, 0.5])
}</code></pre>
<p>While the call runs, nobody else can change <code>x</code>. In a native build Super passes that on to the C compiler (<code>restrict</code>), which may then use vector instructions. The JIT compiles such loops too, one number at a time.</p>
<p>When every new value depends on several old ones, as in a flock or a blur, write into a second array and swap the two at the end: <code>vx, next_vx = next_vx, vx</code>. Such a loop can also run with <code>par</code>, because each round writes only its own element.</p>
<h2 id="18-building-values-with">18. Building values with <code>.{…}</code></h2>
<p>Where the type is known, from a result, a parameter, a field or a declared variable, <code>.{…}</code> builds it without its name:</p>
<pre class="sr-block"><code class="language-sr">Address = {
    city: str
    zip: str = &quot;&quot;
}

Customer = {
    id: i64
    name: str
    address: Address
}

new_customer(id: i64, name: str, city: str) : Customer =&gt; .{id, name, address: .{city}}

find_customer(id: i64) : Customer? =&gt; id == 1 ? new_customer(1, &quot;Amina&quot;, &quot;Cairo&quot;) : none

test &quot;places with a type&quot; {
    c = find_customer(7) or .{id: 0, name: &quot;Guest&quot;, address: .{city: &quot;?&quot;}}
    assert_eq(c.name, &quot;Guest&quot;)
    assert_eq(new_customer(2, &quot;Noor&quot;, &quot;Giza&quot;).address.city, &quot;Giza&quot;)
}</code></pre>
<p>The fields are checked: an unknown one is E0103, a missing one E0201. <code>{id, name}</code> without the dot is a record, not a <code>Customer</code>.</p>
<h2 id="19-what-lives-how-long">19. What lives how long</h2>
<p>You do not manage memory, but you do decide what your program <em>keeps</em>:</p>
<div class="table-wrap"><table class="data"><thead><tr><th>It should live</th><th>Put it in</th></tr></thead><tbody><tr><td>for this function</td><td>a local variable</td></tr><tr><td>after this function</td><td>the result, or an <code>@</code> parameter</td></tr><tr><td>for the whole program</td><td><code>state</code>, or a variable of <code>main</code> that you pass on</td></tr><tr><td>in another task</td><td>an argument of the task, or a channel</td></tr><tr><td>after the program ends</td><td>a file or a database</td></tr></tbody></table></div>
<p>A <code>state</code> map that only ever grows is still a memory leak, in any language. Give caches a limit.</p>
<p>Files, sockets and database connections are not memory. Close them when you are done, usually with <code>close</code>.</p>
<p>An HTTP server needs nothing special. The memory of a request is gone when the request is answered; what you store in <code>state</code> stays.</p>
<h2 id="20-errors-at-the-edge">20. Errors at the edge</h2>
<p>Low-level functions return an error and add what they know. The edge of the program, <code>main</code> or a request handler, decides what to do with it:</p>
<pre class="sr-block"><code class="language-sr">use std.fmt.toml.{toml_parse}
use std.sys.fs.{fs_read_str}

Config = {
    port: i64
    name: str
}

parse_config(text: str) : Config! {
    doc = toml_parse(text) or err { fail &quot;not valid TOML: {err}&quot; }
    port = doc.get_int(&quot;server.port&quot;) or 8080
    name = doc.get_str(&quot;server.name&quot;) or fail &quot;server.name is missing&quot;
    .{port, name}
}

load_config(path: str) : Config! {
    text = fs_read_str(path) or err { fail &quot;cannot read {path}: {err}&quot; }
    parse_config(text) or err { fail &quot;{path}: {err}&quot; }
}

+main() : i64 {
    config = load_config(&quot;app.toml&quot;) or err {
        print(err)
        return 1
    }
    print(&quot;{config.name} on port {config.port}&quot;)
    0
}

test &quot;configuration&quot; {
    good = parse_config(&quot;[server]\nname = \&quot;shop\&quot;\n&quot;) or .{port: 0, name: &quot;&quot;}
    assert_eq(good, Config{port: 8080, name: &quot;shop&quot;})
    #assert_err(parse_config(&quot;[server]\nport = 1\n&quot;), &quot;server.name is missing&quot;)
}</code></pre>
<p>Use a default where a value is really optional, such as the port here. Do not use one to hide a failure: a default for a missing password or an unreadable file only moves the problem.</p>
<p>A <code>main</code> that declares <code>: i64</code> sets the exit status with its result. An error that nobody handles ends the program with a message and status 1.</p>
<h2 id="21-a-json-service">21. A JSON service</h2>
<p>A complete service with storage and tests:</p>
<pre class="sr-block"><code class="language-sr">use std.db.sqlite.{Sqlite}
use std.net.http.{
    App, bad_request, created, ok, Request, Response, TestClient, text, unavailable, #routes,
}

NewNote = {
    text: str
}

open_db(path: str) : Sqlite! {
    db = Sqlite.open(path) or err { fail err }
    db.exec(&quot;CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)&quot;) or err { fail err }
    db
}

add_note(db: Sqlite, req: Request) : Response {
    note = req.json(NewNote) or err { return bad_request({error: &quot;{err}&quot;}) }
    ensure note.text != &quot;&quot; else { return bad_request({error: &quot;text is empty&quot;}) }
    row = db.query_one(&quot;INSERT INTO notes (body) VALUES (?) RETURNING id, body&quot;, [note.text]) or err {
        print(&quot;database: {err}&quot;)
        return unavailable({error: &quot;try again later&quot;})
    }
    created(row)
}

list_notes(db: Sqlite) : Response {
    notes = db.query(&quot;SELECT id, body FROM notes ORDER BY id&quot;, []) or err {
        print(&quot;database: {err}&quot;)
        return unavailable({error: &quot;try again later&quot;})
    }
    ok({notes})
}

build_app(db: Sqlite) : App {
    #routes {
        get &quot;/health&quot; { ok({ok: true}) }
        get &quot;/notes&quot; { list_notes(db) }
        post &quot;/notes&quot; |req| { add_note(db, req) }
    }
}

+main() {
    db = open_db(&quot;notes.db&quot;) or err { return print(err) }
    app = build_app(db)
    print(&quot;http://127.0.0.1:8080&quot;)
    @app.serve(&quot;127.0.0.1:8080&quot;) or err { return print(err) }
}

test &quot;notes are stored and listed&quot; {
    db = open_db(&quot;:memory:&quot;) or err { return print(err) }
    client = TestClient.new(build_app(db))
    assert_eq(@client.post(&quot;/notes&quot;, &quot;{\&quot;text\&quot;: \&quot;Buy tea\&quot;}&quot;).status, 201)
    assert_eq(@client.post(&quot;/notes&quot;, &quot;{\&quot;text\&quot;: \&quot;\&quot;}&quot;).status, 400)
    assert_eq(@client.post(&quot;/notes&quot;, &quot;\{bad&quot;).status, 400)
    res = @client.get(&quot;/notes&quot;)
    assert_eq(res.body, &quot;\{\&quot;notes\&quot;:[\{\&quot;body\&quot;:\&quot;Buy tea\&quot;,\&quot;id\&quot;:1\}]\}&quot;)
}</code></pre>
<ul><li><code>TestClient</code> calls the routes without a network.</li><li><code>req.json(NewNote)</code> checks the fields and their types and tells the client what is wrong.</li><li>Values travel as parameters (<code>?</code>), never pasted into the SQL text.</li><li>Ctrl-C stops the server after the requests that have begun.</li></ul>
<p>For HTTPS and several CPU cores, use <code>serve_with</code>:</p>
<pre class="sr-block"><code class="language-sr">use std.net.http.{ok, ServeConfig, #routes}

+main() {
    app = #routes {
        get &quot;/health&quot; { ok({ok: true}) }
    }
    config = ServeConfig.defaults()
    config = @config.tls(&quot;cert.pem&quot;, &quot;key.pem&quot;).workers(0)     // 0: one process per CPU
    @app.serve_with(&quot;0.0.0.0:8443&quot;, config) or err { print(err) }
}</code></pre>
<p>Workers are separate processes: a <code>state</code> exists once in each, so shared data belongs in the database. <code>ServeConfig</code> also limits time, sizes and connections. A panic in a handler ends its process: its client gets a 500, waiting ones a 503, and with several workers, or with <code>.restart_on_crash()</code>, a new process takes over. All of this works under <code>super run</code> and in the executable that <code>super build --release</code> makes. The <a href="https://thehamdiz.github.io/super-lang/http-server/">HTTP server page</a> covers streaming and WebSocket.</p>
<h2 id="22-a-simulation-with-fixed-steps">22. A simulation with fixed steps</h2>
<p>Games and simulations stay reproducible when time advances in equal steps, however fast the frames come. <code>std.game.ecs</code> stores the components of many entities, and <code>for</code> walks over those that have the ones you name:</p>
<pre class="sr-block"><code class="language-sr">use std.game.ecs.{World}

+Pos = { x: f64 = 0.0, y: f64 = 0.0 }
+Vel = { vx: f64 = 0.0, vy: f64 = 0.0 }

STEP = 1.0 / 60.0

state world = World.new()
state waiting = 0.0

move_all(dt: f64) {
    for @(pos: Pos), (vel: Vel) in world {
        pos.x += vel.vx * dt
        pos.y += vel.vy * dt
    }
}

/// Runs as many steps as fit into `seconds`, at most eight.
frame(seconds: f64) : i64 {
    waiting += seconds
    steps = 0
    while waiting &gt;= STEP &amp;&amp; steps &lt; 8 {
        move_all(STEP)
        waiting -= STEP
        steps += 1
    }
    steps
}

test &quot;equal steps&quot; {
    ship = @world.spawn()
    @world.add(ship, &quot;Pos&quot;, Pos{})
    @world.add(ship, &quot;Vel&quot;, Vel{vx: 60.0})
    assert_eq(frame(0.04), 2)
    pos = world.get(ship, &quot;Pos&quot;)
    #assert((pos.x - 2.0).abs() &lt; 0.000001)
}</code></pre>
<p>The <code>@</code> marks the components that the loop changes. Because <code>world</code> is a <code>state</code>, <code>super run --watch</code> lets you edit <code>move_all</code> while the game goes on. For results that must repeat exactly, seed the random numbers (<code>std.math.rand</code>) and keep the clock out of the step.</p>
<h2 id="23-tables-made-at-compile-time">23. Tables made at compile time</h2>
<p>A table that depends only on constants need not be computed when the program starts:</p>
<pre class="sr-block"><code class="language-sr">use std.core.bytes.{str_to_bytes}

crc_entry(n: i64) : i64 {
    c = n
    for 0..8 { c = if (c &amp; 1) == 1 { (c &gt;&gt; 1) ^ 0xEDB88320 } else { c &gt;&gt; 1 } }
    c
}

#CRC = (0..256).map(crc_entry(it))

crc32(data: _) : i64 {
    c = 0xFFFFFFFF
    for data { c = (c &gt;&gt; 8) ^ #CRC[(c ^ it) &amp; 255] }
    c ^ 0xFFFFFFFF
}

test &quot;the check value of CRC-32&quot; {
    assert_eq(crc32(str_to_bytes(&quot;123456789&quot;)), 0xCBF43926)
}</code></pre>
<p>The same function <code>crc_entry</code> could run in the program; the <code>#</code> only says when. The library has this checksum in <code>std.fmt.compress</code>.</p>
<h2 id="24-pipeline-or-loop">24. Pipeline or loop?</h2>
<p>Take a pipeline when one value comes out, a loop when several do or when you need to leave early:</p>
<pre class="sr-block"><code class="language-sr">Reading = {
    value: f64
    valid: bool = true
}

energy(readings: _) : f64 =&gt; readings.keep(it.valid).map(it.value * it.value).sum()

summary(readings: _) : _ {
    total, rejected = 0.0, 0
    for readings {
        if it.valid { total += it.value } else { rejected += 1 }
    }
    {total, rejected}
}

test &quot;readings&quot; {
    xs = [Reading{value: 3.0}, Reading{value: 9.0, valid: false}, Reading{value: 4.0}]
    assert_eq(energy(xs), 25.0)
    assert_eq(summary(xs), {total: 7.0, rejected: 1})
}</code></pre>
<p><code>par_sum</code> and its relatives may split the work over threads in a native build. Adding floats in another order can change the last digits, so use them where that does not matter, or add integers.</p>
<h1 id="part-iv--programs-to-read">Part IV — Programs to read</h1>
<h2 id="25-the-examples">25. The examples</h2>
<p>Every directory in <a href="https://github.com/theHamdiz/super-lang/tree/main/examples"><code>examples/</code></a> has tests that run without a network: <code>super test examples/&lt;name&gt;</code>. Start with those in bold.</p>
<div class="table-wrap"><table class="data"><thead><tr><th>Example</th><th>Look at it for</th></tr></thead><tbody><tr><td><strong><code>00_hello_api</code></strong></td><td>the smallest JSON service with tests</td></tr><tr><td><code>01_space_shooter</code></td><td>a terminal game: entities, collisions, waves, a <code>state</code> world that survives hot reload</td></tr><tr><td><code>02_task_api</code></td><td>a backend in several modules: SQLite, login with password hashes and tokens, routes</td></tr><tr><td><code>03_log_analyzer</code></td><td>a million log lines counted by sixteen workers</td></tr><tr><td><code>04_law_verify</code></td><td>laws and proofs for <code>super verify</code></td></tr><tr><td><code>04_roguelike_dungeon</code></td><td>a turn-based game: rooms, path finding, field of view</td></tr><tr><td><code>05_tower_defense</code></td><td>50,000 units in columns, targeting through a grid, projectiles, economy</td></tr><tr><td><code>06_physics_sandbox</code></td><td>2D bodies that bounce and spin, found through a quadtree</td></tr><tr><td><code>07_realtime_chat_broker</code></td><td>rooms, channels, heartbeats and timeouts</td></tr><tr><td><code>08_kv_cache_engine</code></td><td>a key-value store with expiry, written behind to Redis</td></tr><tr><td><code>09_http_load_tester</code></td><td>workers that call a server and each return a report, percentiles</td></tr><tr><td><code>10_mapreduce_kv</code></td><td>map and reduce with tasks that return their results</td></tr><tr><td><code>11_voxel_raycast</code></td><td>casting rays through a grid with <code>par</code></td></tr><tr><td><code>12_boids_flocking</code></td><td>a flock with separate arrays for each quantity</td></tr><tr><td><code>13_multiplayer_tick</code></td><td>a server simulation with fixed steps</td></tr><tr><td><code>14_tcp_message_broker</code></td><td>a TCP server: binary frames and topics</td></tr><tr><td><code>15_http_radix_framework</code></td><td>how a router works inside, on a radix tree</td></tr><tr><td><code>16_resp_lru_cache</code></td><td>a cache server that speaks the Redis protocol</td></tr><tr><td><code>17_log_ingest_pipeline</code></td><td>parsing text in worker tasks with bounded memory</td></tr><tr><td><code>18_rigidbody_sandbox</code></td><td>integration and contacts in separate passes</td></tr><tr><td><code>19_ws_multiroom_chat</code></td><td>chat rooms over one WebSocket, with replay of missed messages</td></tr><tr><td><code>20_game_server_ws_sync</code></td><td>snapshots of a game world, and prediction in the client</td></tr><tr><td><code>21_cli_ledger</code>, <code>22_cli_ship</code></td><td>command lines with <code>std.cli.cmd</code></td></tr><tr><td><code>23_tui_ops</code>, <code>24_tui_inbox</code></td><td>terminal screens with <code>std.tui</code></td></tr><tr><td><code>25_gui_studio</code>, <code>26_gui_atlas</code></td><td>windows with <code>std.gui</code></td></tr><tr><td><strong><code>27_gui_todo</code></strong></td><td>a window whose data lives in SQLite</td></tr><tr><td><code>28_gui_breakout</code>, <code>29_gui_invaders</code>, <code>30_gui_snake</code></td><td>small games in a window</td></tr><tr><td><code>31_escape_service</code></td><td>a test program for the memory of a server</td></tr><tr><td><strong><code>32_notes_api</code></strong></td><td>a service on SQLite or PostgreSQL, with migrations</td></tr><tr><td><strong><code>43_super_in_super</code></strong></td><td>a compiler for Super, written in Super, that compiles itself</td></tr><tr><td><strong><code>44_bare_metal</code></strong></td><td>a program without an operating system, and the registers of its machine</td></tr></tbody></table></div>
<p>The <code>doc_*</code> directories hold the short programs of the documentation, and <code>interop_c</code>, <code>interop_cpp</code> and <code>interop_rust</code> call Super from other languages.</p>
<h2 id="26-the-benchmark-programs">26. The benchmark programs</h2>
<p><a href="https://github.com/theHamdiz/super-lang/tree/main/benchmarks"><code>benchmarks/</code></a> holds twenty algorithms, each written in Super and in ten other languages. They are good reading for numeric code: <code>01_nbody</code> for plain loops over arrays, <code>03_astar_pathfinding</code> for a heap in reused buffers, <code>09_matmul_tiled</code> for loop order, <code>10_sha256_merkle_tree</code> for bit operations, <code>13_polars_data_pipeline</code> for joins and grouping.</p>
<p>All versions must print the same checksum. The published times come from one run on one machine and are in <a href="https://github.com/theHamdiz/super-lang/blob/main/docs/REPORT.md"><code>docs/REPORT.md</code></a>, together with the method; <a href="https://github.com/theHamdiz/super-lang/blob/main/benchmarks/REPRODUCE.md"><code>benchmarks/REPRODUCE.md</code></a> says how to repeat it. The rows named SuperJit were measured with <code>super run --jit</code>, which runs a cached C23 build, not with the JIT of the VM.</p>
<h1 id="part-v--tools">Part V — Tools</h1>
<h2 id="27-the-super-command">27. The <code>super</code> command</h2>
<div class="table-wrap"><table class="data"><thead><tr><th>Command</th><th>Does</th></tr></thead><tbody><tr><td><code>super check</code></td><td>finds errors without running</td></tr><tr><td><code>super run</code> (<code>r</code>)</td><td>runs a file or the Pod; <code>--watch</code> swaps in edited code</td></tr><tr><td><code>super test</code></td><td>runs the <code>test</code> blocks of a file, directory or Pod; <code>--filter TEXT</code>, <code>--failed</code>, <code>--list</code>, <code>--slowest N</code> choose and measure</td></tr><tr><td><code>super build</code> (<code>b</code>)</td><td>makes a native executable</td></tr><tr><td><code>super verify</code> (<code>v</code>)</td><td>checks laws (§28)</td></tr><tr><td><code>super fmt</code>, <code>super lint</code></td><td>layout, and style rules</td></tr><tr><td><code>super doc</code></td><td>documentation from <code>///</code> comments</td></tr><tr><td><code>super new</code>, <code>super add</code>, <code>super update</code></td><td>create a Pod, change its dependencies</td></tr><tr><td><code>super install</code>, <code>list</code>, <code>which</code>, <code>uninstall</code></td><td>put a Pod's program onto your <code>PATH</code>, and manage those</td></tr><tr><td><code>super clean</code></td><td>removes build output</td></tr><tr><td><code>super targets</code></td><td>lists the systems you can build for</td></tr><tr><td><code>super disasm --jit</code></td><td>shows what the JIT makes of each function, or why it leaves one alone</td></tr></tbody></table></div>
<p>Without a file name, <code>check</code>, <code>run</code>, <code>test</code> and <code>build</code> work on the Pod around the current directory. <code>super help &lt;command&gt;</code> prints all options.</p>
<p><code>super build</code> has five profiles. <code>dev</code> (the default) keeps tests and debug information. <code>--release</code> (<code>-r</code>) turns on all optimizations that keep results exact. <code>--profile size</code> makes a small file. <code>--profile fast</code> adds <code>-ffast-math</code>, which gives up exact floating-point results. <code>--profile test</code> is what <code>super test</code> uses.</p>
<p><code>--target aarch64-unknown-linux-gnu</code> builds for another system, <code>--target wasm32-wasi</code> for WebAssembly, and <code>--target wasm32-unknown-unknown</code> for WebAssembly in a browser or another host without a system (SPEC §6.2); this works best with <code>zig</code> installed. <code>--target riscv64gc-unknown-none-elf</code> and its relatives for x86-64, ARM64 and Cortex-M make a program that runs on the processor alone; <code>examples/44_bare_metal</code> is one. The release build uses the instructions of the machine that builds. Pass <code>--target-cpu generic</code> if the program is to run elsewhere.</p>
<p>What the executable contains depends on the program (SPEC §6.2). Pure computation becomes C alone. Files, databases, TLS and the HTTP server come from the runtime library that is installed with Super. Programs with channels, <code>select</code> or <code>shared</code> cells carry the VM with them.</p>
<h2 id="28-laws">28. Laws</h2>
<p>A test shows that one case works. A <strong>law</strong> says what holds for every input, and <code>super verify</code> tries to prove it or to find a counterexample. Laws live next to the module, in <code>clamp.law.sr</code> for <code>clamp.sr</code>:</p>
<pre class="sr-block"><code class="language-sr">clamp(x: i64, lo: i64, hi: i64) : i64 {
    if x &lt; lo { return lo }
    if x &gt; hi { return hi }
    x
}

#law(&quot;clamp stays within its limits&quot;)
clamp_within(x: i64, lo: i64, hi: i64) {
    ensure lo &lt;= hi else { return }
    y = clamp(x, lo, hi)
    #assert(y &gt;= lo &amp;&amp; y &lt;= hi)
}</code></pre>
<p><code>super verify</code> answers with one of six words. <code>proved</code>: it holds for all inputs. <code>checked</code>: a law without inputs was run. <code>bounded</code>: it holds for all inputs up to the size that is shown, and larger ones were tried. <code>tested</code>: it held for generated inputs, which is evidence, not proof. <code>falsified</code>: here is an input that breaks it. <code>unproved</code>: nothing was established. Integers, floats, <code>bool</code>, structs and arrays of known length can be proved, laws about text and arrays of any length hold up to a bound, and laws about square roots, sines and the like are tested (SPEC §7.1).</p>
<p>A law about one function can stand on the function:</p>
<pre class="sr-block"><code class="language-sr">#requires(low &lt;= high)
#ensures(result &gt;= low &amp;&amp; result &lt;= high)
limit(x: i64, low: i64, high: i64) : i64 {
    if x &lt; low { return low }
    if x &gt; high { return high }
    x
}</code></pre>
<p><code>super verify</code> proves what it ensures, as the law <code>limit.contract</code>. What it requires is checked at every call, and a caller that can break it fails its own law.</p>
<h2 id="29-editors-and-agents">29. Editors and agents</h2>
<p><code>super lsp</code> is a language server: errors while you type, types on hover, completion, go to definition, rename, formatting. The repository has extensions for VS Code (<code>editors/vscode/</code>) and Zed (<code>editors/zed/</code>), a Tree-sitter grammar and a TextMate bundle. Other editors need only the command <code>super lsp</code>; <code>editors/README.md</code> has the setup for Neovim and Helix.</p>
<p><code>super mcp</code> serves the same knowledge to coding agents over the Model Context Protocol: language features, examples, the source of the standard library, and <code>super_verify</code>.</p>
<h2 id="30-working-with-other-languages">30. Working with other languages</h2>
<p>Super can be embedded. <code>crates/super-ffi</code> offers a C interface and a C++ header, and a Rust program registers its functions with one line each. The three <code>interop_*</code> examples are complete.</p>
<p><code>super bindgen</code> writes a C header for the exported declarations of a file: numbers, texts, structs and sums cross by value, and each function returns 0, or -1 with the reason in <code>super_last_error</code>. In the other direction, <code>std.sys.ffi</code> opens shared libraries. Structs have the layout that C gives them: <code>#assert_size(Name, 24)</code> checks it while compiling.</p>
<p><code>super emit-c app.sr</code> writes the generated C, if you want to read it.</p>
<h2 id="31-measuring">31. Measuring</h2>
<p>Measure before you tune, and measure a release build. <code>std.diag.bench</code> times a function; a profiler works on a native build with <code>-g</code>.</p>
<p>When something is slow:</p>
<ol><li>Look for work that grows faster than the data: a <code>contains</code> inside a loop, text built with <code>+</code> in a loop, a query per row.</li><li><code>super disasm --jit app.sr</code> names the operation that keeps a hot function in the VM.</li><li>Put the numbers of a hot loop into arrays of their own (§17).</li><li>Only then try <code>par</code>, <code>#unroll</code> or <code>#simd</code>, and compare the results with those of the plain version.</li></ol>
<h2 id="32-before-you-ship">32. Before you ship</h2>
<ul><li><code>super check</code>, <code>super test</code> and <code>super lint</code> are clean.</li><li>Tests cover the failures too: bad input, a missing file, a refused connection.</li><li>Everything that comes from outside has a limit: sizes, counts, times.</li><li><code>Pod.lock</code> is committed.</li><li>You ran the executable from <code>super build --release</code>, not only <code>super run</code>.</li></ul>
<p>Super is at version 0.1.0. Syntax and library may still change before 1.0, and nobody has reviewed its security independently; <a href="https://github.com/theHamdiz/super-lang/blob/main/docs/SAFETY_CLAIMS.md"><code>docs/SAFETY_CLAIMS.md</code></a> lists what is tested and what is not.</p>
<p>From here, read the <a href="https://github.com/theHamdiz/super-lang/blob/main/BOOK.md">book</a> for the reasons, the <a href="https://github.com/theHamdiz/super-lang/blob/main/SPECIFICATION.md">specification</a> for the rules, and <code>examples/</code> for whole programs.</p><p><strong>Next:</strong> <a href="syntax.html">Language</a></p>
