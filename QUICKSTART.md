# Super 0.1.0 in 60 Minutes

> A short, practical introduction. The full book is [`BOOK.md`](https://github.com/theHamdiz/super-lang/blob/main/BOOK.md) ([PDF](https://thehamdiz.github.io/super-lang/downloads/SUPER_BOOK.pdf)); the exact rules are in [`SPECIFICATION.md`](https://github.com/theHamdiz/super-lang/blob/main/SPECIFICATION.md), cited here as “SPEC §…”.

Install the toolchain. It goes into `~/.super`:

```bash
sh -c 'f=$(mktemp) && trap "rm -f -- \"$f\"" 0 && curl --proto =https -fL https://thehamdiz.github.io/super-lang/install.sh -o "$f" && sh "$f" "$@"' sh
# or from a checkout: ./scripts/install.sh
```

Then try a few programs from a checkout of the repository:

```bash
super run examples/doc_hello/hello.sr
super test examples/00_hello_api
super run examples/32_notes_api/
```

You should know how to program in some language. Parts I and II teach Super itself and take most of the hour. Part III shows how larger programs are put together, Part IV is a map of the examples and benchmarks, and Part V covers the tools.

# Part I — First steps

## 1. What Super is

Super is a compiled language with static types for services, command-line tools, games and data processing. Source files end in `.sr`.

What you will notice first:

- **Little to type.** No `fn`, `let` or semicolons. Types are inferred inside functions; you write them where they help.
- **No memory management.** There is no garbage collector, and nothing to free. The compiler decides where each value is released (§3).
- **Values.** Arrays, maps and structs behave like numbers: a copy is a copy. Nobody can change your value behind your back.
- **Visible changes.** A function that changes something of its caller takes it with `@`, and the call shows the `@` too.
- **No hidden absence.** A value that may be missing has type `T?`, one that may be an error `T!`. You cannot use either without dealing with that.
- **Tests, HTTP routes, tasks and compile-time code** are part of the language.

What it does not have: classes and inheritance, exceptions, null references, lifetimes to write, or an `unsafe` mode.

## 2. How a program runs

The same source can run in two ways:

| Command | What happens | Use it for |
|---|---|---|
| `super run app.sr` | A bytecode VM starts at once. It compiles hot functions and loops over numbers to machine code while they run | development, scripts, tests |
| `super build --release app.sr` | Super writes C23 and calls your C compiler. You get a native executable | shipping |

Both give the same results; the test suite compares them. The JIT of the VM covers integers, floats, `bool` and dense arrays of numbers on x86-64 and ARM64 with Linux, macOS and FreeBSD, and on x86-64 Windows (SPEC §6.3). Everything else is interpreted.

`super build` needs a C compiler (`cc`, or the one you name): GCC 13 or later, or Clang 18 or later, which includes the one of Xcode 16.3. `super run` and `super test` do not.

## 3. Memory in two minutes

Every variable, field, array element and map entry owns the value it holds.

```super
test "a copy is a copy" {
    a = [1, 2, 3]
    b = a
    b[0] = 9
    assert_eq(a, [1, 2, 3])
    assert_eq(b, [9, 2, 3])
}
```

The compiler turns that rule into cheap code:

- When a variable is used for the last time, its value *moves* to the new owner. Nothing is copied.
- When there really are two owners, as with `a` and `b` above, they share the memory until one of them writes. The writer then gets its own copy.
- When a variable is overwritten or its block ends, the memory is returned at once. There is no collector that runs later.

So you can return arrays, store slices, send structs to other tasks and keep closures without thinking about who frees what. Values cannot contain themselves, so nothing leaks through a cycle. [`docs/MEMORY_MODEL.md`](https://github.com/theHamdiz/super-lang/blob/main/docs/MEMORY_MODEL.md) has the details.

## 4. Your first module

Every `.sr` file is a module. Save this as `hello.sr`:

```super
/// Greets somebody by name.
+greet(name: str) => "Hello, {name}!"

suffix = "Welcome to Super."

+main() {
    message = greet("Amina")
    print("{message} {suffix}")
}

test "a greeting contains the name" {
    assert_eq(greet("Amina"), "Hello, Amina!")
}
```

`+` exports a declaration: other files may use `greet`. `suffix` is private to this file. `///` starts a documentation comment.

```bash
super check hello.sr    # find errors without running
super test hello.sr     # run the test blocks
super run hello.sr      # Hello, Amina! Welcome to Super.
```

Errors carry a code, the exact place and usually the correction. E0101 is an unknown name, E0201 a type mismatch, E0202 a `T?` or `T!` used without handling it, E0301 a missing `@`. Unused variables, parameters and imports get a warning; a leading `_` says that you mean it.

# Part II — The language

## 5. Bindings, literals, and operators

A name followed by `=` creates a variable. Its type is that of the value, or the one you write:

```super
+MAX_CLIENTS = 65_536        // exported constant

+main() {
    host = "127.0.0.1"
    port: u16 = 8080
    flags = 0xff_00 | 0b1010
    ratio = 1.5e2
    print("{host}:{port} {flags} {ratio} {MAX_CLIENTS}")   // 127.0.0.1:8080 65290 150 65536
}
```

- Integers are `i64` unless you say otherwise, and wrap on overflow. Floats are `f64`. There are also `i8`…`i32`, `u8`…`u64`, `i128`, `f32`, `bool` and `str`. The width of an integer decides its space in a struct and its type in C; arithmetic is 64-bit and signed for all of them. `std.core.wide` has `U64`, `U128` and `I128` for larger numbers.
- Assigning again (`port = 9090`) changes the variable. The new value must have the same type.
- `a, b = b, a` evaluates the right side first, so it swaps.
- Text in `"…"` may contain any expression in braces. Escapes are `\n \r \t \0 \\ \" \' \{ \}`, `\xNN` and `\u{1F600}`. In a raw string, `r"C:\Users\me"` or `r#"say "hi""#`, nothing is special.
- `print(x)` writes a line. `print(1.0)` writes `1`.

Operators are the usual ones: `+ - * / %`, comparisons, `&& || !`, and `& | ^ ~ << >>` on bits. As in C, `==` binds more tightly than `&`: write `(n & 1) == 1`. Conditions must be `bool`; numbers and text have no truth value. `+` joins two texts or two arrays, but never text and a number: write `"{n}"`.

A line that starts with `(` or `[` begins a new statement. To continue an expression on the next line, end the first line with the operator, or start the next with `.method`.

A condition may follow a statement:

```super
clamp_nonnegative(x: i64) : i64 {
    return 0 if x < 0
    x
}

test "no negative numbers" {
    assert_eq(clamp_nonnegative(-3), 0)
    assert_eq(clamp_nonnegative(8), 8)
}
```

The last expression of a function is its result.

## 6. Arrays, maps, records, and slices

```super
test "arrays" {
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
    assert_eq(primes.find(|p| => p > 3) or 0, 5)
}
```

Arrays count from zero, and every index is checked. These methods need no import: `is_empty first last contains index_of binary_search find position count min_by max_by join take skip take_while skip_while partition sorted sorted_by reversed unique zip chunks windows flat flat_map`, and with `@`: `push pop extend insert remove truncate clear swap reverse sort sort_by`. Pipelines are in §10.

A **map** has keys that are text. A key that is a plain word needs no quotes, and `[expr]` computes one:

```super
test "maps" {
    extra = "x-id"
    headers = {accept: "json", "content-type": "text/plain", [extra]: "7"}
    headers["host"] = "example.org"
    assert_eq(headers["x-id"], "7")
    assert_eq(headers.accept, "json")
    assert_eq(headers.has("cookie"), false)
    @headers.remove("host")
    assert_eq(len(headers), 3)

    seen = {}
    for "banana" { seen[it] = (seen[it] or 0) + 1 }
    assert_eq(seen, {a: 3, b: 1, n: 2})
}
```

Reading a key that is not there gives `none`.

With plain names as keys, braces make a **record**: a small unnamed struct. `{host, port}` is short for `{host: host, port: port}`. A record keeps the fields it was written with; use `m["key"] = value` for keys that come later.

```super
connect() : _ {
    host, port = "localhost", 5432
    {host, port, timeout: 30}
}

test "records" {
    config = connect()
    assert_eq("{config.host}:{config.port}", "localhost:5432")
}
```

A slice is a value like any other. You can return it, store it or send it, and later changes of the original do not reach it.

## 7. Structs, sum types, and traits

A struct has typed fields, defaults and methods:

```super
+Account = {
    id: i64
    balance: f64 = 0.0
    -token: str = ""              // private to this file

    deposit(@self, amount: f64) : f64 {
        self.balance += amount
        self.balance
    }

    is_empty(self) : bool => self.balance == 0.0
}

open(id: i64) : Account => .{id}   // the result type says which struct `.{…}` builds

test "accounts" {
    a = Account{id: 1}
    assert_eq(a.is_empty(), true)
    assert_eq(@a.deposit(20.0), 20.0)
    assert_eq(a.balance, 20.0)
    assert_eq(open(2).id, 2)
}
```

`self` reads the value, `@self` may change it. In an exported struct, fields and methods are public; `-` keeps one private to the file and its tests. A field without a default must be given.

A **sum type** is one of several cases, each with its own data. Its cases start with a capital letter:

```super
Payment = {
    Pending
    Settled(amount: f64)
    Rejected(reason: str)

    amount_or(self, fallback: f64) : f64 {
        when self {
            Payment.Settled { amount } => amount
            else => fallback
        }
    }
}

describe(p: Payment) : str {
    when p {
        Payment.Pending => "waiting"
        Payment.Settled { amount } => "paid {amount}"
        Payment.Rejected { reason } => "refused: {reason}"
    }
}

test "payments" {
    p = Payment.Settled(49.95)
    assert_eq(describe(p), "paid 49.95")
    assert_eq(p.amount_or(0.0), 49.95)
    assert_eq(describe(Payment.Pending), "waiting")
    assert_eq("{p}", "Payment.Settled\{amount: 49.95\}")
}
```

A `when` over a sum type must name every case or have an `else`. Add a case later, and the compiler shows you every place that has to decide about it.

A **trait** is a list of methods. A type names its traits after a colon and must provide them all, exactly as declared (E0203 otherwise):

```super
Shape = trait {
    area(self) : f64
}

Square: Shape = {
    side: f64
    area(self) : f64 => self.side * self.side
}

Disc: Shape, Display = {
    r: f64
    area(self) : f64 => 3.0 * self.r * self.r
    display(self) : str => "disc of {self.r}"
}

twice(s: Shape) : f64 => 2.0 * s.area()

test "traits" {
    assert_eq(twice(Square{side: 2.0}), 8.0)
    assert_eq(twice(Disc{r: 1.0}), 6.0)
    assert_eq("{Disc{r: 1.0}}", "disc of 1")
    assert_eq("{Square{side: 2.0}}", "Square\{side: 2\}")
}
```

A method that has a body in the trait is a default: types that do not write their own get it.

A trait can also ask for a type and a constant. And a type that exists already, perhaps in another file, gets a trait with `extend`:

```super
Container = trait {
    Item: type
    LIMIT: i64 = 100
    at(self, i: i64) : Item
}

Names = { items: [str] }

Names: Container = extend {
    Item: type = str
    at(self, i: i64) : str => self.items[i]
}

first[C: Container](of: C) : C.Item => of.at(0)

test "a type and a constant of a type" {
    assert_eq(first(Names{items: ["Amina"]}), "Amina")
    assert_eq(Names.LIMIT, 100)
}
```

A type can also have a **condition**. `where` says which values belong to it, and `it` is the value:

```super
Month = i64 where 1 <= it && it <= 12

next(m: Month) : Month => m == 12 ? 1 : m + 1

test "months" {
    assert_eq(next(12), 1)
    assert_eq(Month.of(13) or 0, 0)       // `of` gives a `Month!`
    december: Month = 12
    assert_eq(december + 1, 13)           // arithmetic gives a plain `i64`
}
```

The condition is checked wherever a plain value becomes a `Month`: in a variable, a field, an argument, a result, and when JSON is decoded, which then gives an error. `m: Month = 13` does not compile. A wrong value that shows only when the program runs is a panic, so use `Month.of(n)` for input. SPEC §3.2 has the rules.

The language itself uses some traits, which need no import. `Display` decides how a value prints, `Eq` what `==` means, `Ord` how values are ordered and sorted, `Add` and its relatives what the operators do, `Iter` lets `for` walk over your type, and `Drop` says what happens when a value's last holder goes away. Files, sockets and database connections use it to close themselves. Without them you get sensible defaults: structs print and compare field by field. SPEC §3.2 has the list.

## 8. Functions, inference, and closures

A body is one expression after `=>`, or a block:

```super
use std.math.core

square(x: f64) => x * x

distance(x1: f64, y1: f64, x2: f64, y2: f64) : f64 {
    dx = x2 - x1
    dy = y2 - y1
    (square(dx) + square(dy)).sqrt()
}

larger(a, b) => a > b ? a : b      // works for all types that have an order

test "functions" {
    assert_eq(distance(0.0, 0.0, 3.0, 4.0), 5.0)
    assert_eq(larger(3, 7), 7)
    assert_eq(larger("pear", "apple"), "pear")
}
```

Leave out a parameter's type, and the function takes anything. The compiler makes a version for the types you call it with. Where a type cannot be known before the program runs, it is written `_`: such a value carries its type with it and is tested when it reaches a place with a declared type.

When a signature has to say that two places have the same type, name the type in brackets. `T: Ord` asks for a trait, `[T]` is a list and `{str: T}` a map. Types take parameters in the same way:

```super
Stack[T] = {
    items: [T] = []
    push(@self, item: T) { @self.items.push(item) }
    pop(@self) : T? => @self.items.pop()
}

largest[T: Ord](items: [T]) : T? {
    if len(items) == 0 { return none }
    best = items[0]
    for items { if it > best { best = it } }
    best
}

test "types as parameters" {
    names = Stack[str]{}
    @names.push("Amina")
    assert_eq(@names.pop(), "Amina")
    assert_eq(largest([3, 9, 4]), 9)
}
```

`@names.push(3)` is an error, and so is `largest` of a type without `Ord`. A function that takes or gives a `Stack[T]` finds `T` from its arguments as well. The compiler makes a version for each type that is used; nothing is looked up while the program runs.

`value.f(x)` calls a method, or else the function `f(value, x)`. Calls therefore chain from left to right, for your own functions too:

```super
use std.math.core.{sqrt}

half(x: f64) => x / 2.0

test "chains" {
    assert_eq(49.0.sqrt().half(), 3.5)
    assert_eq(half(sqrt(49.0)), 3.5)
}
```

Several functions may share a name if their parameters differ. The types of the arguments pick one.

**Closures** are functions without a name: `|x| => x + 1`, `|x| { … }`, `|| { … }`. The name of a function is a value too.

```super
adder(n: i64) : Fn[i64, i64] => |x| => x + n

apply(f: Fn[i64, i64], x: i64) : i64 => f(x)

test "closures" {
    add_five = adder(5)
    assert_eq(add_five(3), 8)
    assert_eq(apply(|x| => x * x, 6), 36)
    assert_eq([1, 2, 3].map(add_five), [6, 7, 8])
}
```

`Fn[i64, i64]` is a function that takes an `i64` and returns one; the last type is the result.

A closure captures *copies* of the variables it mentions, so it can outlive the function that made it. Changing such a copy would have no effect outside, so the compiler refuses it (E0306). Use a `shared` cell (§11) when closures have to add to something together.

## 9. Changing things with `@`

Assigning to your own variables, fields and elements needs no mark. `@` is for calls: it lets a function change something that belongs to the caller.

```super
Player = {
    health: i64 = 100

    hit(@self, damage: i64) {
        self.health -= damage
    }
}

heal_all(@players: _, by: i64) {
    for @players { it.health += by }
}

test "changes" {
    team = [Player{}, Player{health: 40}]
    @team[1].hit(15)
    heal_all(@team, 5)
    assert_eq(team.map(it.health), [105, 30])
}
```

The parameter says `@`, and so does the call. Leaving it out is E0301:

```super
+main() {
    xs = [3, 1, 2]
    xs.sort()      // super check: error[E0301]
    print(xs)
}
```

An `@` lasts for one call. It cannot be stored or returned, so there is never a reference that outlives its target. What a function should keep, it gets as a value.

`for @xs { it += 5 }` and `for @x in xs { x.n += 1 }` change the elements in place.

## 10. Loops and pipelines

`for` walks over a range, an array, the characters of a text or the keys of a map. Inside, `it` is the current element and `index` its position, or you choose a name:

```super
+main() {
    scores = [10, 20, 30]
    for scores { print("{index}: {it}") }
    for @scores { it += 5 }
    for row in 0..2 {
        for col in 0..3 { print("{row},{col}") }
    }

    n = 0
    while n < 10 {
        n += 1
        continue if n % 2 == 1
        break if n > 6
        print(n)                     // 2, 4, 6
    }
    print(scores)                    // [15, 25, 35]
}
```

`0..3` is 0, 1, 2, and as a value it is the list `[0, 1, 2]`. A loop over a map gives its keys in alphabetical order. `loop { … }` repeats until `break` or `return`. The body of `for @xs` changes `it`, not `xs` itself (E0306).

Pipelines turn a collection into another one, or into a single value. In the parentheses you write an expression over `it`, or a function:

```super
test "pipelines" {
    xs = [3, 8, 1, 9, 4]
    assert_eq(xs.keep(it > 2).map(it * 10), [30, 80, 90, 40])
    assert_eq(xs.map(it * it).sum(), 171)
    assert_eq(xs.max(), 9)
    assert_eq(xs.any(it > 8), true)
    assert_eq(xs.reduce(0, acc * 10 + it), 38194)
    assert_eq((1..5).map(it * it).sum(), 30)

    words = ["tea", "cup", "milk"]
    assert_eq(words.group_by(len(it))["3"], ["tea", "cup"])
    assert_eq(words.map(len(it)).max(), 4)
}
```

The steps are `map` and `keep`. `group_by` makes a map from the text of each key to its elements. The ends are `sum`, `product`, `min`, `max`, `mean`, `any`, `all` and `reduce`. The steps before an end run one element at a time and build no arrays in between; `any` and `all` stop as soon as the answer is known.

`it` also works wherever a function of one value is expected: `xs.find(it > 8)`, `users.max_by(it.age)`, `xs.partition(it % 2 == 0)`. It is short for `|it| => it > 8`. `sort_by` compares two elements and takes a function: `@xs.sort_by(|a, b| => a > b)`.

## 11. Parallel loops, tasks, and channels

**`par`** says that the rounds of a loop do not need each other. A native program (`super build`) spreads them over the cores when it knows the types of all values in the function and can show that no two rounds touch the same memory; otherwise, and in `super run`, they run in order. The result is the same. Each round may write to its own element:

```super
cost(n: i64) : i64 {
    (0..n).map(it % 7).sum()
}

test "a parallel loop" {
    out = [0; 64]
    par i in 0..64 { out[i] = cost(i * 100) }
    assert_eq(out[1], cost(100))
}
```

**Tasks** run beside the rest of the program. `spawn` starts one and `await` takes its result. A `scope` ends only when all tasks started in it have ended:

```super
load(name: str) : str => "<{name}>"

test "tasks" {
    scope {
        left = spawn load("left")
        right = spawn load("right")
        assert_eq((await left) + (await right), "<left><right>")
    }
}
```

**Channels** carry values from task to task. The receiver gets a value of its own. A channel has room for a fixed number of values (64 if you write just `chan[i64]`); a sender waits while it is full:

```super
produce(out: chan[i64], n: i64) {
    for 0..n { out.send(it) }
    out.close()
}

test "a channel" {
    numbers = chan[i64](8)
    total = 0
    scope {
        spawn produce(numbers, 100)
        for n in numbers { total += n }     // ends when the channel is closed
    }
    assert_eq(total, 4950)
}
```

`select` waits for whichever comes first and has the value of the arm that runs:

```super
next_event(events: chan[str]) : str {
    select {
        e = events.recv() => e or "closed"
        after 20.ms => "timeout"
    }
}

test "select" {
    events = chan[str](1)
    assert_eq(next_event(events), "timeout")
    events.send("click")
    assert_eq(next_event(events), "click")
}
```

A **`shared`** cell is one of the few things that several tasks and closures reach together. `@cell += n` adds to it atomically, and `cell.load()` reads it:

```super
test "a shared counter" {
    hits = shared 0
    scope {
        for 0..10 { spawn { @hits += 1 } }
    }
    assert_eq(hits.load(), 10)
}
```

Everything else is copied into a task. Prefer sending values over a channel, and use shared cells for counters and flags. Tasks run on a pool of operating system threads that grows when they wait.

## 12. `if`, `when`, and `ensure`

`if` has a value, and so has the short form `a ? b : c`:

```super
label(score: i64) : str => if score > 100 { "high" } else { "normal" }
state_name(active: bool) : str => active ? "on" : "off"

+main() {
    print("{label(120)} {state_name(false)}")     // high off
}
```

`when` takes the first arm that fits. An arm is a value to compare with, a condition over `it`, or a case of a sum type:

```super
speed(ms: i64) : str {
    when ms {
        0 => "instant"
        it < 100 => "fast"
        it < 1000 => "normal"
        else => "slow"
    }
}

test "when" {
    assert_eq([0, 5, 500, 5000].map(speed(it)), ["instant", "fast", "normal", "slow"])
}
```

`ensure` states what has to be true to go on. Its `else` block has to leave the function or the loop, which keeps the normal path free of nesting:

```super
User = {
    name: str
    active: bool = true
}

charge(user: User, cents: i64) : str {
    ensure user.active else { return "inactive" }
    ensure cents > 0 else { return "nothing to pay" }
    "{user.name} pays {cents}"
}

test "charging" {
    amina = User{name: "Amina"}
    assert_eq(charge(amina, 250), "Amina pays 250")
    assert_eq(charge(amina, 0), "nothing to pay")
}
```

## 13. Optionals and errors

`T?` is a `T` or `none`. `T!` is a `T` or an error, which `fail` makes. `or` says what happens otherwise:

```super
use std.core.str

find_port(name: str) : i64? {
    when name {
        "http" => 80
        "https" => 443
        else => none
    }
}

parse_port(text: str) : i64! {
    n = text.to_i64() or err { fail "not a number: {text}" }
    ensure n > 0 && n < 65536 else { fail "out of range: {n}" }
    n
}

test "or" {
    assert_eq(find_port("gopher") or 70, 70)
    assert_eq(parse_port("8080") or 0, 8080)

    message = ""
    parse_port("99999") or err { message = err }
    assert_eq(message, "out of range: 99999")
    #assert_err(parse_port("abc"), "not a number: abc")
}
```

After `or` you can write a value, a block, or a way out: `or return none`, `or fail "…"`, `or break`, `or continue`. In `or err { … }`, `err` is the error.

You cannot forget this. Using a `T?` or `T!` where a `T` is needed is E0202. Testing works as well: after `if x != none { … }` or `ensure x != none else { … }`, `x` counts as a plain `T`.

`panic "message"` is for bugs. It prints the message to standard error and ends the program with status 1.

## 14. Modules, Pods, tests, routes, and state

**Modules.** A file `models.sr` is the module `models` for the files next to it:

```super
// models.sr
+User = {
    name: str
}

+Task = {
    title: str
    owner: User
}
```

```super
// main.sr, next to models.sr
use models.{User, Task as Job}
use std.core.{regex, str}

+main() {
    job = Job{title: "tea", owner: User{name: "Amina"}}
    print("{job.owner.name.to_upper()}: {job.title}")     // AMINA: tea
    print(regex.is_valid("[a-z]+"))                       // true
}
```

The braces say which names come from a file. A macro is written with its `#`: `use std.net.http.{App, #routes}`. A name that the file does not export is an error. `use models` alone imports everything that the file exports, and `models.User` is the same type as `User`. If two imports export the same name, you have to say `module.name`. `+use other` passes the exports of another module on.

**Pods.** A project is a *Pod*: a directory with a `Pod.toml`.

```bash
super new shop            # makes shop/Pod.toml and shop/src/main.sr
cd shop
super run                 # finds Pod.toml by itself
super test
super build --release     # target/release/shop
super install             # builds and copies the program onto your PATH
```

```toml
[pod]
name = "shop"
version = "0.1.0"
kind = "bin"              # or "lib", "macro"

[dependencies]
geo = { path = "../geo" }
router = { git = "https://github.com/acme/router.git", tag = "v1.4.0" }
```

`Pod.lock` records the exact commit of each dependency; commit it with an application. SPEC §8 describes the rest: features, profiles, targets, workspaces.

**Tests** are blocks next to the code. They see private names, start with fresh `state`, and are left out of release builds:

```super
double(n: i64) => n * 2

test "doubling" {
    assert_eq(double(21), 42)
    #assert(double(3) > 5)
}
```

When `#assert` fails, it shows the condition and the values in it.

**Routes.** `#get("/path")` in front of a function makes it an HTTP handler; `#post`, `#put`, `#patch`, `#delete`, `#head`, `#options` and `#any` do the same for other methods. §21 builds a whole service.

**State.** A module-level name is a constant. `state` is a variable of the module that functions may change:

```super
state visits = 0

visit() : i64 {
    visits += 1
    visits
}

test "state" {
    visit()
    assert_eq(visit(), 2)
}
```

A task has its own copy of the module's `state`, so changing one there is an error (E0302). Tasks share data through channels, `shared` cells or their results (§11).

`super run --watch app.sr` swaps in new code when you save a file. The program keeps running, and every `state` keeps its value (SPEC §6.5).

## 15. Compile time

A name with `#` is computed while the program is compiled. The code is ordinary Super: loops, functions, structs, text.

```super
squares(n: i64) : _ {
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
    out = ""
    #for f in Point.fields { out += "{#f}={p.(#f)} " }
    out
}

test "compile time" {
    assert_eq(#TABLE[5], 25)
    assert_eq(300 & #MASK, 44)
    assert_eq(to_text(Point{x: 1.0, y: 2.5}), "x=1 y=2.5 ")
}
```

- `#for` writes its body once for each element, and `#if` keeps one of its branches. A type knows its `fields`, `field_types`, `variants`, `name` and `size`.
- `#f(args)` calls a function while compiling. `'{ … }` is a piece of code as a value, and `${…}` puts it into the program (SPEC §3.9.4).
- What depends on the running program, such as `state`, printing or files, is an error there (E0501). `embed "logo.svg"` puts a file into the program.

A **macro** rewrites tokens and is written with rules. Use one only when a function cannot do it:

```super
#swap {
    ($a:ident, $b:ident) => { $a, $b = $b, $a }
}

test "a macro" {
    x, y = 1, 2
    #swap(x, y)
    assert_eq([x, y], [2, 1])
}
```

`#assert`, `#assert_err`, `#dbg(expr)` (prints an expression and gives its value), `#todo` and `#unreachable` are macros that are always there.

`#inline`, `#unroll(4)` and `#simd` in front of a function or loop are hints for the native build. They never change a result; `#simd` is an error if the rounds of the loop depend on each other.

`#cfg(target_os = "linux")` in front of a declaration keeps it only there (SPEC §3.11).

## 16. Standard library map

The library is written in Super, under [`stdlib/`](https://github.com/theHamdiz/super-lang/tree/main/stdlib): 160 modules. `use std.core.str` imports one; `use std.fmt.{json, csv}` several.

| Layer | Modules | What for |
|---|---|---|
| `std.core` | `str` `bytes` `collections` `list` `regex` `unicode` `uuid` `decimal` `int` `bitset` `reduce` `traits` `own` `macros` `wide` `tasks` `cache` `trie` `fuzzy` `graph` `sketch` | text, byte arrays, sets, queues, exact decimals, groups of tasks, caches, searches, graphs, estimates |
| `std.fmt` | `json` `csv` `toml` `yaml` `xml` `xlsx` `msgpack` `protobuf` `cbor` `bin` `compress` `snappy` `zstd` `mime` `markdown` `diff` `semver` | reading and writing formats |
| `std.sys` | `fs` `path` `env` `proc` `time` `signal` `sync` `mem` `mmap` `ffi` `platform` `cli` `epoll` `io_uring` | the operating system |
| `std.io` | `stdio` `console` `fs` `buf` `poll` `socket` `archive` `walk` `watch` | streams, files, sockets, tar and zip, walking and watching directories |
| `std.datetime` | `core` `cron` `local` | dates, time zones, schedules |
| `std.net` | `http` `ws` `sse` `url` `ip` `dns` `tcp` `udp` `tls` `smtp` `grpc` `oauth2` `quic` `radix` `retry` `ratelimit` `jsonrpc` | servers, clients, protocols |
| `std.db` | `sqlite` `postgres` `mysql` `redis` `clickhouse` `migrate` `sql` | databases |
| `std.sec` | `crypto` `hash` `sha2` `argon2` `csprng` `secret` `sign` `jwt` `otp` `passkey` `encoding` `x509` `vault` `vault_client` `pq` `merkle` | hashes, encryption, signatures, passwords, passkeys, tokens |
| `std.math` | `core` `linalg` `stats` `rand` `special` `complex` `quat` `geom` `fft` `noise` `algebra` `ad` `optimize` `integrate` `interp` `poly` `bigint` `rational` `color` | numbers, colors |
| `std.data` | `frame` `column` `expr` `plan` `io` | data frames |
| `std.html` | `core` `template` `parse` | building, templating and reading HTML |
| `std.cli`, `std.tui`, `std.gui` | `cli.cmd`; `tui.ui`; `gui.ui` `gui.widgets` `gui.window` `gui.alias` | command lines, terminal screens, windows |
| `std.game` | `ecs` `physics2d` `ai` `app` `assets` `tilemap` `fx` `audio` `netcode` | games |
| `std.ai` | `client` `mcp_client` `tokenizer` `tensor` `embed` | language models and vectors |
| `std.diag` | `test` `log` `metrics` `bench` `sim` `model` `trace` | tests, logs, metrics, timing, simulated disks and clocks, checked designs, traces |

`list` and `own` hold the methods and traits that need no import; you never name them. `std.net.quic` encodes and decodes packets only; it is not a QUIC client or server. Each module begins with a comment that shows its use, and `super doc` prints the documentation of a file.

A program that counts words in a file:

```super
use std.core.str
use std.sys.env.{env_get_or}
use std.sys.fs.{fs_read_str}

count_words(text: str) : _ {
    counts = {}
    for text.to_lower().fields() { counts[it] = (counts[it] or 0) + 1 }
    counts
}

+main() {
    path = env_get_or("INPUT", "words.txt")
    text = fs_read_str(path) or err {
        print("cannot read {path}: {err}")
        return
    }
    counts = count_words(text)
    for word in counts { print("{word}: {counts[word]}") }
}

test "words are counted without regard to case" {
    assert_eq(count_words("Tea and\ntea"), {and: 1, tea: 2})
}
```

The database clients talk to real databases. SQLite needs no server:

```super
use std.db.sqlite.{Sqlite}

add_tea(db: Sqlite, name: str, grams: i64) : bool! {
    db.run("INSERT INTO tea (name, grams) VALUES (?, ?)", [name, grams]) or err { fail err }
    true
}

+main() {
    db = Sqlite.open("shop.db") or err { return print(err) }
    db.exec("CREATE TABLE IF NOT EXISTS tea (id INTEGER PRIMARY KEY, name TEXT, grams INT)") or err { return print(err) }
    add_tea(db, "sencha", 100) or err { return print(err) }
    rows = db.query("SELECT name, grams FROM tea WHERE grams >= ?", [50]) or err { return print(err) }
    for rows { print("{it.name}: {it.grams} g") }
}
```

`Pg.open("postgres://user:secret@host/db", 8)` and `Mysql.open` take the same calls and hold a pool of connections. All of this works under `super run`, `super test` and in native binaries.

Clients for hosted services (`openai`, `claude`, `gemini`, `openrouter`, `deepseek`, `elevenlabs`, `seedance`, `supabase`, `neon`, `cockroachdb`, `mariadb`, `meilisearch`) are Pods under [`pods/`](https://github.com/theHamdiz/super-lang/tree/main/pods), which you add as dependencies.

# Part III — Putting programs together

## 17. Data layout for hot loops

A list of structs is the natural choice for most data. If one loop touches one or two fields of very many elements, separate arrays are faster: the numbers it needs lie side by side, and arrays of plain numbers are stored without a tag per element.

```super
integrate(@x: _, @y: _, vx: _, vy: _, dt: f64) {
    for i in 0..len(x) {
        x[i] += vx[i] * dt
        y[i] += vy[i] * dt
    }
}

test "integration" {
    x, y = [0.0, 1.0], [0.0, 0.0]
    integrate(@x, @y, [2.0, 4.0], [1.0, 1.0], 0.5)
    assert_eq(x, [1.0, 3.0])
    assert_eq(y, [0.5, 0.5])
}
```

While the call runs, nobody else can change `x`. In a native build Super passes that on to the C compiler (`restrict`), which may then use vector instructions. The JIT compiles such loops too, one number at a time.

When every new value depends on several old ones, as in a flock or a blur, write into a second array and swap the two at the end: `vx, next_vx = next_vx, vx`. Such a loop can also run with `par`, because each round writes only its own element.

## 18. Building values with `.{…}`

Where the type is known, from a result, a parameter, a field or a declared variable, `.{…}` builds it without its name:

```super
Address = {
    city: str
    zip: str = ""
}

Customer = {
    id: i64
    name: str
    address: Address
}

new_customer(id: i64, name: str, city: str) : Customer => .{id, name, address: .{city}}

find_customer(id: i64) : Customer? => id == 1 ? new_customer(1, "Amina", "Cairo") : none

test "places with a type" {
    c = find_customer(7) or .{id: 0, name: "Guest", address: .{city: "?"}}
    assert_eq(c.name, "Guest")
    assert_eq(new_customer(2, "Noor", "Giza").address.city, "Giza")
}
```

The fields are checked: an unknown one is E0103, a missing one E0201. `{id, name}` without the dot is a record, not a `Customer`.

## 19. What lives how long

You do not manage memory, but you do decide what your program *keeps*:

| It should live | Put it in |
|---|---|
| for this function | a local variable |
| after this function | the result, or an `@` parameter |
| for the whole program | `state`, or a variable of `main` that you pass on |
| in another task | an argument of the task, or a channel |
| after the program ends | a file or a database |

A `state` map that only ever grows is still a memory leak, in any language. Give caches a limit.

Files, sockets and database connections are not memory. Close them when you are done, usually with `close`.

An HTTP server needs nothing special. The memory of a request is gone when the request is answered; what you store in `state` stays.

## 20. Errors at the edge

Low-level functions return an error and add what they know. The edge of the program, `main` or a request handler, decides what to do with it:

```super
use std.fmt.toml.{toml_parse}
use std.sys.fs.{fs_read_str}

Config = {
    port: i64
    name: str
}

parse_config(text: str) : Config! {
    doc = toml_parse(text) or err { fail "not valid TOML: {err}" }
    port = doc.get_int("server.port") or 8080
    name = doc.get_str("server.name") or fail "server.name is missing"
    .{port, name}
}

load_config(path: str) : Config! {
    text = fs_read_str(path) or err { fail "cannot read {path}: {err}" }
    parse_config(text) or err { fail "{path}: {err}" }
}

+main() : i64 {
    config = load_config("app.toml") or err {
        print(err)
        return 1
    }
    print("{config.name} on port {config.port}")
    0
}

test "configuration" {
    good = parse_config("[server]\nname = \"shop\"\n") or .{port: 0, name: ""}
    assert_eq(good, Config{port: 8080, name: "shop"})
    #assert_err(parse_config("[server]\nport = 1\n"), "server.name is missing")
}
```

Use a default where a value is really optional, such as the port here. Do not use one to hide a failure: a default for a missing password or an unreadable file only moves the problem.

A `main` that declares `: i64` sets the exit status with its result. An error that nobody handles ends the program with a message and status 1.

## 21. A JSON service

A complete service with storage and tests:

```super
use std.db.sqlite.{Sqlite}
use std.net.http.{
    App, bad_request, created, ok, Request, Response, TestClient, text, unavailable, #routes,
}

NewNote = {
    text: str
}

open_db(path: str) : Sqlite! {
    db = Sqlite.open(path) or err { fail err }
    db.exec("CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)") or err { fail err }
    db
}

add_note(db: Sqlite, req: Request) : Response {
    note = req.json(NewNote) or err { return bad_request({error: "{err}"}) }
    ensure note.text != "" else { return bad_request({error: "text is empty"}) }
    row = db.query_one("INSERT INTO notes (body) VALUES (?) RETURNING id, body", [note.text]) or err {
        print("database: {err}")
        return unavailable({error: "try again later"})
    }
    created(row)
}

list_notes(db: Sqlite) : Response {
    notes = db.query("SELECT id, body FROM notes ORDER BY id", []) or err {
        print("database: {err}")
        return unavailable({error: "try again later"})
    }
    ok({notes})
}

build_app(db: Sqlite) : App {
    #routes {
        get "/health" { ok({ok: true}) }
        get "/notes" { list_notes(db) }
        post "/notes" |req| { add_note(db, req) }
    }
}

+main() {
    db = open_db("notes.db") or err { return print(err) }
    app = build_app(db)
    print("http://127.0.0.1:8080")
    @app.serve("127.0.0.1:8080") or err { return print(err) }
}

test "notes are stored and listed" {
    db = open_db(":memory:") or err { return print(err) }
    client = TestClient.new(build_app(db))
    assert_eq(@client.post("/notes", "{\"text\": \"Buy tea\"}").status, 201)
    assert_eq(@client.post("/notes", "{\"text\": \"\"}").status, 400)
    assert_eq(@client.post("/notes", "\{bad").status, 400)
    res = @client.get("/notes")
    assert_eq(res.body, "\{\"notes\":[\{\"body\":\"Buy tea\",\"id\":1\}]\}")
}
```

- `TestClient` calls the routes without a network.
- `req.json(NewNote)` checks the fields and their types and tells the client what is wrong.
- Values travel as parameters (`?`), never pasted into the SQL text.
- Ctrl-C stops the server after the requests that have begun.

For HTTPS and several CPU cores, use `serve_with`:

```super
use std.net.http.{ok, ServeConfig, #routes}

+main() {
    app = #routes {
        get "/health" { ok({ok: true}) }
    }
    config = ServeConfig.defaults()
    config = @config.tls("cert.pem", "key.pem").workers(0)     // 0: one process per CPU
    @app.serve_with("0.0.0.0:8443", config) or err { print(err) }
}
```

Workers are separate processes: a `state` exists once in each, so shared data belongs in the database. `ServeConfig` also limits time, sizes and connections. A panic in a handler ends its process: its client gets a 500, waiting ones a 503, and with several workers, or with `.restart_on_crash()`, a new process takes over. All of this works under `super run` and in the executable that `super build --release` makes. The [HTTP server page](https://thehamdiz.github.io/super-lang/http-server/) covers streaming and WebSocket.

## 22. A simulation with fixed steps

Games and simulations stay reproducible when time advances in equal steps, however fast the frames come. `std.game.ecs` stores the components of many entities, and `for` walks over those that have the ones you name:

```super
use std.game.ecs.{World}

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
    while waiting >= STEP && steps < 8 {
        move_all(STEP)
        waiting -= STEP
        steps += 1
    }
    steps
}

test "equal steps" {
    ship = @world.spawn()
    @world.add(ship, "Pos", Pos{})
    @world.add(ship, "Vel", Vel{vx: 60.0})
    assert_eq(frame(0.04), 2)
    pos = world.get(ship, "Pos")
    #assert((pos.x - 2.0).abs() < 0.000001)
}
```

The `@` marks the components that the loop changes. Because `world` is a `state`, `super run --watch` lets you edit `move_all` while the game goes on. For results that must repeat exactly, seed the random numbers (`std.math.rand`) and keep the clock out of the step.

## 23. Tables made at compile time

A table that depends only on constants need not be computed when the program starts:

```super
use std.core.bytes.{str_to_bytes}

crc_entry(n: i64) : i64 {
    c = n
    for 0..8 { c = if (c & 1) == 1 { (c >> 1) ^ 0xEDB88320 } else { c >> 1 } }
    c
}

#CRC = (0..256).map(crc_entry(it))

crc32(data: _) : i64 {
    c = 0xFFFFFFFF
    for data { c = (c >> 8) ^ #CRC[(c ^ it) & 255] }
    c ^ 0xFFFFFFFF
}

test "the check value of CRC-32" {
    assert_eq(crc32(str_to_bytes("123456789")), 0xCBF43926)
}
```

The same function `crc_entry` could run in the program; the `#` only says when. The library has this checksum in `std.fmt.compress`.

## 24. Pipeline or loop?

Take a pipeline when one value comes out, a loop when several do or when you need to leave early:

```super
Reading = {
    value: f64
    valid: bool = true
}

energy(readings: _) : f64 => readings.keep(it.valid).map(it.value * it.value).sum()

summary(readings: _) : _ {
    total, rejected = 0.0, 0
    for readings {
        if it.valid { total += it.value } else { rejected += 1 }
    }
    {total, rejected}
}

test "readings" {
    xs = [Reading{value: 3.0}, Reading{value: 9.0, valid: false}, Reading{value: 4.0}]
    assert_eq(energy(xs), 25.0)
    assert_eq(summary(xs), {total: 7.0, rejected: 1})
}
```

`par_sum` and its relatives may split the work over threads in a native build. Adding floats in another order can change the last digits, so use them where that does not matter, or add integers.

# Part IV — Programs to read

## 25. The examples

Every directory in [`examples/`](https://github.com/theHamdiz/super-lang/tree/main/examples) has tests that run without a network: `super test examples/<name>`. Start with those in bold.

| Example | Look at it for |
|---|---|
| **`00_hello_api`** | the smallest JSON service with tests |
| `01_space_shooter` | a terminal game: entities, collisions, waves, a `state` world that survives hot reload |
| `02_task_api` | a backend in several modules: SQLite, login with password hashes and tokens, routes |
| `03_log_analyzer` | a million log lines counted by sixteen workers |
| `04_law_verify` | laws and proofs for `super verify` |
| `04_roguelike_dungeon` | a turn-based game: rooms, path finding, field of view |
| `05_tower_defense` | 50,000 units in columns, targeting through a grid, projectiles, economy |
| `06_physics_sandbox` | 2D bodies that bounce and spin, found through a quadtree |
| `07_realtime_chat_broker` | rooms, channels, heartbeats and timeouts |
| `08_kv_cache_engine` | a key-value store with expiry, written behind to Redis |
| `09_http_load_tester` | workers that call a server and each return a report, percentiles |
| `10_mapreduce_kv` | map and reduce with tasks that return their results |
| `11_voxel_raycast` | casting rays through a grid with `par` |
| `12_boids_flocking` | a flock with separate arrays for each quantity |
| `13_multiplayer_tick` | a server simulation with fixed steps |
| `14_tcp_message_broker` | a TCP server: binary frames and topics |
| `15_http_radix_framework` | how a router works inside, on a radix tree |
| `16_resp_lru_cache` | a cache server that speaks the Redis protocol |
| `17_log_ingest_pipeline` | parsing text in worker tasks with bounded memory |
| `18_rigidbody_sandbox` | integration and contacts in separate passes |
| `19_ws_multiroom_chat` | chat rooms over one WebSocket, with replay of missed messages |
| `20_game_server_ws_sync` | snapshots of a game world, and prediction in the client |
| `21_cli_ledger`, `22_cli_ship` | command lines with `std.cli.cmd` |
| `23_tui_ops`, `24_tui_inbox` | terminal screens with `std.tui` |
| `25_gui_studio`, `26_gui_atlas` | windows with `std.gui` |
| **`27_gui_todo`** | a window whose data lives in SQLite |
| `28_gui_breakout`, `29_gui_invaders`, `30_gui_snake` | small games in a window |
| `31_escape_service` | a test program for the memory of a server |
| **`32_notes_api`** | a service on SQLite or PostgreSQL, with migrations |
| **`43_super_in_super`** | a compiler for Super, written in Super, that compiles itself |
| **`44_bare_metal`** | a program without an operating system, and the registers of its machine |

The `doc_*` directories hold the short programs of the documentation, and `interop_c`, `interop_cpp` and `interop_rust` call Super from other languages.

## 26. The benchmark programs

[`benchmarks/`](https://github.com/theHamdiz/super-lang/tree/main/benchmarks) holds twenty algorithms, each written in Super and in ten other languages. They are good reading for numeric code: `01_nbody` for plain loops over arrays, `03_astar_pathfinding` for a heap in reused buffers, `09_matmul_tiled` for loop order, `10_sha256_merkle_tree` for bit operations, `13_polars_data_pipeline` for joins and grouping.

All versions must print the same checksum. The published times come from one run on one machine and are in [`docs/REPORT.md`](https://github.com/theHamdiz/super-lang/blob/main/docs/REPORT.md), together with the method; [`benchmarks/REPRODUCE.md`](https://github.com/theHamdiz/super-lang/blob/main/benchmarks/REPRODUCE.md) says how to repeat it. The rows named SuperJit were measured with `super run --jit`, which runs a cached C23 build, not with the JIT of the VM.

# Part V — Tools

## 27. The `super` command

| Command | Does |
|---|---|
| `super check` | finds errors without running |
| `super run` (`r`) | runs a file or the Pod; `--watch` swaps in edited code |
| `super test` | runs the `test` blocks of a file, directory or Pod; `--filter TEXT`, `--failed`, `--list`, `--slowest N` choose and measure |
| `super build` (`b`) | makes a native executable |
| `super verify` (`v`) | checks laws (§28) |
| `super fmt`, `super lint` | layout, and style rules |
| `super doc` | documentation from `///` comments |
| `super new`, `super add`, `super update` | create a Pod, change its dependencies |
| `super install`, `list`, `which`, `uninstall` | put a Pod's program onto your `PATH`, and manage those |
| `super clean` | removes build output |
| `super targets` | lists the systems you can build for |
| `super disasm --jit` | shows what the JIT makes of each function, or why it leaves one alone |

Without a file name, `check`, `run`, `test` and `build` work on the Pod around the current directory. `super help <command>` prints all options.

`super build` has five profiles. `dev` (the default) keeps tests and debug information. `--release` (`-r`) turns on all optimizations that keep results exact. `--profile size` makes a small file. `--profile fast` adds `-ffast-math`, which gives up exact floating-point results. `--profile test` is what `super test` uses.

`--target aarch64-unknown-linux-gnu` builds for another system, `--target wasm32-wasi` for WebAssembly, and `--target wasm32-unknown-unknown` for WebAssembly in a browser or another host without a system (SPEC §6.2); this works best with `zig` installed. `--target riscv64gc-unknown-none-elf` and its relatives for x86-64, ARM64 and Cortex-M make a program that runs on the processor alone; `examples/44_bare_metal` is one. The release build uses the instructions of the machine that builds. Pass `--target-cpu generic` if the program is to run elsewhere.

What the executable contains depends on the program (SPEC §6.2). Pure computation becomes C alone. Files, databases, TLS and the HTTP server come from the runtime library that is installed with Super. Programs with channels, `select` or `shared` cells carry the VM with them.

## 28. Laws

A test shows that one case works. A **law** says what holds for every input, and `super verify` tries to prove it or to find a counterexample. Laws live next to the module, in `clamp.law.sr` for `clamp.sr`:

```super
clamp(x: i64, lo: i64, hi: i64) : i64 {
    if x < lo { return lo }
    if x > hi { return hi }
    x
}

#law("clamp stays within its limits")
clamp_within(x: i64, lo: i64, hi: i64) {
    ensure lo <= hi else { return }
    y = clamp(x, lo, hi)
    #assert(y >= lo && y <= hi)
}
```

`super verify` answers with one of six words. `proved`: it holds for all inputs. `checked`: a law without inputs was run. `bounded`: it holds for all inputs up to the size that is shown, and larger ones were tried. `tested`: it held for generated inputs, which is evidence, not proof. `falsified`: here is an input that breaks it. `unproved`: nothing was established. Integers, floats, `bool`, structs and arrays of known length can be proved, laws about text and arrays of any length hold up to a bound, and laws about square roots, sines and the like are tested (SPEC §7.1).

A law about one function can stand on the function:

```super
#requires(low <= high)
#ensures(result >= low && result <= high)
limit(x: i64, low: i64, high: i64) : i64 {
    if x < low { return low }
    if x > high { return high }
    x
}
```

`super verify` proves what it ensures, as the law `limit.contract`. What it requires is checked at every call, and a caller that can break it fails its own law.

## 29. Editors and agents

`super lsp` is a language server: errors while you type, types on hover, completion, go to definition, rename, formatting. The repository has extensions for VS Code (`editors/vscode/`) and Zed (`editors/zed/`), a Tree-sitter grammar and a TextMate bundle. Other editors need only the command `super lsp`; `editors/README.md` has the setup for Neovim and Helix.

`super mcp` serves the same knowledge to coding agents over the Model Context Protocol: language features, examples, the source of the standard library, and `super_verify`.

## 30. Working with other languages

Super can be embedded. `crates/super-ffi` offers a C interface and a C++ header, and a Rust program registers its functions with one line each. The three `interop_*` examples are complete.

`super bindgen` writes a C header for the exported declarations of a file: numbers, texts, structs and sums cross by value, and each function returns 0, or -1 with the reason in `super_last_error`. In the other direction, `std.sys.ffi` opens shared libraries. Structs have the layout that C gives them: `#assert_size(Name, 24)` checks it while compiling.

`super emit-c app.sr` writes the generated C, if you want to read it.

## 31. Measuring

Measure before you tune, and measure a release build. `std.diag.bench` times a function; a profiler works on a native build with `-g`.

When something is slow:

1. Look for work that grows faster than the data: a `contains` inside a loop, text built with `+` in a loop, a query per row.
2. `super disasm --jit app.sr` names the operation that keeps a hot function in the VM.
3. Put the numbers of a hot loop into arrays of their own (§17).
4. Only then try `par`, `#unroll` or `#simd`, and compare the results with those of the plain version.

## 32. Before you ship

- `super check`, `super test` and `super lint` are clean.
- Tests cover the failures too: bad input, a missing file, a refused connection.
- Everything that comes from outside has a limit: sizes, counts, times.
- `Pod.lock` is committed.
- You ran the executable from `super build --release`, not only `super run`.

Super is at version 0.1.0. Syntax and library may still change before 1.0, and nobody has reviewed its security independently; [`docs/SAFETY_CLAIMS.md`](https://github.com/theHamdiz/super-lang/blob/main/docs/SAFETY_CLAIMS.md) lists what is tested and what is not.

From here, read the [book](https://github.com/theHamdiz/super-lang/blob/main/BOOK.md) for the reasons, the [specification](https://github.com/theHamdiz/super-lang/blob/main/SPECIFICATION.md) for the rules, and `examples/` for whole programs.
