<!--
id: bindings
title: Bindings & inferred literals
category: syntax
summary: Values are immutable until changed through @ or =; types follow the name; several values on one line; struct literals without the name.
tags: let; const; infer; export; struct-literal; multi-binding
-->
# Bindings

```super
+TaxRate = 0.14
host = "localhost"
port: u16 = 8080
+tasks, +next_id, owner = [], 1, "Ahmad"

+Account = { id: i64, name: str, balance: f64 }

open_account(id: i64, name: str) : Account => .{id, name, balance: 0.0}

main() {
    a, b = 1, 2
    a, b = b, a
    print("{a} {b} {host}:{port}")      // 2 1 localhost:8080
    print(open_account(1, owner))       // Account{balance: 0, id: 1, name: "Ahmad"}
}
```

- At the top level of a file, `+` exports a name; without it the name belongs to the file.
- Write a type after the name when you want one: `port: u16`. Otherwise it follows from the value.
- `a, b = 1, 2` makes two locals; `a, b = b, a` swaps them: the right side is worked out first.
  Each value may have its own `or`: `a, b = first(xs) or 0, last(xs) or 0`.
- `name = value` on a local that exists stores into it. The value has to fit its type.
- `.{id, name}` takes the struct from the type expected there.
<!--
id: collections
title: Arrays, maps, records
category: syntax
summary: Arrays from 0, maps with bare or computed keys, records, and their methods.
tags: array; map; record; push; sort; methods
-->
# Collections

```super
main() {
    scores = [10, 20, 30]
    @scores.push(40)
    @scores.sort_by(|a, b| => a > b)
    print(scores)                                       // [40, 30, 20, 10]
    print(scores.keep(it > 15).map(it * 2).sum())       // 180

    key = "x-trace"
    headers = {accept: "json", "content-type": "text/plain", [key]: "100"}
    headers["x-new"] = "1"
    old = @headers.remove("accept") or "nothing"
    print("{old} {headers.has(key)}")                   // json true
    print(headers.keys())                               // ["content-type", "x-new", "x-trace"]
    for name in headers { print("{name}: {headers[name]}") }
}
```

- Methods that change the collection need `@`: `push pop extend insert remove truncate clear swap
  reverse sort sort_by`, and `remove(key)` on maps.
- Others: `is_empty first last contains index_of binary_search find position count min_by max_by
  join take skip take_while skip_while partition sorted sorted_by reversed unique zip chunks windows
  flat flat_map`; on maps `keys values has is_empty`. They need no import.
- Where a function of one value is expected, an expression with `it` is enough: `xs.find(it > 3)`,
  `users.max_by(it.age)`.
- `xs[i]` outside the array stops the program; an absent key gives `none`; `xs[a..b]` stays inside.
- A range is the list of its integers: `(2..6)[1]` is 3, `(0..3) == [0, 1, 2]`.
- A loop over a map gives its keys, in alphabetical order.
- Assigning or passing a collection gives a copy in meaning. Storage is shared until one side
  changes, so that costs nothing.
<!--
id: structs-sums
title: Named structs & sum types
category: types
summary: Structs with C layout, sum types with payloads, methods, file-private members.
tags: struct; enum; sum; method; visibility
-->
# Structs and sums

```super
+User = {
    id: i64
    name: str
    balance: f64 = 0.0
    -secret_token: str = "internal"

    discount(@self, percent: f64) : f64 {
        cut = self.balance * (percent / 100.0)
        self.balance -= cut
        self.balance
    }
}

Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)

    amount_or(self, fallback: f64) : f64 {
        when self {
            Status.Paid { amount } => amount
            else => fallback
        }
    }
}

main() {
    u = User{id: 1, name: "Amina", balance: 200.0}
    print(@u.discount(10.0))                    // 180
    print(Status.Paid(49.5).amount_or(0.0))     // 49.5
    print(Status.Pending.amount_or(0.0))        // 0
}
```

Inside a `+Struct`, members are public by default; prefix `-` for file-private.
<!--
id: conditional-types
title: Types with a condition
category: types
summary: Month = i64 where 1 <= it && it <= 12: values are checked where they become a Month.
tags: where; refinement; condition; range; validation
-->
# Types with a condition

```super
Month = i64 where 1 <= it && it <= 12

next(m: Month) : Month => m == 12 ? 1 : m + 1

main() {
    print(next(12))                 // 1
    month = Month.of(13) or err {
        print(err)                  // 13 is not a Month: `1 <= it && it <= 12` is false
        1
    }
    print(month + 12)               // 13
}
```

- The plain type is a number, `bool`, `str`, `duration` or another type with a condition.
- Checked wherever a plain value reaches a variable, field, parameter, result or element of the
  type. A constant that breaks the condition is E0201; any other wrong value is a panic.
- `Month.of(n)` gives a `Month!`: use it for input. Decoding JSON gives an error too.
- Reading gives the plain type: `month + 12` is an `i64`.
- A list `[i64]` does not fit where `[Month]` is declared; `[Month]` fits `[i64]`.
<!--
id: functions-ufcs
title: Functions, methods, @ and it
category: syntax
summary: No keyword for functions; => for one expression; any function can be called with a dot; @ marks what a call may change.
tags: function; method; ufcs; mutation; it; closure; pipeline
-->
# Functions

