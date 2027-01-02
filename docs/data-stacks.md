# Super · Memory and ownership

<h1>Memory and ownership</h1>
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
<p><strong>Next:</strong> <a href="stdlib-ref.html">Stdlib</a> · <strong>Related:</strong> <a href="http-server.html">HTTP server</a></p>