```super
+Cart = {
    total: f64 = 0.0

    add(@self, price: f64) : f64 {
        self.total += price
        self.total
    }
}

with_tax(amount: f64) : f64 => amount * 1.5

raise(@cart: Cart, by: f64) { cart.total += by }

main() {
    cart = Cart{}
    @cart.add(100.0)
    raise(@cart, 50.0)
    print(cart.total.with_tax())                    // 225
    print([1, 2, 3].map(it * 2).keep(it > 2))       // [4, 6]
    twice = |x| => x * 2
    print(twice(21))                                // 42
}
```

- `a.f(b)` calls the method `f`, or the function `f(a, b)`.
- `@` in front of a receiver or argument allows the call to change it. Without `@` a call works on
  its own copy.
- `it` is the element inside `map`, `keep`, `any`, `all`, `for` and `when`. Elsewhere write a
  closure: `|a, b| => a - b`, `|x| { … }`, `|| { … }`.
- A closure works on copies of the locals it uses. A change that would be lost is error E0306.
<!--
id: control-flow
title: when, ensure, for, if
category: control
summary: when with values, conditions and sum cases; ensure guards; for and while; conditions after a statement.
tags: when; ensure; for; break; match
-->
# Control flow

```super
User = { name: str, active: bool = true }

tier(amount: f64) : str {
    when amount {
        it > 1000.0 => "Tier 1: {it}"
        it > 100.0 => "Tier 2: {it}"
        else => "Tier 3: {it}"
    }
}

size(grams: i64) : str {
    when grams {
        0 | 1 => "nothing"
        2..500 => "letter"
        else => "parcel"
    }
}

process(target: User) : str {
    ensure target.active else { return "skipped" }
    "Processing {target.name}"
}

first_even(xs: [i64]) : i64 {
    for x in xs { return x if x % 2 == 0 }
    -1
}

main() {
    print(tier(250.0))                              // Tier 2: 250
    print(size(300))                                // letter
    print(process(User{name: "Amina"}))             // Processing Amina
    print(first_even([3, 8, 4]))                    // 8

    scores = [10, 20]
    for @scores { it += 5 }
    for scores { print("{index}: {it}") }           // 0: 15, 1: 25
    for n in 0..3 { print(n) }                      // 0, 1, 2
}
```

- Conditions are `bool`; numbers and texts have no truth value.
- `|` separates alternatives of an arm, also `Shape.Circle { r } | Shape.Ball { r } => r`.
- `if`, `when` and `a ? b : c` have a value. A `when` over a sum type names every case or has `else`.
- `return`, `break`, `continue` and `fail` may be followed by `if condition`.
- `while c { … }` and `loop { … }` also exist.
<!--
id: optionals-errors
title: Optionals (?), value errors (!), or
category: types
summary: A value that may be missing is T?, one that may be an error T!; or says what happens then.
tags: optional; error; or; fail; none
-->
# Optionals and errors

```super
+User = { id: i64, name: str }

find_user(id: i64) : User? {
    if id == 1 { return .{id, name: "Amina"} }
    none
}

read_port(text: str) : i64! {
    ensure text != "" else { fail "empty" }
    8080
}

main() {
    user = find_user(2) or .{id: 0, name: "Guest"}
    port = read_port("") or err {
        print("no port: {err}")         // no port: empty
        3000
    }
    print("{user.name} {port}")         // Guest 3000
}
```

- `T?` may be `none`, `T!` may be an error made with `fail`. Neither is accepted where a `T` is
  needed.
- After `or`: another value, `err { … }`, or `return`, `fail`, `break`, `continue`, `panic`.
- `if user != none { … }` makes `user` a `User` inside the block.
- `panic` ends the program. Nothing catches it; use `fail` for what a caller may handle.
<!--
id: tests
title: First-class test blocks
category: testing
summary: test blocks with private access; stripped in release builds.
tags: test; assert; release; property; mock; replace; cases
-->
# Tests

```super
+User = {
    id: i64
    name: str
    -balance: f64 = 0.0

    discount(@self, percent: f64) : f64 {
        self.balance -= self.balance * (percent / 100.0)
        self.balance
    }
}

test "discount reduces balance accurately" {
    u = User{id: 1, name: "Amina", balance: 200.0}
    new_bal = @u.discount(25.0)
    assert_eq(new_bal, 150.0)
}
```

Run with `super test [path]`: every failing test is reported. `--filter TEXT` runs the tests
whose name contains the text, `--failed` those that failed the last time, `--list` prints the
names, `--slowest N` shows what takes long. Files that passed and did not change are skipped;
`--all` runs them too. Release builds strip `test` blocks.

## Many values, and functions replaced

```super
shares(cents: i64, people: i64) : [i64] {
    each_one, rest = cents / people, cents % people
    (0..people).map(it == 0 ? each_one + rest : each_one)
}

test "nothing gets lost" (cents: i64, people: i64) {
    if people < 1 || people > 50 { return }
    assert_eq(shares(cents, people).sum(), cents)
}

price(id: i64) : i64! { fail "no server for {id}" }

total(ids: [i64]) : i64! {
    sum = 0
    for ids { sum += price(it) or err { fail err } }
    sum
}

test "the total of two" {
    #replace(price, |id| => id * 10)
    assert_eq(total([1, 2]) or 0, 30)
}
```

- A test with parameters runs for a hundred values (`SUPER_CASES=N` for others) and reports the
  smallest that fails. Every run tries the same ones.
- `#replace(function, closure)` stands at the top of a test and lasts until it ends, for all callers.
<!--
id: services
title: What code may touch: #uses and super uses
category: language
summary: The compiler knows which functions reach files, the network and so on; #uses limits them.
tags: uses; services; effects; capabilities; sandbox; E0601; Pod.toml
-->
# Services

```super
use std.sys.fs.{fs_read_str}

#uses(files)
load(path: str) : str! => fs_read_str(path)

#uses()
double(x: i64) : i64 => x * 2

main() { print(double(4)) }      // 8
```

- The services are `files`, `net`, `env`, `process`, `clock`, `random`, `console`, `screen` and
  `native` (C libraries, raw memory, `host.…` outside of the library).
- `#uses(…)` is a limit for a function and all that it calls. More is E0601, with the calls that
  lead there. `#uses()` allows nothing.
- `super uses [PATH]` prints what each function uses. Nothing has to be declared for it.
- A dependency in `Pod.toml` may use nothing without `uses`:
  `geo = { path = "../geo", uses = ["files"] }`. `super add` writes the list.
<!--
id: memory-limits
title: Memory: sizes, #memory and std.diag.memory
category: memory
summary: How many bytes a call may have in use at once, and how to measure it.
tags: memory; limit; peak; bytes; allocation
-->
# Memory limits

```super
use std.diag.memory.{measure}

#memory(16 * len(xs) + 256)
doubled(xs: [i64]) : [i64] => xs.map(it * 2)

main() {
    print(doubled([1, 2, 3]))                                       // [2, 4, 6]
    print(measure(|| { doubled((0..1000).map(it)) }).peak > 8000)   // true
}
```

- `#memory(limit)` counts what a call has in use at once, above what was there when it began. More
  ends the program with a panic. The limit may use the parameters.
- Native code compares the bytes, so test limits with `super test --native`. The VM stops a call at
  128 times the limit.
- `measure(|| { … })` gives `peak` and more without a limit.
- `docs/MEMORY_MODEL.md` has the size of every kind of value.
<!--
id: http-routes
title: HTTP servers and JSON APIs
category: backend
summary: Routes as attributes, typed JSON bodies, tests without a socket, HTTPS, several processes.
tags: http; https; tls; json; route; api; server
-->
# HTTP servers

```super
use std.net.http

+NewTask = { title: str, done: bool = false }

#get("/health")
health(_req: Request) : Response => ok({ok: true})

#post("/tasks")
create(req: Request) : Response! {
    task = req.json(NewTask) or err { return bad_request({error: err}) }
    created({title: task.title, done: task.done})
}

main() {
    http.serve("127.0.0.1:3000") or err { panic err }
}

test "a task is created" {
    res = http.simulate_post("/tasks", {title: "Buy tea"})
    assert_eq(res.status, 201)
}
```

- `#get #post #put #patch #delete #head #options #any` declare routes. `:id` in a path is read with
  `req.param("id")`, `*rest` takes the remainder.
- `req.json(T)` checks the body against the struct and names the field that is wrong.
- `App.new()`, `#routes { … }`, middleware and `app.serve_with(address, config)` give full control:
  `ServeConfig.defaults()`, then `@config.tls("cert.pem", "key.pem").workers(4)`; 0 workers means
  one process per core. Workers share no memory. New certificate files are used without a restart.
- One event loop serves all connections of a process, under `super run` and in native programs, so
  slow and idle clients delay nobody.
- `takeover(|conn| { … })` as the response hands over the connection, for server-sent events,
  streams and WebSocket.
<!--
id: ecs-state
title: Entities, components and state
category: game
summary: std.game.ecs stores components in columns; component loops visit entities that have all of them; state belongs to the module.
tags: ecs; state; game; hot-reload
-->
# Entities and components

```super
use std.game.ecs.{World}

+Pos = { x: f64, y: f64 }
+Vel = { vx: f64, vy: f64 }

state world = World.new()

update(dt: f64) {
    for @(pos: Pos), (vel: Vel) in world {
        pos.x += vel.vx * dt
        pos.y += vel.vy * dt
    }
}

test "a ship moves" {
    ship = @world.spawn()
    @world.add(ship, "Pos", Pos{x: 0.0, y: 0.0})
    @world.add(ship, "Vel", Vel{vx: 10.0, vy: 0.0})
    update(0.5)
    assert_eq(world.get(ship, "Pos").x, 5.0)
}
```

`state` holds values that functions of the module may change with `name = …`. Every `test` starts
with fresh state. `std.game.ecs` is a sparse-set ECS.

# Hot reload

`super run --watch main.sr` compiles the program again when a source file changes, and swaps the new code in while it runs. An embedding program does the same with `Engine::reload_module` or `super_reload_module`.

- The next call of a function runs its new version. A function that is running finishes with the old code, so put the body of an endless loop into a function.
- `main` that has ended runs again.
- `state` keeps its value, by module and name. Struct fields that are gone are dropped and new ones get their first value or their default. What does not fit starts again, and is reported.
- Other module bindings are computed again.
- Source with errors changes nothing: the old code goes on.
<!--
id: metaprogramming
title: Compile-time metaprogramming
category: meta
summary: Code that runs while compiling: constants, tables, conditions, loops, functions that build code.
tags: comptime; macro; quote; splice; reflection
-->
# Compile time

```super
#LIMIT = 8
#SQUARES = #for i in 0..#LIMIT { i * i }

power(base: _, n: i64) {
    if n == 0 { return '{ 1 } }
    rest = power(base, n - 1)
    '{ ${base} * ${rest} }
}

square(n: i64) : i64 => #SQUARES[n]
cube(x: i64) : i64 => #power('{ x }, 3)

+Point = { x: i64, y: i64 }

describe(p: Point) {
    #for field in Point.fields { print("{field} = {p.(#field)}") }
}

wide() : bool {
    #if Point.size > 8 { true } else { false }
}

main() {
    print("{square(5)} {cube(3)} {wide()}")     // 25 27 true
    describe(Point{x: 1, y: 2})                 // x = 1, y = 2
}
```

- `#NAME = …`, `#{ … }`, `#if`, `#for` and `#name(…)` run while compiling, with the rules of
  ordinary code. Input, output, `state` and tasks are not available there (E0501).
- `'{ … }` is code as a value, `${ … }` puts code in. Variables of a quote never clash with yours.
- `T.fields`, `T.field_types`, `T.variants`, `T.name`, `T.size`, `T.align` describe a type.
- `#unroll(N)` repeats the body of a loop N times per round, with the same results; `#simd` checks that the steps of a loop
  do not depend on each other; `#assert_size(T, n)` checks a layout.
<!--
id: pods
title: Pods, manifests, reproducibility
category: toolchain
summary: Pod.toml lib/bin/macro packages with lockfiles and dependency fetch.
tags: pod; package; lock; dependency; target; wasm; archive
-->
# Pods

```toml
[pod]
name = "my_api"
version = "0.1.0"
kind = "bin"

[build]
backend = "c23"
mode = "aot"
# targets = ["native", "wasm32-wasi"]
```

- `super new` / `super init` scaffold Pods.
- `Pod.lock` pins dependencies; `super fetch` / `super vendor`.
- `[build] target` / `targets` and `[target.<triple>]` select compile destinations (`super targets`).
- `.pod` archives are tar+zstd (`super pod pack` / `extract` / `verify`); `Pod.lock` records `content_hash`.
- Vendor SaaS clients live under `pods/` as first-party lib Pods (openai, neon, …), not in stdlib.
<!--
id: generics
title: Generic types and functions, traits
category: language
summary: Types and functions with type parameters and bounds, list and map types, traits with methods, types and constants of their own and with parameters, traits for types of other files.
tags: generic; generics; type-parameter; bound; trait; default-method; associated-type; associated-constant; extend; Stack; list-type; map-type; monomorphization
-->
# Generics and traits

```super
Shape = trait {
    area(self) : f64
    describe(self) : str => "covers {self.area()}"
}

Square: Shape = {
    side: f64
    area(self) : f64 => self.side * self.side
}

Stack[T] = {
    -items: [T] = []
    push(@self, item: T) { @self.items.push(item) }
    pop(@self) : T? => @self.items.pop()
}

Tree[T] = {
    Empty
    Node(left: Tree[T], value: T, right: Tree[T])
}

largest[T: Ord](items: [T]) : T? {
    if len(items) == 0 { return none }
    best = items[0]
    for items { if it > best { best = it } }
    best
}

filled[T](items: [T]) : Stack[T] => .{items}

main() {
    names = Stack[str]{}
    @names.push("Amina")
    print(@names.pop() or "nobody")             // Amina
    print(largest([3, 9]) or 0)                 // 9
    numbers = filled([1, 2])                    // a Stack[i64]
    print(@numbers.pop() or 0)                  // 2
    tree: Tree[i64] = Tree.Node(Tree.Empty, 7, Tree.Empty)
    print(tree.value or 0)                      // 7
    ages: {str: i64} = {Omar: 41}
    print(ages["Omar"] or 0)                    // 41
    print(Square{side: 2.0}.describe())         // covers 4
}
```

- `T: Ord + Display` asks for traits. A body may do with a `T` only what its bounds allow (`<` needs `Ord`,
  `+` and `sum()` need `Add`; `==` and text need none), and is checked where it is declared.
- A call finds the types from its arguments, or from the type declared where the result goes. Where
  neither says them (E0203), write them: `filled[i64]([])`.
- `Stack[i64]` and `Stack[str]` are different types. A bare `Stack` is an error (E0203), except before
  a case or in a pattern where the type is known: `Tree.Empty`, `Tree.Node { left, value, right }`.
- `[T]` is a list, `{str: T}` a map. Keys of other types: `Dict[K, V]` of `std.core.collections`.
- A trait method with a body is what a type gets that does not write its own.
- `Container[T] = trait { … }` and `Stack[T]: Container[T] = { … }` give a trait parameters.
- A trait may ask for a type and a constant, and a type may get a trait later, in any file:

```super
Container = trait {
    Item: type                  // `Item: type + Ord` for a bound, `Item: type = i64` for a default
    LIMIT: i64 = 100
    at(self, i: i64) : Item
}

Names = { items: [str] }

Names: Container = extend {     // or in the header of the type: `Names: Container = { … }`
    Item: type = str
    at(self, i: i64) : str => self.items[i]
}

first[C: Container](of: C) : C.Item => of.at(0)
show(c: Container[str]) : str => c.at(0)

main() {
    names = Names{items: ["Amina"]}
    print("{first(names)} {show(names)} {Names.LIMIT}")     // Amina Amina 100
}
```

- Inside the type or trait write `Item` and `self.LIMIT`, elsewhere `Names.Item`, `C.Item`, `C.LIMIT`.
- An extension adds methods, types and constants, no fields; it has no `+`, and structs and sum types can have one.
<!--
id: backends
title: VM, JIT, and C23 AOT backends
category: runtime
summary: Default c23/aot native builds; bytecode VM with a JIT for hot numeric code.
tags: c23; aot; vm; jit; wasm; cross; performance; stage1
-->
# Execution backends

- Default: `super build` → C23 AOT → native binary under `target/<profile>/`.
- `--mode bytecode` → portable `.superb` module.
- `super run` / `super test` use the VM. It compiles hot functions and loops over integers, floats,
  `bool` and dense arrays to machine code (x86-64 and AArch64 on Linux, macOS and FreeBSD, x86-64 on Windows); the rest is
  interpreted, with the same results and errors. `SUPER_JIT=off` turns that off,
  `SUPER_JIT_THRESHOLD=0` compiles at first use, `super disasm --jit FILE` shows the code.
- `super run --jit FILE` is different: it runs a cached C23 build of the program.
- Native servers work in one arena per request and one per connection, each released as a whole.
- Cross / wasm: `--target <TRIPLE>` or `[build] target` / `targets = […]` (see `super targets`).
  Host stays at `target/<profile>/`; others nest under `target/<triple>/<profile>/` (`.wasm` for WebAssembly).
  `wasm32-unknown-unknown` needs no WASI: the module asks its host for `super.write`, `super.now` and
  `super.exit` at most, and has no files, sockets, arguments or environment.
  Drivers: `zig cc -target …` preferred, else `clang --target=…`. `[target.<triple>]` overrides `cc` / link flags.

Profiles: `dev`, `test`, `release`, `size`, `fast`. Release strips tests and enables fat LTO / `-O3`.

How fast the programs are: see feature `stage1-benchmarks`.
<!--
id: stage1-benchmarks
title: Stage-1 suite standings (Protocol 2.1.0)
category: performance
summary: Zig leads with 84.3; native Super is fifth with 65.2; twenty programs in eleven languages; LAW-BENCH-001.
tags: stage1; benchmark; aot; jit; loc; law-bench; docs
-->
# Stage-1 verified standings

Twenty programs under `benchmarks/`, each in Super and ten other languages, each tuned for its language. **LAW-BENCH-001**: the Super programs neither `use host` nor call host functions. Protocol **2.1.0**: 2 warm-ups that do not count, 30 timed runs in turns, median.

| Entry | Score | Speed | Memory | Cycle | Lines score | Code lines |
|---|---:|---:|---:|---:|---:|---:|
| Zig | **84.34** | **100** | **100** | 0.16 | 43.19 | 3598 |
| C | 72.45 | 93.44 | 58.43 | 2.28 | 52.29 | 2972 |
| Nim | 67.97 | 88.94 | 49.38 | 0.55 | 49.76 | 3123 |
| Rust | 67.44 | 92.2 | 45.85 | 0.24 | 40.84 | 3805 |
| Super, native (`super_aot`) | 65.23 | 75.04 | 56.78 | 0.24 | 59.93 | 2593 |
| Super, `super run --jit` (`super_jit`) | 48.23 | 37.76 | 8.57 | **100** | 59.93 | 2593 |
| Lua | 40.69 | 24.44 | 14.49 | 61.94 | 61.01 | 2547 |
| Bun | 30.45 | 12.56 | 2.24 | 30.13 | 68.55 | 2267 |
| Python | 28.03 | 2.69 | 5.11 | 6.67 | **100** | 1554 |
| Julia | 23.74 | 9.12 | 0.24 | 1.2 | 49.13 | 3163 |
| Kotlin | 21.95 | 4.36 | 1.7 | 0.12 | 47.77 | 3253 |

Speed 40 %, memory 25 %, reliability 15 % (all 100), compile and run once 10 %, lines 10 %. `super_jit` is `super run --jit`, a cached C23 build. Measured on 2026-12-31 on one machine. Details: `docs/REPORT.md`, `docs/stage1_speed_walls.md`, `SPECIFICATION.md` §11.
<!--
id: ffi-interop
title: Host FFI & C/C++/Rust interop
category: interop
summary: Bind host functions into Super; embed Super in C/C++/Rust hosts.
tags: ffi; c; cpp; rust; embed
-->
# FFI

From Super, call host-registered functions as `host.name(...)`.

Embed Super:
- C: `super.h` — `super_engine_new`, `super_bind_fn`, `super_load_file`, `super_call_sig`
- C++: `super.hpp` — `super::Engine` with lambda bindings
- Rust: `super_ffi::{Engine, Value}` (never `use super::` — `super` is a Rust keyword)

See `examples/interop_c`, `interop_cpp`, `interop_rust`.
<!--
id: option-pipeline
title: Reductions over arrays and ranges
category: stdlib
summary: sum, mean, min, max, any, all, variance and reduce as methods; chains run as one loop.
tags: map; keep; sum; mean; Iterable; AssociativeReducer; pipeline; simd
-->
# Reductions

```super
use std.core.reduce.{MaxReducer, reduce_with}

main() {
    scores = [10, 25, 40]
    print(scores.keep(it >= 25).map(it * 2).sum())      // 130
    print(scores.mean())                                // 25
    print((1..6).product())                             // 120
    print(scores.any(it < 0))                           // false
    print(reduce_with(scores, MaxReducer.identity()))   // 40
}
```

`keep` and `map` followed by a reduction become a single loop without arrays in between. Own
reductions implement `AssociativeReducer` (`identity`, `accumulate`, `merge`, `finalize`) and run with
`reduce_with(xs, seed)`; `xs.reduce(0, acc + it)` needs no type. `median`
and `quantile` are in `std.math.stats`.
<!--
id: visibility
title: +/− visibility rules
category: modules
summary: Top-level private by default; + exports; struct members public by default; - private.
tags: visibility; export; private; module
-->
# Visibility

- Module items: private unless prefixed with `+`.
- Inside `+Struct`: fields/methods public by default; `-` keeps file-private (visible to `test` blocks).
- Leading `+` on a struct member is redundant.
<!--
id: string-interp
title: String interpolation
category: syntax
summary: "Hello {name}" interpolation in string literals.
tags: string; interpolation; format
-->
# Interpolation

```super
main() {
    user = {name: "Amina", balance: 12.5}
    print("{user.name} has {user.balance}")     // Amina has 12.5
    print("{user.name.len()} \{braces\}")       // 5 {braces}
}
```

Any expression may stand in the braces. A quote inside them is written `\"`.
<!--
id: concurrency
title: Tasks and channels
category: runtime
summary: scope, spawn, await, chan, shared and select; tasks run on threads and wait without holding a core.
tags: async; await; spawn; scope; select; channel; shared
-->
# Tasks

```super
main() {
    jobs = chan[i64](16)
    done = shared 0
    scope {
        for _ in 0..4 {
            spawn {
                for job in jobs { @done += job }
            }
        }
        for n in 1..101 { jobs.send(n) }
        jobs.close()
    }
    print(done.load())      // 5050
}
```

- `spawn { … }` gives a `task[T]`; `await` waits for its value. `scope` waits for everything started
  in it.
- Tasks run on a pool of threads. One that waits for a channel, a timer or a socket makes room for
  another, so waiting tasks are cheap.
- A task works on copies of the locals it uses. Send results through `await`, a channel or a
  `shared` value.
- `select { ch.recv() => …  after 1.s => … }` takes the first thing that happens.
- `ch.recv()` is a `T?`: `none` once the channel is closed and empty.
<!--
id: diagnostics
title: Diagnostic codes & check
category: toolchain
summary: Codes of errors and warnings, and how to get them.
tags: check; lsp; error; diagnostic
-->
# Diagnostics

`super check FILE` finds errors without running the program; editors get the same ones from `super lsp`.

| Code | Meaning |
|---|---|
| E0001 | syntax |
| E0101, E0103 | unknown name, unknown field |
| E0201 | types do not fit |
| E0202 | a `T?` or `T!` is used as a `T` |
| E0203 | a type does not provide a trait it names |
| E0205, E0206 | ambiguous call, function declared twice |
| E0301 | `@` is missing |
| E0303, E0304, E0305 | unused variable, parameter, import (warnings) |
| E0306 | a change to a captured copy would be lost |
| E0307 | the error of a call is ignored (warning); handle it with `or`, or write `_ = …` |
| E0308 | a list of small numbers is converted before and after a call (warning); declare the type of the `@` parameter |
| E0309 | `or` after a value that is never missing; two conditions are joined with `\|\|` |
| E0401 | the place of a `state` is returned |
| E0501 | this cannot run while compiling |
| E0502, E0503 | a law is false, a law could not be established |
| E0601 | a function or a dependency uses more than it may |
<!--
id: mcp-server
title: Embedded MCP server
category: toolchain
summary: super mcp exposes language features, examples, algorithms, and stdlib to coding agents.
tags: mcp; agent; docs; cli
-->
# MCP

```bash
super mcp
```

stdio MCP (JSON-RPC 2.0, newline-delimited). Tools: `super_overview`, `super_search`, `super_get_feature`, `super_list_stdlib`, `super_get_algorithm`, `super_get_example`, and more. Shim binary: `super-mcp`.
<!--
id: stdlib-layout
title: Layout of the standard library
category: stdlib
summary: Modules in 17 layers; SDKs of vendors are Pods.
tags: stdlib; layers; pods; data; math
-->
# Stdlib layout

Layers: core, fmt, sys, datetime, io, net, db, sec, math, data, game, cli, ai, tui, gui, html, diag.

Notable placements:
- Raw polling: `std.sys.epoll`, `std.sys.io_uring`
- App readiness: `std.io.poll`
- Windowing: `std.gui.window`
- Game netcode: `std.game.netcode`
- Columnar analytics: `std.data.frame`, `std.data.plan`, `std.fmt.xlsx`
- Scientific math: `std.math.linalg`, `std.math.ad`, `std.math.special`
- Exact numbers and colors: `std.math.bigint`, `std.math.rational`, `std.math.color`
- Text formats: `std.fmt.markdown`, `std.fmt.diff`, `std.fmt.semver`, `std.fmt.cbor`, `std.fmt.snappy`, `std.fmt.zstd`
- Regular expressions: `std.core.regex` with `(?<name>…)`, `captures`, `captures_all`, `replace_with`, `replace_template`
- Search and summaries: `std.core.fuzzy`, `std.core.trie`, `std.core.graph`, `std.core.cache`, `std.core.sketch`
- Groups of tasks (all, race, time limit, a few at a time, stop): `std.core.tasks`
- Directories: `std.io.walk`, `std.io.watch`
- Time zone of this system: `std.datetime.local`
- Rate limits and JSON-RPC 2.0: `std.net.ratelimit`, `std.net.jsonrpc`
- Hash trees with proofs: `std.sec.merkle`
- Tests without a disk or a clock, checked designs, traces: `std.diag.sim`, `std.diag.model`, `std.diag.trace`
- Vendor AI/DB: `pods/openai`, `pods/neon`, …
<!--
id: contracts
title: Contracts: #requires and #ensures
category: verification
summary: What a function expects is checked at every call; what it promises is a law that `super verify` proves or tests.
tags: requires; ensures; never_panics; contract; law; verify; proof; result; old
-->
# Contracts

```super
#requires(low <= high)
#ensures(result >= low && result <= high)
+limit(x: i64, low: i64, high: i64) : i64 {
    if x < low { return low }
    if x > high { return high }
    x
}

main() { print(limit(15, 0, 10)) }      // 10
```

- `#requires(cond)`: checked at every call, in every engine and profile. A broken one panics.
- `#ensures(cond)`: the law `limit.contract` (`Type.method.contract` for methods). `super verify`
  reports it; the running program does not compute it.
- `result` is the returned value. For an `@` parameter `x`, `x` is the value after the call and
  `old_x` the one before it.
- A caller that can break a requirement gets its own laws falsified, because a panic is a failure.
- A parameter without a type stands for an array of `i64`, as in every law.
- `#never_panics` before a function: every call that meets the requirements returns. Its law has to
  be `proved`, `checked` or `bounded`.
<!--
id: loop-proofs
title: Loops in proofs: #invariant and #decreases
category: verification
summary: What a loop says about its rounds lets `super verify` prove a law for any number of them.
tags: invariant; decreases; loop; induction; law; proof; verify
-->
# Loops in proofs

```super
square(n: i64) : i64 {
    sum = 0
    odd = 1
    for i in 0..n {
        #invariant(sum == i * i && odd == 2 * i + 1)
        sum += odd
        odd += 2
    }
    sum
}

#law("the first n odd numbers add up to n * n")
odd_numbers_make_squares(n: i64) {
    ensure n >= 0 else { return }
    #assert(square(n) == n * n)
}

main() { print(square(5)) }      // 25
```

- `#invariant(cond)`: a statement in the body of a loop; `cond` holds whenever a round gets there.
  It is shown for the first round, and for each next one from the one before.
- After the loop only the claims are known of what the loop changes, so say something about each
  such variable that matters.
- `#decreases(n)`: a number that is at least 0 and becomes less in every round. A `while` or
  `loop` needs it; a `for` over a range ends by itself.
- A wrong claim is `falsified`, a weak one leaves the law `bounded` or `tested`. Neither can make
  a false law pass.
- Programs do without them: they are type-checked and dropped.
<!--
id: multiple-dispatch
title: Static & sum-tag multiple dispatch
category: language
summary: FuncFamily overloads, trait-constrained params, #symmetric mirrors, and when (a, b) dispatch tables.
tags: dispatch; symmetric; when; overload; FuncFamily; tuple-when; physics2d
-->
# Multiple dispatch

```super
#symmetric
mix(a: i64, b: f64) : f64 => a.to_float() + b

mix(a: i64, b: i64) : i64 => a * 10 + b

Shape = {
    Circle
    Box
}

contact(a: Shape, b: Shape) : str {
    when (a, b) {
        (Shape.Circle, Shape.Circle) => "round"
        (Shape.Box, Shape.Box) => "flat"
        else => "mixed"
    }
}

main() {
    print("{mix(1, 2)} {mix(1, 0.5)} {mix(0.5, 1)}")    // 12 1.5 1.5
    print(contact(Shape.Box, Shape.Circle))             // mixed
}
```

- Overloads differ by arity, types, trait bounds, or `@`.
- Specificity: Concrete > Variant > Trait > `_`; `E0205` on ambiguity, `E0206` on duplicates.
- `when (a, b)` with `_` or trait subjects takes types and traits as patterns: `(Circle, Shape) => …`; it needs an `else`.
- `#symmetric f(a: T1, b: T2)` synthesizes `f(b, a) => f(a, b)`.
- `when (a, b)` also dispatches on plain integer tags, not only sum variants. Stdlib example
  (`std.game.physics2d`): `when (a.shape, b.shape) { (0, 0) => { return p2_circle_circle(a, b) } … (1, 0) => { return p2_flip(p2_circle_box(b, a)) } … }`
  keeps the mixed pair symmetric with one mirrored arm and a negated normal.
- `super run` and native programs choose the same overload.
  `std.math.linalg` still uses tuple `when` for `LinOp` kind matrices (dense/diag/CSR) because that
  dispatch is on runtime tags, not static types.
- Ambiguous Dyn UFCS (same short name on ≥2 type owners, e.g. `Cell.text` vs `StringBuilder.text`)
  does not silently pick an arbitrary owner; prefer a typed receiver, as in `show(c: Cell) => c.text()`.
  Heavy coverage: `tests/dispatch_family.sr`.
<!--
id: stdlib-performance-patterns
title: Stdlib performance patterns
category: stdlib
summary: General-purpose hot-path idioms used across std: preallocation, in-place @ helpers, #simd inner loops, spatial hash, prefilters, popcount/ctz.
tags: performance; simd; preallocation; spatial-hash; popcount; prefilter; restrict
-->
# Stdlib performance patterns

Patterns already used in `stdlib/` (none are benchmark-specific):

- **Preallocate**: `out = [0; n]` then `out[i] = v` instead of `arr_push` growth (`sec.sha2` `sha2_pad`; `ai.tensor` `tn_matmul`).
- **In-place `@` helpers**: `sha2_schedule_into(padded, at, @w)` and `sha2_block_into(@hv, w)` reuse one schedule buffer across blocks.
- **Loop order + hoisted strides**: `tn_matmul` runs i-k-j with the inner row streamed under `#simd`; per-element sums keep k-ascending order, so results are bit-identical to the naive form.
- **Spatial hash broadphase**: `game.physics2d` `p2_solve_grid` hashes padded AABBs into a uniform grid and visits candidate pairs in the same (i, j) order as the O(n^2) sweep (`p2_step_brute` is the reference).
- **No-allocation fast paths**: `net.http` `http_ieq` compares bytes in place, `canonical_header` returns its input when already canonical, `req_header` stops at the first hit, `pattern_capture` allocates a result only when it returns one.
- **Prefilters**: `core.regex` records the required first literal (`Regex.first`) so scanners reject most offsets with one comparison.
- **Word tricks**: `core.bitset` uses `bs_popcount32`, `bs_ctz32` (`v & -v`, popcount of the bits below) and `bs_msb32` to skip empty words and peel set bits.
<!--
id: scientific-math
title: Scientific computing (std.math)
category: stdlib
summary: Algebra traits, special functions, AD, optimization, ODE/quadrature, FFT, stats, and structured linalg.
tags: math; ad; linalg; fft; optimize
-->
# std.math

Import surfaces: `algebra`, `special`, `ad`, `optimize`, `integrate`, `interp`, `poly`, `linalg`, `fft`, `stats`, `rand`, `geom`.

```super
use std.math.ad.{dual_var}
use std.math.special.{gamma}

main() {
    x = dual_var(3.0)
    y = x.mul(x)
    print("{y.v} {y.d}")        // 9 6
    print(gamma(5.0).round())   // 24
}
```
<!--
id: polars-data-pipeline
title: Data frames (std.data)
category: stdlib
summary: LazyFrame/Frame/Expr, joins/group_by/windows, query optimizer, CSV/JSON/xlsx I/O via std.fmt.*
tags: data; dataframe; polars; csv; xlsx; lazy; window
-->
# std.data

```super
use std.data.frame.{agg_sum}
use std.data.plan

main() {
    csv = "region,amount\nEU,10\nUS,5\nEU,7\nUS,-2\n"
    plan = lazy_csv(csv, true).where("amount > 0").group_by(["region"], [agg_sum("amount", "total")])
    totals = plan.collect() or err { return print(err) }
    print(totals.get_int("total").vals)     // [17, 5]
}
```

`scan_csv(path)` of `std.data.io` starts a plan from a file, `read_csv(path)` reads a `Frame`.

Layers: `column` → `expr` → `frame` → `plan` (lazy + `collect_streaming`) → `io` (csv/json/xlsx/…).
Windows: `.over(partition_by, order_by)` · `join_asof` · `group_by_dynamic`.

Hot paths: typed column cmp filters use `sys_arr_truncate` after dense scans; streaming
`collect_streaming` skips empty post-filter batches so partial `group_by` frames keep a stable schema
under `fr_concat`. Cells of a known type give their text with `.text()`.
