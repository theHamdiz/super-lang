# Programming in Super (0.1.0)

This book teaches Super 0.1.0 with complete programs: it shows them, runs them and explains what they do. Part I is about the ideas behind the language, above all who owns a value and how `@` changes one in place. Part II goes through the whole language, one topic per chapter. Part III is a cookbook for the standard library, Part IV reads ten benchmark programs and the C that comes out of them, Part V walks through ten larger projects, and Part VI is the reference.

**Which document to read.** [`QUICKSTART.md`](../../QUICKSTART.md) is the short field guide. This book is the slow companion that explains the reasons. [`SPECIFICATION.md`](../../SPECIFICATION.md) has the exact rules.

**About the listings.** A listing with a `main` is a complete program, and the output shown under it is what the program printed. Every other listing compiles as it stands: it declares or imports every name that it uses. A few programs have two files. Their first line is then a comment with the names, such as `// main.sr, next to models.sr`. Listings that show a mistake begin with a comment such as `// super check: error[E0101]: …`, and the compiler's message follows. Two things are left out of that output: the progress lines that `super` prints while it works, and the directory in front of the file name. Save a listing as `name.sr` and try it:

```bash
super check name.sr
super run name.sr
super test name.sr
```

Standard-library modules are imported by their full path: `use std.core.str`, `use std.math.core`, `use std.sys.time`. Short aliases such as `use std.str` still work, but new code should use the full path. A few words are reserved and cannot be names of variables: `state`, `shared`, `scope`, `spawn` and the other keywords in the specification. That is why some listings say `stage` where you might expect `state`.

# Part I — Why Super Exists and How It Treats Memory

## 1. Why Super exists

Super is a small language for programs that should be short to write, easy to review and fast to run: backends and APIs, command-line tools, games, and scripts inside a host program. There is no `fn`, no `let` and no semicolon, and you write a type only where the compiler cannot know it or where it helps the reader.

What you can count on:

- **Types are checked before the program runs.** Two known types that cannot meet are an error. Most types are inferred.
- **Memory needs no attention.** Every value has an owner, and the compiler decides where it is released. There is no garbage collector, and there is nothing to free. Chapter 2 explains this.
- **Changes are visible.** A function can change a variable of its caller only through `@`, and the call has to say `@` too. Chapter 3 is about that.
- **Absent values and errors are part of the type.** `T?` may be `none`, `T!` may be an error, and neither passes for a plain `T`.
- **One program, two ways to run it.** `super run` executes it in a virtual machine that compiles hot number code to machine code on the way. `super build` translates it to C23 and calls the C compiler of your system. Both are meant to print the same and to end the same way, and the test suite compares them.
- **The tools come with it.** Tests, a formatter, a linter, a language server, documentation, packages and a checker for laws (Part VI) are commands of the one `super` program.

If you come from another language, this is what Super does not have: no classes or inheritance, no exceptions, no lifetimes to write, and no `unsafe`.

Here is a whole module with its test:

```super
/// Exported greeting.
+greet(name: str) => "Hello, {name}!"

suffix = "from Super"

+main() {
    message = greet("Amina")
    print("{message} {suffix}")
}

test "greeting interpolates" {
    assert_eq(greet("Amina"), "Hello, Amina!")
}
```

```text
$ super run hello.sr
Hello, Amina! from Super
```

`+` exports `greet`; `suffix` is private to the module, but its tests may use it. `=>` gives a function whose body is one expression. `{name}` inside a text puts the value there. A `test` block is part of the language, so `super test hello.sr` finds it without a framework.

And here is a program that works with many numbers:

```super
+N = 1024

+square(x: i64) => x * x

+main() {
    xs = [0; N]
    par i in 0..N { xs[i] = square(i) }
    total = xs.sum()
    print("CHECKSUM={total}")
}
```

```text
$ super run squares.sr
CHECKSUM=357389824
```

`par` says that the rounds of the loop do not depend on each other, so a native build may spread them over the processor's cores. `xs.sum()` adds up the array. The benchmark programs in this book print a line such as `CHECKSUM=…`, so that a fast result can be compared with a correct one.

These are the forms you will see most. Part II explains each of them.

| Form | Meaning |
|---|---|
| `x = 1`, `port: u16 = 8080` | a binding, without and with a type |
| `+name` | exports a declaration of the module |
| `for xs { … it … }` | a loop; `it` is the element and `index` its position |
| `for @xs { it += 1 }` | a loop that changes the elements |
| `par i in 0..n { … }` | a loop whose rounds may run at the same time |
| `xs.keep(it > 0).map(it * 2).sum()` | a pipeline over the elements |
| `value.f(a)` | the method `f` of the value, or else the function call `f(value, a)` |
| `@value.f(a)` | the same, for a method that changes the value |
| `find(id) or fallback` | the value, or the fallback if there is none |
| `ensure ok else { return }` | leaves when the condition is false |
| `when s { … }` | picks the first arm that matches |
| `.{id, name}` | builds the struct that is expected at this place |
| `{id, name: label} = user` | takes fields out of a value: `id` and `label` |
| `"{total}"` | text with a value in it |
| `Month = i64 where 1 <= it && it <= 12` | a type with a condition on its values |
| `#SIZE = 8 * 8` | computed while the program is compiled |
| `spawn f(x)`, `await task` | starts work beside the rest, and waits for it |

## 2. Who owns a value

A program that makes texts, lists and maps needs memory for them, and that memory has to be given back when nobody needs it any more. Languages solve this in one of three ways. In some, the programmer gives memory back by hand, and a mistake crashes the program or corrupts its data. In others, a *garbage collector* searches from time to time for memory that nothing refers to. Super uses the third way: every value has an **owner**, and the compiler works out from the source where the owner is done.

### Variables hold values

A variable, a field of a struct, an element of an array, an entry of a map: each of them *holds* a value and owns it. Two variables never share one value in a way that you could notice:

```super
+Team = {
    name: str
    members: _ = []
}

+main() {
    a = ["ann", "bob"]
    b = a
    b[0] = "eve"
    print("a = {a}")
    print("b = {b}")

    red = Team{name: "red", members: a}
    @red.members.push("kim")
    print("a = {a}")
    print("red.members = {red.members}")
}
```

```text
$ super run values.sr
a = ["ann", "bob"]
b = ["eve", "bob"]
a = ["ann", "bob"]
red.members = ["ann", "bob", "kim"]
```

`b = a` gives `b` the same list, and from then on the two lead separate lives. The same is true of a list inside a struct, of a slice `a[0..1]`, of what you send through a channel, and of what a function returns. You can hand any value to any part of the program without asking who else might change it.

### When something is copied

That sounds as if Super copied all the time. It does not. The compiler knows every use of a variable, and three cases follow from that:

- **The last use moves the value.** If `a` is never used after `red = Team{…, members: a}`, the list goes from `a` to the field, and there is still only one holder.
- **A second holder shares the value.** If `a` is used again, both refer to one block of memory, and the block counts its holders.
- **Writing copies only while somebody else holds the value.** Before `b[0] = "eve"`, the list has two holders, so `b` first gets a list of its own. After that `b` is the only holder, and further writes change it in place.

So a loop that pushes a million elements onto a list does not copy the list in each round. This one does, because `snapshots` holds on to every earlier version:

```super
+main() {
    log = []
    snapshots = []
    for 0..3 {
        @log.push(it)
        @snapshots.push(log)
    }
    print(snapshots)
}
```

```text
$ super run snapshots.sr
[[0], [0, 1], [0, 1, 2]]
```

That is what the program asks for, and it is the kind of place to look at when a loop is slower than you expect: is an older version of the value still held somewhere?

### When memory is given back

Memory is released when its last holder is done: when a variable gets a new value, when the block in which it lives ends, at the end of each round of a loop. Nothing collects garbage later, and the program never pauses for it.

```super
+ROUNDS = 4
+SLOTS = 256

+window_sum() : i64 {
    total = 0
    for round in 0..ROUNDS {
        scope {
            scratch = [0; SLOTS]
            for i in 0..SLOTS { scratch[i] = i * round }
            total += scratch.sum()
        }
    }
    total
}

+main() {
    print("total={window_sum()}")
}

test "scratch is rewound each round" {
    assert_eq(window_sum(), 195840)
}
```

```text
$ super run window_sum.sr
total=195840
```

Each round makes an array of 256 numbers and lets go of it at the end of the round, so the program needs memory for one such array, however many rounds it runs. (`scope` is not needed for that; the braces of the loop are enough. Its real use is waiting for tasks, see Chapter 14.)

Counting holders has a known weakness: two values that contain each other would keep each other alive for ever. In Super that cannot happen. Only the sole holder of a value may write to it, and a value that you are about to store into itself has a second holder, so the write goes to a copy:

```super
+main() {
    m = {name: "root"}
    m["self"] = m
    print(m)
}
```

```text
$ super run self.sr
{name: "root", self: {name: "root"}}
```

The map holds its earlier version, not itself.

### Functions, `state`, and things that are not memory

A function *borrows* its arguments: the caller keeps them, and they stay alive while the function runs. A function returns a value that the caller then owns. There is nothing to annotate, and you may return everything you can make, also a slice of a local array.

What should outlive all functions goes into `state`, a variable of the module that its functions may change:

```super
state visits = 0

+visit() : i64 {
    visits += 1
    visits
}

+main() {
    visit()
    visit()
    print("visits: {visits}")
}
```

```text
$ super run visits.sr
visits: 2
```

A file, a socket or a database connection is more than memory. The module that opens it says how to close it, usually with a `close` method.

### Servers

A server does the same work again and again: a request comes in, texts and lists are made for it, and after the response none of them is needed. A native server uses that. It puts what a request makes into one region of memory, called an *arena*, and empties the whole region when the request ends. A second arena does the same for each connection. What has to live longer, such as an entry you add to a `state` map, is copied out first.

You cannot see any of this from a program; the rules of this chapter hold unchanged. It only makes a native server cheaper: once a connection is open, answering a simple request takes no heap allocation at all, which a test of the repository checks. The virtual machine has no arenas and releases value by value.

### If you come from another language

| You know | In Super |
|---|---|
| Python, JavaScript, Java, Go: names refer to objects, a collector cleans up | `b = a` behaves like a copy. To change the caller's variable, use `@`. |
| C: `malloc` and `free`, pointers | No pointers and no `free`. A function returns arrays and structs by value. |
| Rust: moves, borrows, lifetimes | Using a value after it was given away is fine; it is then shared, and copied if one side writes. No lifetimes, and `@` is the only borrow that can change something. |

[`docs/MEMORY_MODEL.md`](../../docs/MEMORY_MODEL.md) describes how the compiler and the generated C carry this out.

## 3. `@`: changing a value in place

If every variable has its own value, how can a function change something for its caller? It takes the *place* instead of the value. The parameter is marked with `@`, and so is the argument:

```super
+rename(names, to: str) {
    names[0] = to
    print("inside: {names}")
}

+rename_in_place(@names, to: str) { names[0] = to }

+main() {
    team = ["ann", "bob"]
    rename(team, "zoe")
    print("after rename: {team}")
    rename_in_place(@team, "zoe")
    print("after rename_in_place: {team}")
}
```

```text
$ super run rename.sr
inside: ["zoe", "bob"]
after rename: ["ann", "bob"]
after rename_in_place: ["zoe", "bob"]
```

`rename` changes its own copy, and the caller never sees it. `rename_in_place` works on the caller's variable.

Methods work the same way. `self` is the value, `@self` is the place it is stored in:

```text
discount(@self, percent: f64)       declares: I change this account
remaining = @acct.discount(10.0)    says: acct changes here
```

If the call leaves out the `@`, the program does not compile:

```super
// super check: error[E0301]: cannot mutate without `@`
+Account = {
    id: i64
    balance: f64

    discount(@self, percent: f64) : f64 {
        self.balance -= self.balance * percent / 100.0
        self.balance
    }
}

+main() {
    acct = Account{id: 1, balance: 200.0}
    remaining = acct.discount(10.0)
    print("{remaining}")
}
```

```text
$ super check discount_broken.sr
error[E0301]: cannot mutate without `@`
  --> discount_broken.sr:14:17
   |
14 |     remaining = acct.discount(10.0)
   |                 ^^^^
   = help: prefix the in-place argument with `@`, e.g. `@u.discount(...)`
```

With the `@` it does:

```super
+Account = {
    id: i64
    balance: f64

    discount(@self, percent: f64) : f64 {
        self.balance -= self.balance * percent / 100.0
        self.balance
    }
}

+main() {
    acct = Account{id: 1, balance: 200.0}
    remaining = @acct.discount(10.0)
    print("remaining={remaining} stored={acct.balance}")
}

test "the call site and the method agree" {
    acct = Account{id: 2, balance: 100.0}
    assert_eq(@acct.discount(50.0), 50.0)
    assert_eq(acct.balance, 50.0)
}
```

```text
$ super run discount_fixed.sr
remaining=180 stored=180
```

Why write it twice? The second `@` is for the reader. Whoever sees `@acct.discount(10.0)` knows that `acct` may change in this line, and whoever sees a call without `@` knows that the call leaves its arguments alone.

A few rules follow from "a place, for the length of one call":

- **It must be a place**: a variable, a field or an element. `@team.members.push("kim")` and `@cells[i].grow(2)` are fine. The result of a call is not a place (E0301).
- **It cannot be kept.** A function cannot return `@total` of a `state`, or store it in a struct (E0401, Chapter 12).
- **It is read last.** In `@xs.push(@xs.pop() or 0)` the inner call runs first, and the outer one pushes onto the list that `pop` left behind.
- **It is not needed for assignments.** `acct.balance = 0.0`, `xs[2] = 7` and `n += 1` write to what the function itself holds.

### Two arrays and one loop

`@` also tells the C compiler something. While a call runs, nobody else changes the array it got with `@`. So where the types are known, the native build passes such an array as `restrict`, and the C compiler may load, compute and store several numbers with one instruction. You write the plain loop and mark what changes:

```super
+LANES = 1024

+axpy(@ys, xs, a: f64) {
    #simd
    for i in 0..len(ys) {
        ys[i] += a * xs[i]
    }
}

+main() {
    xs = [1.5; LANES]
    ys = [2.0; LANES]
    axpy(@ys, xs, 2.0)
    total = ys.sum()
    print("total={total}")
}

test "axpy updates ys in place and leaves xs alone" {
    xs = [1.0; 8]
    ys = [1.0; 8]
    axpy(@ys, xs, 3.0)
    assert_eq(ys[7], 4.0)
    assert_eq(xs[7], 1.0)
}
```

```text
$ super run axpy.sr
total=5120
```

`#simd` is optional. It asks the compiler to refuse the loop (E0501) if it contains something that never runs side by side: an early exit, a loop inside, a task, or new text. It does not check whether one round reads what another one wrote; that stays your responsibility, and the result is computed in order either way. The vector instructions themselves come from the C compiler; the virtual machine computes one element at a time.

When each cell is computed from its neighbours, read from one array and write to another, and then exchange the two. `a, b = b, a` works out both values before it stores either:

```super
+CELLS = 16

+smooth(src, @dst) {
    for i in 1..CELLS - 1 {
        dst[i] = (src[i - 1] + src[i] + src[i + 1]) / 3.0
    }
}

+main() {
    a = [0.0; CELLS]
    b = [0.0; CELLS]
    a[8] = 9.0
    for 0..2 {
        smooth(a, @b)
        a, b = b, a
    }
    print("{a[6]} {a[7]} {a[8]} {a[9]} {a[10]}")
    mass = a.sum()
    print("mass={mass}")
}

test "smoothing conserves mass away from the border" {
    a = [0.0; CELLS]
    b = [0.0; CELLS]
    a[8] = 9.0
    smooth(a, @b)
    mass = b.sum()
    assert_eq(mass, 9.0)
}
```

```text
$ super run diffuse.sr
1 2 3 2 1
mass=9
```

If you write `smooth(a, @a)` by mistake, the result is still what the source says: `src` is the value `a` had when the call began, so `dst` gets an array of its own to write to. Using one array twice costs a copy here, never a wrong number.

## 4. One small program, start to finish

This program fills an array with a million numbers, multiplies them in a function, and prints the sum:

```super
+N = 1_000_000

+scale(@xs, k: i64) {
    for i in 0..len(xs) { xs[i] *= k }
}

+main() {
    xs = [0; N]
    for i in 0..N { xs[i] = i % 100 }
    scale(@xs, 3)
    total = xs.sum()
    print("CHECKSUM={total}")
}
```

```text
$ super run task_super.sr
CHECKSUM=148500000
```

What happens to the array? `main` makes it and owns it. `scale` gets the place `xs` for the length of the call and writes into it. `xs.sum()` is the last use, and after it the array is released.

The same file as a native program:

```bash
super build --release task_super.sr -o task
./task
```

It prints the same line. `super emit-c --release task_super.sr -o task.c` writes the C instead, where `scale` begins like this:

```c
static void super_u_scale_2(int64_t *restrict l0_ai, int64_t l0_ai_n, int64_t l1_i) {
```

The array has become a plain `int64_t` pointer with a length.

| Question | Answer in this program |
|---|---|
| Who frees the array? | Nobody has to: `xs` owns it, and the compiler releases it after its last use. |
| Where is it changed? | Where `xs[i] = …` stands, and in the call with `@xs`. |
| How are the million numbers stored? | As 64-bit integers next to each other, without a tag per element. |
| Is each access checked? | Yes, unless the compiler can show that the index is in range. |

## 5. The 0.1.0 benchmark standings

The repository contains twenty programs, each written with the same algorithm in Super and in ten other languages (`benchmarks/`). All versions have to print the same checksum, and each is written to be as fast as its language allows: with vector instructions, its own compiler options, and data laid out for the cache. The results were measured on 2026-12-31, on one Linux machine with 32 threads and other work to do; they describe that machine and the compiler of that day.

**Protocol 2.1.0.** Two warm-up runs that do not count, then 30 timed runs, alternating between the languages; the median is used. The score is made of speed 40 %, memory 25 %, reliability 15 %, cycle time (compile and run once) 10 %, and lines of code 10 %. All programs pass, so reliability is 100 for everyone.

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

[`docs/REPORT.md`](../../docs/REPORT.md) has every single measurement.

How to read it:

- **Zig is the fastest; the native Super programs are fifth** at 75.04. In 13 of the twenty programs the two are within the noise of this busy machine, but Super's median is the higher one in 19, so Zig is ahead in nearly all of them. The largest gaps are in 14 (parsing HTTP requests, 2.1 times the time of the fastest), 10 (SHA-256, 1.8 times the time of the fastest) and 15 (a physics engine, 1.8 times the time of the fastest).
- **The row `super_jit` is not the compiler inside the virtual machine.** It measures `super run --jit`, which builds a native program with the C compiler, keeps it in a cache and starts that. This is also why its cycle time is so short: the protocol fills the cache first and counts no compile time for this row. The virtual machine and its just-in-time compiler are not part of this benchmark.
- **Super needs the fewest lines of the compiled languages**, and Python the fewest of all. Fast programs are longer than plain ones in every language.
- **The Super programs may not call host functions** for their work. A check (`LAW-BENCH-001`, E0504) enforces that.

One run on one machine is a data point, not a promise. For your own program, measure your own program.

### Measuring your own code

This harness throws away two warm-up runs, keeps the best of the next five, and prints the checksum with the time:

```super
use std.sys.time.{monotonic_ns}

+N = 200_000

+work(n: i64) : i64 {
    total = 0
    for i in 0..n { total += (i * i) % 1000 }
    total
}

+main() {
    best = 0
    checksum = 0
    for run in 0..7 {
        start = monotonic_ns()
        checksum = work(N)
        elapsed = monotonic_ns() - start
        if run >= 2 && (best == 0 || elapsed < best) { best = elapsed }
    }
    print("CHECKSUM={checksum}")
    print("best: {best / 1_000} µs")
}
```

The first line it prints is `CHECKSUM=92300000` on every machine; the second depends on yours. If you publish a number, write down the version of the source, the processor, the compiler and its flags, and how often you ran it.

# Part II — The Language, Topic by Topic

## 6. Bindings & numeric literals

A binding is a name, an optional type, and a value. There is no `let`: a new name on the left of `=` introduces a local. The type is inferred from the right-hand side unless you write it after the name.

```super
+MAX_CLIENTS = 65_536

+clamp_nonnegative(x: i64) : i64 {
    return 0 if x < 0
    x
}

+main() {
    host = "127.0.0.1"
    port: u16 = 8080
    retries = 3
    retries -= 1
    low, high = 10, 20
    low, high = high, low
    print("{host}:{port} retries={retries} low={low} high={high}")
    print("{clamp_nonnegative(-7)} {clamp_nonnegative(7)} {MAX_CLIENTS}")
}
```

```text
$ super run bindings.sr
127.0.0.1:8080 retries=2 low=20 high=10
0 7 65536
```

A few things to notice:

- A `+` in front of a declaration exports it from the module (`+MAX_CLIENTS`). It is not a plus sign.
- An integer without a type is an `i64`, a number with a decimal point an `f64`.
- `+=`, `-=`, `*=`, `/=` and `%=` change an existing variable. So do `&=`, `|=`, `^=`, `<<=`, `>>=` and `>>>=`, for bits.
- `low, high = high, low` works out all values on the right before it stores any of them, so exchanging two variables needs no third one.
- `return 0 if x < 0` returns only when the condition holds.

Numbers accept `_` between digits, and integers can be written in four bases:

```super
+MAX_CLIENTS = 65_536
+RATIO = 1.5e2

+main() {
    // integers: decimal, hex, binary, octal, with separators
    mask = 0xff_00
    bits = 0b1010
    perms = 0o644
    flags = mask | bits
    print("flags={flags} perms={perms} clients={MAX_CLIENTS}")

    // floats and explicit widths
    temp: f32 = 21.5
    scale = 2.5e-1
    print("temp={temp} scale={scale} ratio={RATIO}")

    // integer arithmetic truncates; float arithmetic does not
    a = 17
    b = 5
    print("{a / b} {a % b} {17.0 / 5.0} {a * 1.5}")

    // bitwise, shifts, comparisons, short-circuit logic
    print("{a & b} {a | b} {a ^ b} {~a}")
    print("{1 << 10} {1024 >> 3} {-8 >>> 1}")
    both = a > 10 && b < 5
    either = a > 10 || b < 5
    print("{both} {either}")
}
```

```text
$ super run literals.sr
flags=65290 perms=420 clients=65536
temp=21.5 scale=0.25 ratio=150
3 2 3.4 25.5
1 21 20 -18
1024 128 9223372036854775804
false true
```

Division of two integers cuts off the fraction (`17 / 5` is `3`, `-7 / 2` is `-3`). As soon as one side is a float, the result is a float (`17.0 / 5.0` is `3.4`). Dividing an integer by zero stops the program with a message. `>>` keeps the sign and `>>>` does not. `&&` and `||` look at the right side only if they need it.

The types `i8` to `u32` and `f32` say how much space a number takes in a list or a struct, and which numbers fit. A million elements of a `[u8]` take one megabyte in a native program, not eight. Arithmetic is always done with 64 bits, so `a * b` of two `u8` does not overflow. What you store has to fit: `level: u8 = 300` does not compile, and a number that is only known when the program runs is tested there. To keep the lowest bits, say so: `n & 0xff`. Results that do not fit into 64 bits wrap around.

From strongest to weakest, the operators bind in this order: calls, fields and indexes; `-x`, `!x`, `~x`, `@x`; `* / %`; `+ -`; shifts; comparisons; `& | ^`; `&&`; `||`; `..`; `?:`; assignment; `or`. Comparisons bind more tightly than `&`, so `flags & mask == mask` compares first. The type check catches that; write `(flags & mask) == mask`.

A name starts with a letter or `_` and goes on with letters, digits and `_`, all ASCII. Types and variants are written `LikeThis`, values and functions `like_this`. A name that starts with `_` says that you do not use it on purpose (Chapter 12).

## 7. Strings & interpolation

A text is written in double quotes and never changes; operations on it give a new text. `{…}` inside a text holds an expression, and its value is put there. That works for every value: an array shows as `[10, 20, 30]`, a map as `{http: 80, https: 443}` with its keys sorted, a struct as `User{id: 7, name: "Amina"}`. A type can choose its own text by declaring `Display` (Chapter 9).

Write a literal brace as `\{` and `\}`. A text inside the braces needs its quotes escaped, as in `"{names.join(\", \")}"`; often it reads better to store the value in a variable first.

A wrong escape is an error, so a typing mistake such as `"C:\temp\dir"` does not pass unnoticed:

| Escape | Meaning |
| --- | --- |
| `\n` `\r` `\t` | newline, carriage return, tab |
| `\0` | the character with code 0 |
| `\\` | a backslash |
| `\"` `\'` | a double or single quote |
| `\{` `\}` | a brace |
| `\xNN` | an ASCII character by two hex digits, `00` to `7F` |
| `\u{H…}` | a Unicode character by 1 to 6 hex digits (`\u{e9}`, `\u{1F600}`) |

For Windows paths and regular expressions there are **raw strings**, `r"…"`. They have no escapes and no `{…}`, and may span lines. If the text contains quotes, add `#` marks on both sides: `r#"say "hi""#`.

```super
use std.core.regex.{compile, is_match, regex_none}

+main() {
    path = r"C:\Users\admin\notes.txt"
    pattern = r"^\d+\.\d+$"
    quoted = r#"say "hi" \d+"#
    template = r"{not_interpolated}"
    println(path)
    println(pattern)
    println(quoted)
    println(template)
    num = compile(pattern) or regex_none()
    println(is_match(num, "3.14"))
}
```

```text
$ super run raw.sr
C:\Users\admin\notes.txt
^\d+\.\d+$
say "hi" \d+
{not_interpolated}
true
```

`print` and `println` do the same: they write the value and a line end. For output without a line end, or to standard error, use `std.io.stdio` (`stdout.write_str`, `eprint`, `eprintln`).

`+` joins two texts. A text plus a number is an error (E0201); write `"{n}"`.

`std.core.str` has the everyday tools: `trim`, `split`, `find`, `contains`, `starts_with`, `replace`, `to_upper`, `pad_left`, `repeat`, `to_i64` and more. Like every function, they can be called on the value: `line.trim()`.

```super
use std.core.str.{
    byte_len, char_count, chr, find, find_last, ord, pad_left, replace, split, starts_with,
    to_i64, to_upper, trim,
}

+main() {
    line = "  GET /users/42  "
    clean = line.trim()
    parts = clean.split(" ")
    print("{parts[0]} {parts[1]}")

    slash = parts[1].find_last("/")
    id = parts[1][slash + 1..parts[1].len()].to_i64() or 0
    print("id={id} get={clean.starts_with(\"GET\")} post={clean.find(\"POST\")}")

    print("{\"super\".to_upper()} {\"7\".pad_left(3, \"0\")} {\"a-b-c\".replace(\"-\", \"+\")}")
    print("next letter: {chr(ord(clean[0]) + 1)}")

    greeting = "Grüße"
    print("{greeting[2]} {greeting[1..3]} characters={greeting.char_count()} bytes={greeting.byte_len()}")
    print("braces: \{like this\}")
}

test "the last part of a path" {
    path = "/users/42"
    assert_eq(path[7..9].to_i64() or 0, 42)
    assert_eq("x".to_i64() or -1, -1)
}
```

```text
$ super run strings.sr
GET /users/42
id=42 get=true post=-1
SUPER 007 a+b+c
next letter: H
ü rü characters=5 bytes=7
braces: {like this}
```

```text
$ super test strings.sr
Finished  strings.sr: 2 assertion(s) passed
Finished  super test: 2 passed, 0 file(s) failed
```

- **Positions count characters.** `s[i]` is a text of one character, `s[a..b]` the characters from `a` up to but not including `b`, and `find` answers with such a position, or `-1`. If a bound lies outside the text, the slice simply ends there.
- **`len` and `byte_len` count bytes**, which is what files and protocols need. `char_count` counts characters. For ASCII text the numbers are equal.
- **`ord` and `chr`** turn a character into its code and back.
- **A conversion may fail.** `to_i64` gives a number or an error, and `or 0` supplies a value for the second case (Chapter 15).

A slice of a text is a value like any other. You may return it, store it, or send it to a task.

## 8. Arrays, slices, records, maps

An array holds elements one after the other, counted from 0. `[v; n]` makes an array with `n` copies of `v`. Braces make two kinds of values:

- `{host, port: 8080}` is a **record**, a small struct without a name. Its fields are the ones it is written with, `config.port` reads one, and a misspelled field is an error. A bare name stands for `name: name`.
- `{"ann": 31, [key]: value}` is a **map**. Its keys are texts or are computed, entries can be added and removed while the program runs, and `ages[key]` reads and writes one. `{}` is an empty map.

```super
+Point = {
    x: f64
    y: f64
}

+main() {
    scores = [10, 20, 30, 40]
    scores[2] = 35
    zeros = [0; 6]
    middle = scores[1..3]
    print("{scores} {zeros.len()} {middle}")

    // arrays grow and shrink in place
    @scores.push(50)
    @scores.insert(0, 5)
    last = @scores.pop() or 0
    @scores.sort_by(|a, b| => a > b)
    print("{scores} last={last}")
    print("{scores.contains(35)} {scores.index_of(99)} {scores.first() or 0}")

    // a map
    ages = {"ann": 31}
    who = "bob"
    ages[who] = 27
    print("{ages[who]} {ages[\"zoe\"] or 0} {ages.keys()} {ages.has(\"ann\")}")
    @ages.remove("ann")
    for name in ages { print("{name} is {ages[name]}") }

    // a record, and an array of structs
    host = "localhost"
    config = {host, port: 8080, tls: true}
    config.port = 8443
    path = [Point{x: 0.0, y: 0.0}, Point{x: 3.0, y: 4.0}]
    print("{config.host}:{config.port} {path[1].y}")

    for ["a", "b"] { print("{index}: {it}") }
}
```

```text
$ super run collections.sr
[10, 20, 35, 40] 6 [20, 35]
[40, 35, 20, 10, 5] last=50
true -1 40
27 0 ["ann", "bob"] true
bob is 27
localhost:8443 4
0: a
1: b
```

These methods need no import:

| On an array | |
|---|---|
| `len()`, `is_empty()` | how many elements |
| `first()`, `last()`, `find(f)`, `min_by(f)`, `max_by(f)` | an element, or `none` |
| `contains(x)`, `index_of(x)`, `position(f)`, `count(f)` | the two indexes are `-1` if there is none |
| `binary_search(x)` | the index in a sorted array, found quickly |
| `take(n)`, `skip(n)`, `take_while(f)`, `skip_while(f)` | a part of it, as a new array |
| `sorted()`, `sorted_by(f)`, `reversed()`, `unique()` | a changed copy |
| `partition(f)` | two arrays, `{yes, no}` |
| `chunks(n)`, `windows(n)`, `zip(ys)` | an array of arrays |
| `flat()`, `flat_map(f)` | one array out of many |
| `join(separator)` | a text |
| `@xs.push(x)`, `@xs.pop()`, `@xs.insert(i, x)`, `@xs.remove(i)` | change one element |
| `@xs.extend(ys)`, `@xs.truncate(n)`, `@xs.clear()` | change many |
| `@xs.swap(i, j)`, `@xs.reverse()`, `@xs.sort()`, `@xs.sort_by(f)` | change the order |

`f` is a function of one element, and an expression with `it` is enough: `scores.count(it > 20)` means `scores.count(|it| => it > 20)`. The function for `sort_by` and `sorted_by` takes two elements and says whether the first comes before the second. Maps have `keys`, `values`, `has`, `is_empty`, `len` and `@m.remove(key)`. A loop over a map gives the keys, in sorted order.

To collect values in lists by a key, take the list out of the map, add to it and put it back:

```super
by_length(words: [str]) : {str: [str]} {
    groups: {str: [str]} = {}
    for words {
        key = "{it.len()}"
        group = @groups.remove(key) or []
        @group.push(it)
        groups[key] = group
    }
    groups
}

test "words with the same length are together" {
    groups = by_length(["tea", "rice", "egg"])
    assert_eq(groups["3"] or [], ["tea", "egg"])
}
```

`groups[key] or []` in place of `remove` gives the same result. But then the map and `group` both hold the list, and every `push` copies it first.

An index outside the array stops the program with a message that names the index and the length. A slice, in contrast, ends at the end of the array. A slice is a value: `middle` above does not change when `scores` does.

Everything said in Chapter 2 holds here: `b = a` behaves like a copy, and an array inside a struct belongs to that struct.

For a grid, an array of rows works (`cells = [[0; cols]; rows]`, then `cells[r][c] = 5`). One flat array with `cells[r * cols + c]` keeps all numbers next to each other in memory and is the better choice for large grids.

## 9. Structs, methods, `@self`

A struct is a named record. Its fields have types and may have a default value (`balance: f64 = 0.0`), which is used when a construction leaves the field out. A default may be any expression with the names of its file, and is worked out each time. The fields lie in memory in the order in which you write them, laid out as a C compiler would do it.

Fields and methods are public. A `-` in front makes one private to its module; the `test` blocks of the same file may still use it.

Methods stand inside the braces. `self` is the value, `@self` the place of the caller, so the first line of a method says whether it changes the value. You build a struct with its name, `Account{…}`, or with `.{…}` where the type is known already: a return type, a parameter, a typed binding. A bare name takes the value of the variable with that name:

```super
+Account = {
    id: i64
    owner: str
    balance: f64
    active: bool
    -token: str

    deposit(@self, amount: f64) : f64 {
        self.balance += amount
        self.balance
    }

    withdraw(@self, amount: f64) : f64 {
        self.balance -= amount
        self.balance
    }

    summary(self) : str  => "{self.owner}#{self.id} holds {self.balance}"

    is_rich(self) : bool  => self.balance >= 1000.0

    -fingerprint(self) : str  => "{self.id}:{self.token}"
}

+open_account(id: i64, owner: str) : Account  => .{id, owner, balance: 0.0, active: true, token: "t-{id}"}

+main() {
    acct = open_account(7, "Amina")
    @acct.deposit(1250.0)
    left = @acct.withdraw(200.0)
    print("{acct.summary()} (left={left})")
    rich = acct.is_rich()
    print("rich={rich} active={acct.active}")
}

test "deposits and withdrawals mutate in place" {
    acct = open_account(1, "Noor")
    assert_eq(@acct.deposit(100.0), 100.0)
    assert_eq(@acct.withdraw(30.0), 70.0)
    assert_eq(acct.balance, 70.0)
}

test "tests may read private fields" {
    acct = open_account(9, "Bo")
    assert_eq(acct.token, "t-9")
    assert_eq(acct.fingerprint(), "9:t-9")
}
```

```text
$ super run account.sr
Amina#7 holds 1050 (left=1050)
rich=true active=true
```

```text
$ super test account.sr
Finished  account.sr: 5 assertion(s) passed
Finished  super test: 5 passed, 0 file(s) failed
```

`@acct.deposit(1250.0)` has the `@` because `deposit` takes `@self`; `acct.summary()` does not need it.

### Private means private to the file

Here `vault.sr` keeps the token to itself, and a second file in the same directory tries to read it:

```super
// vault.sr
+Account = {
    id: i64
    owner: str
    -token: str

    badge(self) : str  => "{self.owner}#{self.id}:{self.token}"
}

+open_account(id: i64, owner: str) : Account  => .{id, owner, token: "t-{id}"}

test "the defining module may read -token" {
    acct = open_account(1, "Amina")
    assert_eq(acct.token, "t-1")
}
```

```super
// leak_broken.sr, next to vault.sr
// super check: error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
use vault.{Account, open_account}

+main() {
    acct = open_account(7, "Amina")
    stolen = acct.token
    print("{stolen}")
}
```

```text
$ super check leak_broken.sr
error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
 --> leak_broken.sr:7:14
  |
7 |     stolen = acct.token
  |              ^^^^^^^^^^
  = help: private fields are visible only in this module and `test` blocks; see the struct declaration
```

The second file has to use what the module offers instead:

```super
// leak_fixed.sr, next to vault.sr
use vault.{Account, open_account}

+main() {
    acct = open_account(7, "Amina")
    print(acct.badge())
    print("{acct.owner}")
}
```

```text
$ super run leak_fixed.sr
Amina#7:t-7
Amina
```

### Traits, declared on the type

A trait is a list of methods. A type that has them says so after its name, and writes the methods in its body:

```super
+Widget = trait {
    paint(self) : str
}

+Pin: Widget = {
    label: str
    paint(self) : str => "[{self.label}]"
}

+Tab: Widget = {
    number: i64
    paint(self) : str => "<{self.number}>"
}

+draw(w: Widget) : str => "drawing {w.paint()}"

+main() {
    print(draw(Pin{label: "new"}))
    for w in [Pin{label: "a"}, Tab{number: 4}] { print(draw(w)) }
}
```

```text
$ super run widgets.sr
drawing [new]
drawing [a]
drawing <4>
```

A parameter with a trait as its type accepts every type that declares it. A trait that the module does not know, a missing method, or a method with other parameters than the trait asks for is E0203. A sum type (Chapter 10) can declare traits in the same way.

A trait can also bring methods along. One that has a body is there for every type that declares the trait and does not write its own:

```super
Shape = trait {
    area(self) : f64
    describe(self) : str => "covers {self.area()}"
}

Square: Shape = {
    side: f64
    area(self) : f64 => self.side * self.side
}

Dot: Shape = {
    area(self) : f64 => 0.0
    describe(self) : str => "a dot"
}

+main() {
    print(Square{side: 2.0}.describe())
    print(Dot{}.describe())
}
```

```text
$ super run shapes.sr
covers 4
a dot
```

And a trait can have types as parameters, like the functions and types of Chapter 11: `Container[T] = trait { first(self) : T? }` is declared by `Stack[T]: Container[T] = { … }`.

### Types and constants of a type

A container of texts gives texts, a container of numbers gives numbers. A trait can leave that open and ask every type to say it. `Item: type` asks for a type, `LIMIT: i64` for a constant:

```super
Container = trait {
    Item: type
    LIMIT: i64 = 100

    count(self) : i64
    at(self, i: i64) : Item
    room(self) : i64 => self.LIMIT - self.count()
}

Names: Container = {
    Item: type = str
    items: [str]

    count(self) : i64 => len(self.items)
    at(self, i: i64) : str => self.items[i]
}

Stack[T]: Container = {
    Item: type = T
    LIMIT = 8
    items: [T] = []

    count(self) : i64 => len(self.items)
    at(self, i: i64) : T => self.items[i]
}

last[C: Container](of: C, or_else: C.Item) : C.Item {
    if of.count() == 0 { return or_else }
    of.at(of.count() - 1)
}

+main() {
    names = Names{items: ["Amina", "Omar"]}
    print("{last(names, \"nobody\")}, room for {names.room()}")
    stack = Stack[i64]{items: [3, 4]}
    print("{last(stack, 0)}, room for {stack.room()} of {Stack[i64].LIMIT}")
    first: Names.Item = names.at(0)
    print(first)
}
```

```text
$ super run containers.sr
Omar, room for 98
4, room for 6 of 8
Amina
```

- Inside the trait and the type, the name alone is enough: `at(self, i: i64) : Item`. Elsewhere the type stands before it: `Names.Item`, `Stack[i64].LIMIT`. In a function with type parameters (Chapter 11) that is the parameter: `C.Item`, `C.LIMIT`.
- `LIMIT: i64 = 100` is a default, as a method with a body is. `Names` says nothing and has 100. `Item: type = i64` works in the same way, and `Item: type + Ord` accepts only types that can be ordered.
- They belong to the type, not to its values. Nothing of them is stored, and `print(names)` does not show them.
- A constant stays what it is: `Stack[i64].LIMIT = 9` is an error (E0301). Copy it into a variable if you want to count down from it.
- Names must differ. A type with a field `limit` and a constant `limit` is refused (E0203).
- A type can have both without a trait: with `TICKS = 60` in `Clock`, `Clock.TICKS` is 60.
- A parameter that takes any container has to say of what: `show(c: Container[str])`. In `f[C: Container[str]](c: C)`, `C.Item` is then `str`.

### A trait for a type that exists already

Often the type is in one file, or in a library, and the trait in another. `extend` brings them together:

```super
User = { name: str }

Loud = trait {
    shout(self) : str
    twice(self) : str => "{self.shout()} {self.shout()}"
}

User: Loud = extend {
    shout(self) : str => self.name + "!"
}

+main() {
    print(User{name: "Amina"}.twice())
}
```

```text
$ super run loud.sr
Amina! Amina!
```

The extension may stand in any file. It has no `+`: once its file is a part of the program, every `User` has the trait, everywhere. It adds methods, types and constants, but no fields, and it works for structs and sum types, not for `i64` or `str`. If two files give `User` the same trait, that is E0203.

### Traits of the language

Some traits belong to the language. Declare one of them, and your type works with the operator or function that goes with it. They need no import:

| Trait | Method | What uses it |
|---|---|---|
| `Display` | `display(self) : str` | `"{x}"`, `print(x)` |
| `Debug` | `debug(self) : str` | the text of `x` inside a list or a struct |
| `Eq` | `eq(self, other) : bool` | `==`, `!=`, `contains`, `index_of` |
| `Ord` | `cmp(self, other) : i64` | `<`, `<=`, `>`, `>=`, `sort`, `min`, `max` |
| `Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not` | `add`, `sub`, … | the operators; `sum` and `product` |
| `Index` | `index(self, key)` | `x[key]` |
| `Iter` | `next(@self)` | `for n in x`, pipelines (Chapter 13) |
| `Error` | `message(self) : str` | `fail x` |
| `Hash` | `hash(self) : i64` | keys of `HashMap` and `Set` |
| `Drop` | `drop(@self)` | the end of a value |

What a type declares holds wherever its values are, also inside lists and structs:

```super
+User: Eq, Ord, Display = {
    id: i64
    name: str

    eq(self, other: User) : bool => self.id == other.id
    cmp(self, other: User) : i64 => self.id - other.id
    display(self) : str => "#{self.id} {self.name}"
}

+main() {
    users = [User{id: 2, name: "Bo"}, User{id: 1, name: "Al"}]
    renamed = User{id: 2, name: "Bobby"}
    print("{users.contains(renamed)} {[users[0]] == [renamed]}")
    @users.sort()
    print(users)
    print({newest: users.max()})
}
```

```text
$ super run users.sr
true true
[#1 Al, #2 Bo]
{newest: #2 Bo}
```

An operator is a call of its method. A type may have several of one name, and the value on the right selects one. `+=` and its relatives use the same methods:

```super
Vec2: Add, Mul = {
    x: f64
    y: f64

    add(self, other: Vec2) : Vec2 => .{x: self.x + other.x, y: self.y + other.y}
    mul(self, by: f64) : Vec2 => .{x: self.x * by, y: self.y * by}
    mul(self, other: Vec2) : f64 => self.x * other.x + self.y * other.y
}

+main() {
    speed = Vec2{x: 3, y: 4}
    place = Vec2{x: 0, y: 1}
    place += speed * 2.0
    print(place)
    print(speed * speed)
}
```

```text
$ super run moving.sr
Vec2{x: 6, y: 9}
25
```

Without `Eq`, two structs are equal when all their fields are. If a type has a method that looks like one of these but does not declare the trait, the compiler asks you to declare it (E0204).

`Drop` is about the end of a value. Super has no garbage collector and no `free`: a value goes away when its last holder does, at a moment you can read off the program. A type that declares `Drop` says what else happens then:

```super
Door: Drop = {
    name: str
    drop(@self) { print("{self.name} closed") }
}

visit() {
    _front = Door{name: "front"}
    _back = Door{name: "back"}
    print("inside")
}

+main() {
    visit()
    print("outside")
}
```

```text
inside
back closed
front closed
outside
```

Each value is dropped exactly once, however many variables, lists or function values shared it. The variables of a block go in reverse order, also when `return`, `break` or an error leaves the block early.

The standard library uses this for everything that has to be closed. Files, sockets, database connections and the terminal close themselves, and a `Secret` is overwritten. `close()` is there for closing earlier. A bare file descriptor that you copied out of such a value (`conn.fd`) keeps nothing open.

## 10. Sum types & `when`

A sum type lists the shapes a value can have. Each one, called a *variant*, may carry data of its own:

```super
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)

    label(self) : str {
        when self {
            Status.Pending => "pending"
            Status.Paid { amount } => "paid {amount}"
            Status.Failed { reason } => "failed: {reason}"
        }
    }
}

+main() {
    all = [Status.Pending, Status.Paid(49.95), Status.Failed("card expired")]
    for s in all { print(s.label()) }
    print(all)
    print(all[1] == Status.Paid(49.95))
}
```

```text
$ super run status.sr
pending
paid 49.95
failed: card expired
[Status.Pending, Status.Paid{amount: 49.95}, Status.Failed{reason: "card expired"}]
true
```

You build a variant with `Status.Paid(49.95)`. `when` looks at the variant and runs the matching arm; `{ amount }` takes the data out, and `{ amount: a }` takes it out under another name. The value of the arm is the value of the `when`, so `label = when s { … }` works too. Methods go into the braces after the variants.

A `when` on a sum has to name every variant, or have an `else`. So if you add a variant next month, the compiler shows you each place that has to deal with it:

```super
// super check: error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}

+fee(s: Status) : f64 {
    when s {
        Status.Pending => 0.0
        Status.Paid { amount } => amount * 0.02
    }
}
```

```text
$ super check fee_broken.sr
error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
 --> fee_broken.sr:9:5
  |
9 |     when s {
  |     ^^^^^^^^
  = help: cover every variant, or add an `else => …` arm
```

A sum is the right type for something that goes through stages. An amount exists only once an order is paid, and a reason only if it failed; no field has to stay empty in between. `advance` allows one step, from `Pending` to another variant, and refuses everything else:

```super
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}

+Order = {
    id: i64
    status: Status = Status.Pending

    settle(@self, amount: f64) : bool! {
        when self.status {
            Status.Pending => {
                self.status = amount > 0.0 ? Status.Paid(amount) : Status.Failed("nothing paid")
                true
            }
            else => fail "order {self.id} is settled already"
        }
    }
}

+main() {
    a = Order{id: 1}
    b = Order{id: 2}
    @a.settle(250.0) or false
    @b.settle(0.0) or false
    print("{a}")
    print("{b}")
    @a.settle(10.0) or err { print("refused: {err}") }
}

test "a settled order stays as it is" {
    order = Order{id: 3}
    @order.settle(10.0) or false
    #assert_err(@order.settle(99.0))
    assert_eq(order.status, Status.Paid(10.0))
}
```

```text
$ super run order_flow.sr
Order{id: 1, status: Status.Paid{amount: 250}}
Order{id: 2, status: Status.Failed{reason: "nothing paid"}}
refused: order 1 is settled already
```

```text
$ super test order_flow.sr
Finished  order_flow.sr: 2 assertion(s) passed
Finished  super test: 2 passed, 0 file(s) failed
```

`when` also works with conditions. The value is called `it`, the arms are tried from top to bottom, and `else` takes the rest; `_` means the same. An arm may leave the function or the loop: `0 => return`, `it < 0 => fail "negative"`, `1 => continue`.

```super
+grade(points: i64) : str {
    when points {
        100 => "perfect"
        it >= 50 => "passed"
        else => "failed"
    }
}

+main() {
    for [100, 72, 10] { print(grade(it)) }
}
```

```text
$ super run grade.sr
perfect
passed
failed
```

An arm can serve several cases. `|` puts alternatives next to each other, and a range such as `2..500` takes every number in it but the last:

```super
+Zone = {
    Local
    Island
    Abroad(km: i64)
}

+cost(grams: i64, zone: Zone) : i64 {
    base = when grams {
        0 | 1 => 0
        2..500 => 3
        500..2000 => 6
        else => 6 + grams / 1000
    }
    base + when zone {
        Zone.Local | Zone.Island => 0
        Zone.Abroad { km } => km / 100
    }
}

+main() {
    print(cost(300, Zone.Island))
    print(cost(2500, Zone.Abroad(1400)))
}
```

```text
$ super run shipping.sr
3
22
```

Alternatives may take data out as well, if all of them give the same names: `Shape.Circle { r } | Shape.Ball { r } => r`.

A variant without data also stands for its number, counted from 0, where an integer is expected. The HTTP library uses that to number routes.

## 11. Functions, methods and function values

A function needs no keyword. `=>` gives one whose body is a single expression. With braces it has statements, and the last expression is the result; `return` leaves earlier.

A parameter without a type, or with the type `_`, accepts every value. The compiler checks and compiles the function for the types it is called with, so `pair_sum(2, 3)` and `pair_sum(1.5, 2.0)` below become two functions in a native program. When a signature has to say that two places have the same type, give the type a name: that is the section *Types as parameters* below.

A parameter written `#n` has to be known while the program is compiled. And if every argument is a variable, or a constant of the file, with the name of its parameter, a single `.` stands for all of them:

```super
use std.math.core.{sqrt}

+square(x: f64) => x * x

+distance(x1: f64, y1: f64, x2: f64, y2: f64) : f64 {
    dx = x2 - x1
    dy = y2 - y1
    sqrt(dx * dx + dy * dy)
}

+fib(n: i64) : i64 {
    return n if n < 2
    fib(n - 1) + fib(n - 2)
}

+pair_sum(a, b) => a + b

+add_n(#n: i64, x: i64) : i64 => x + #n

+spawn_wave(count: i64, speed: f64) : f64 => count * speed

+main() {
    print("{square(3.0)} {distance(0.0, 0.0, 3.0, 4.0)} {fib(20)}")
    print("{pair_sum(2, 3)} {pair_sum(1.5, 2.0)} {pair_sum(\"a\", \"b\")}")
    print(add_n(5, 10))
    count = 20
    speed = 1.5
    print(spawn_wave(.))
}

test "one function, several types" {
    assert_eq(pair_sum(2, 3), 5)
    assert_eq(pair_sum(1.5, 2.0), 3.5)
}
```

```text
$ super run functions.sr
9 5 6765
5 3.5 ab
15
30
```

```text
$ super test functions.sr
Finished  functions.sr: 2 assertion(s) passed
Finished  super test: 2 passed, 0 file(s) failed
```

### Types as parameters

`largest[T: Ord](items: [T]) : T?` below takes a list of anything that has an order, and gives one of its items. `T` stands for the type of the items. Each call finds it from its arguments, so the result of `largest([3, 9, 4])` is an `i64?`, not a value of unknown type. `[T]` is the type of a list, `{str: T}` that of a map from text.

A type can have such parameters too. `Stack[str]` and `Stack[i64]` are two types made from one text:

```super
/// The largest item, if there is one.
+largest[T: Ord](items: [T]) : T? {
    if len(items) == 0 { return none }
    best = items[0]
    for items { if it > best { best = it } }
    best
}

/// What is put in last comes out first.
+Stack[T] = {
    -items: [T] = []

    push(@self, item: T) { @self.items.push(item) }
    pop(@self) : T? => @self.items.pop()
    size(self) : i64 => len(self.items)
}

+Tree[T] = {
    Empty
    Node(left: Tree[T], value: T, right: Tree[T])

    count(self) : i64 => when self {
        Tree.Node { left, value: _, right } => left.count() + 1 + right.count()
        else => 0
    }
}

+insert[T: Ord](tree: Tree[T], new: T) : Tree[T] => when tree {
    Tree.Node { left, value, right } => {
        if new < value { return Tree.Node(insert(left, new), value, right) }
        Tree.Node(left, value, insert(right, new))
    }
    else => Tree.Node(Tree.Empty, new, Tree.Empty)
}

+main() {
    print("{largest([3, 9, 4])} {largest([\"pear\", \"plum\"])}")

    names = Stack[str]{}
    @names.push("Amina")
    @names.push("Omar")
    print("{@names.pop() or \"nobody\"}, {names.size()} left")

    tree: Tree[i64] = Tree.Empty
    for [5, 2, 8] { tree = insert(tree, it) }
    print("{tree.count()} nodes")
}

test "an empty list has no largest item" {
    none_yet: [i64] = []
    assert_eq(largest(none_yet), none)
}
```

```text
$ super run generic.sr
9 plum
Omar, 1 left
3 nodes
```

- After the colon stand the traits that the type has to declare, joined with `+`: `T: Ord + Display`. The body may do with a `T` only what they allow. Without `Ord`, `it > best` is an error, whether or not somebody uses the function; and `largest` of a type that does not declare `Ord` is an error at the call (E0203). `==` and `"{x}"` work with every type.
- `insert(tree, 5)` finds its `T` as well, because `tree` is a `Tree[i64]`. Where no argument shows the type, write it at the call: for a function `empty[T]() : Stack[T]`, that is `empty[i64]()`.
- Where the type is known, a case needs no arguments: `tree: Tree[i64] = Tree.Empty`. In `tree == Tree.Empty` the other side says it.
- Such a function is a value like any other: `xs.map(twice)`. With `xs.map(twice[i64])` the compiler knows what comes out.
- Nothing of this is left when the program runs. The compiler makes a function or type for every type that is used, as if you had written them by hand.

### `f(x)` and `x.f()` are the same call

What belongs to a value is best written as its method. A function without such an owner can still be called with a dot: `x.f(a)` means `f(x, a)`. That works for numbers, texts, arrays and structs, and it lets a chain of steps be read from left to right:

```super
+Account = {
    id: i64
    balance: f64

    discount(@self, percent: f64) : f64 {
        self.balance -= self.balance * percent / 100.0
        self.balance
    }

    label(self) : str  => "account {self.id}"
}

+double(n: i64) => n * 2
+inc(n: i64) => n + 1

+add_tax(amount: f64) => amount * 1.14

+main() {
    // a free function on a number reads like a method
    chained = 3.double().inc().double()
    print("{chained} {double(inc(double(3)))}")

    acct = Account{id: 1, balance: 200.0}
    print(acct.label())

    // `@` in front of the receiver forwards a mutable borrow
    net = @acct.discount(10.0)
    gross = net.add_tax()
    print("net={net} gross={gross} stored={acct.balance}")
}

test "receiver syntax and call syntax are the same call" {
    assert_eq(3.double(), double(3))
    assert_eq(10.0.add_tax(), add_tax(10.0))
}
```

```text
$ super run ufcs.sr
14 14
account 1
net=180 gross=205.2 stored=180
```

If a struct has a method with that name, the method is taken, also where only the running program knows that the value is such a struct. Otherwise a function is taken whose first parameter accepts the value. (Some books call this *uniform function call syntax*, UFCS.)

### Function values

`|x| => x * 2` is a function without a name; `|x| { … }` has statements, and `|| { … }` has no parameters. The name of a function is a value, too. You can store such values, pass them on and return them:

```super
+twice(f, x) => f(f(x))

+adder(n: i64) => |x| => x + n

+main() {
    double = |x| => x * 2
    print("{double(4)} {twice(double, 3)}")

    add_ten = adder(10)
    print(add_ten(5))

    names = ["bo", "amina", "al"]
    @names.sort_by(|a, b| => a.len() < b.len())
    print(names)
}
```

```text
$ super run values_of_functions.sr
8 12
15
["bo", "al", "amina"]
```

A function value takes a copy of the local variables it mentions, at the moment it is made. That is why `add_ten` still knows its `n` after `adder` has returned. It is also why it cannot change a local variable around it; Chapter 12 shows the error (E0306) and what to do instead. The braces of `for`, `if` and `when` are not function values. They work on the variables themselves.

### Several functions with one name

Functions may share a name if they differ in the number or the types of their parameters. The call decides. A parameter with a type of its own wins over one with a trait, and that one wins over `_`:

```super
+describe(x: i64) : str => "the number {x}"
+describe(x: str) : str => "the text {x}"
+describe(x: _) : str => "something else: {x}"

#symmetric
+mix(a: i64, b: f64) : f64 => a.to_float() + b

+main() {
    print(describe(4))
    print(describe("four"))
    print(describe([4]))
    print("{mix(1, 0.5)} {mix(0.5, 1)}")
}
```

```text
$ super run families.sr
the number 4
the text four
something else: [4]
1.5 1.5
```

`#symmetric` adds the function with its two parameters exchanged. If two functions fit a call equally well, that is E0205; two functions with the same parameters are E0206.

To decide by two sums at once, `when` takes several values:

```super
Shape = {
    Circle(r: f64)
    Rect(w: f64, h: f64)
    Dot
}

+meets(a: Shape, b: Shape) : str {
    when (a, b) {
        (Shape.Circle, Shape.Circle) => "compare the distance with both radii"
        (Shape.Circle, Shape.Rect) => "find the nearest point of the rectangle"
        (Shape.Rect, Shape.Circle) => "the same, the other way round"
        else => "something with dots, or two rectangles"
    }
}

+main() {
    print(meets(Shape.Rect(2.0, 1.0), Shape.Circle(1.0)))
    print(meets(Shape.Dot, Shape.Circle(1.0)))
}
```

```text
$ super run pairs.sr
the same, the other way round
something with dots, or two rectangles
```

Each place in the brackets may also be `_`, a value or a condition. `Shape.Circle` takes every circle, `Shape.Circle(1.0)` only one that is equal to it:

```super
Shape = {
    Circle(r: f64)
    Dot
}

+size(shape: Shape, zoom: i64) : str {
    when (shape, zoom) {
        (Shape.Circle(1.0), 1) => "the unit circle"
        (Shape.Circle, zoom > 100) => "too close to see all of it"
        (Shape.Circle { r }, _) => "a circle of {r * zoom}"
        else => "a dot"
    }
}

+main() {
    print(size(Shape.Circle(1.0), 1))
    print(size(Shape.Circle(1.5), 2))
    print(size(Shape.Circle(1.5), 200))
}
```

```text
$ super run sizes.sr
the unit circle
a circle of 3
too close to see all of it
```

Where all values are sums, the arms have to cover every combination of their cases, or there is an `else`. If one is forgotten, E0202 names it: ``non-exhaustive `when`; missing `(Rect, Dot)` ``.

If the type of a value is only known when the program runs, the arms can be types and traits:

```super
Named = trait {
    name(self) : str
}

Coin = { cents: i64 }

Dog: Named = {
    name(self) : str => "Rex"
}

+describe(thing: _) : str {
    when thing {
        Coin => "{thing.cents} cents"
        Named => "it is called {thing.name()}"
        else => "no idea"
    }
}

+main() {
    print(describe(Coin{cents: 50}))
    print(describe(Dog{}))
    print(describe(3))
}
```

```text
$ super run things.sr
50 cents
it is called Rex
no idea
```

## 12. Changes, tasks and names: E0301 to E0401

This chapter goes through the messages that have to do with changing values and with names nobody uses. Each has a number that stays the same, points at a place, and says what to do. Appendix B lists all of them.

**E0301: a change without `@`.** Chapter 3 showed this for a function. A method that takes `@self` is no different:

```super
// super check: error[E0301]: cannot mutate without `@`
+Counter = {
    hits: i64

    bump(@self) : i64 {
        self.hits += 1
        self.hits
    }
}

+main() {
    counter = Counter{hits: 1}
    n = counter.bump()
    print("{n}")
}
```

```text
$ super check method_broken.sr
error[E0301]: cannot mutate without `@`
  --> method_broken.sr:13:9
   |
13 |     n = counter.bump()
   |         ^^^^^^^
   = help: prefix the in-place argument with `@`, e.g. `@u.discount(...)`
```

The repair is what the message says, `n = @counter.bump()`. You get the same number if what follows `@` is not a place, as in `for @make_list() { … }`.

**E0302: two tasks change the same variable.** A task (Chapter 14) runs beside the others. If two of them could change `counts` at the same time, the result would depend on luck:

```super
// super check: error[E0302]: cannot capture `@counts` mutably in multiple spawned tasks in the same scope
+bump(@cells, slot: i64) : i64 {
    cells[slot] += 1
    cells[slot]
}

+main() {
    counts = [0; 4]
    scope {
        a = spawn bump(@counts, 0)
        b = spawn bump(@counts, 1)
        x = await a
        y = await b
        print("{x} {y}")
    }
    print("first={counts[0]}")
}
```

```text
$ super check spawn_broken.sr
error[E0302]: cannot capture `@counts` mutably in multiple spawned tasks in the same scope
  --> spawn_broken.sr:11:13
   |
11 |         b = spawn bump(@counts, 1)
   |             ^^^^^^^^^^^^^^^^^^^^^^
   = help: wrap `@counts` with `shared(...)` for cross-task mutation, or pass it immutably
```

Usually the best answer is to give each task its own part of the work and to put the results together at the end:

```super
+count_range(lo: i64, hi: i64) : i64 {
    n = 0
    for lo..hi { n += it }
    n
}

+main() {
    scope {
        left = spawn count_range(0, 50)
        right = spawn count_range(50, 100)
        total = (await left) + (await right)
        print("total={total}")
    }
}

test "disjoint ranges add up" {
    assert_eq(count_range(0, 50) + count_range(50, 100), 4950)
}
```

```text
$ super run spawn_fixed.sr
total=4950
```

If tasks really have to change one thing together, use a `shared` cell or send the changes through a channel. That goes for a `state` of the module too: each task has a copy of its own, and changing it there is also E0302.

**E0306: a change that would be lost.** A function value and a task have copies of the local variables they mention. A change to such a copy would reach nobody:

```super
// super check: error[E0306]: this changes a copy of `total`, and the change is lost
+main() {
    total = 0
    add = |n| { total += n }
    add(2)
    add(3)
    print(total)
}
```

```text
$ super check lost_broken.sr
error[E0306]: this changes a copy of `total`, and the change is lost
 --> lost_broken.sr:4:17
  |
4 |     add = |n| { total += n }
  |                 ^^^^^
  = help: function values and tasks capture copies; return the new value, loop with `for`, or keep `total` in a `shared` cell
```

There are three repairs. A `for` loop works on the variables themselves, so most such functions are better written as a loop. A function can return the new value, and the caller stores it. And a `shared` cell is reached, not copied:

```super
+main() {
    total = 0
    for [2, 3] { total += it }
    print(total)

    cell = shared 0
    add = |n| { @cell += n }
    add(2)
    add(3)
    print(cell.load())
}
```

```text
$ super run lost_fixed.sr
5
5
```

**E0401: a place cannot be kept.** `@` means a place for the length of one call. So a function may not hand out the place of a `state`, which would let any other file change it without a trace:

```super
// super check: error[E0401]: the place `@world` cannot be returned or stored
state world = [0; 4]

+peek(flag: bool) {
    if flag {
        return @world
    }
    0
}

+main() {
    view = peek(true)
    print("{view}")
}
```

```text
$ super check escape_broken.sr
error[E0401]: the place `@world` cannot be returned or stored
 --> escape_broken.sr:6:9
  |
6 |         return @world
  |         ^^^^^^^^^^^^^
  = help: use its value: `world` without the `@`
```

Offer a function that makes the change, and give out values. `world` without the `@` is a value, also for a whole array or map; the caller then has its own:

```super
state world = [0; 4]

+snapshot() => world

+bump(slot: i64) { world[slot] += 1 }

+main() {
    bump(1)
    bump(3)
    mine = snapshot()
    mine[0] = 99
    print("{mine} {world}")
}
```

```text
$ super run escape_fixed.sr
[99, 1, 0, 1] [0, 1, 0, 1]
```

This is the only rule of its kind. Slices, rows of nested arrays, struct values and what a function value holds may go anywhere.

**E0303 and E0304: a name that nobody uses.** An unused variable or parameter is a warning in `super check` and `super build`, and the program still runs. `super build --release` treats it as an error:

```super
// super check warns: warning[E0303]: unused variable 'ratio'
+area(width: f64, height: f64, scale: f64) : f64 {
    ratio = 0.5
    width * height
}

+main() {
    print("{area(2.0, 3.0, 1.0)}")
}
```

```text
$ super check unused_broken.sr
warning[E0303]: unused variable 'ratio'
 --> unused_broken.sr:3:5
  |
3 |     ratio = 0.5
  |     ^^^^^^^^^^^
  = help: prefix it with an underscore: `_ratio`
warning[E0304]: unused parameter 'scale'
 --> unused_broken.sr:2:32
  |
2 | +area(width: f64, height: f64, scale: f64) : f64 {
  |                                ^^^^^^^^^^
  = help: prefix it with an underscore: `_scale`
```

Often such a name is a change that was only half made. If it is there on purpose, start it with `_`.

## 13. Loops, pipelines and `par`

`for` goes through an array, a range, a map, a channel, or a value whose type declares `Iter`. In its body, `it` is the element and `index` its position. In nested loops it is clearer to name the element, `for row in 0..h`. `for @xs` changes the elements in place. `while` repeats as long as a condition holds, `loop` until something leaves it. `break` and `continue` may carry a condition at the end of the line:

```super
+main() {
    scores = [10, 20, 30, 40]

    // implicit `it` and `index`
    for scores { print("{index}: {it}") }

    // mutate in place with `@`
    for @scores { it += 5 }
    print("after: {scores[0]} {scores[3]}")

    // ranges are half-open; named binders help nested loops
    cells = [0; 6]
    for row in 0..2 {
        for col in 0..3 { cells[row * 3 + col] = row * 10 + col }
    }
    print("cells: {cells[0]} {cells[2]} {cells[3]} {cells[5]}")

    // index loops are the shape the optimizer knows best
    squares = [0; 5]
    for i in 0..len(squares) { squares[i] = i * i }
    print("squares: {squares[4]}")

    // while, loop, break, continue (with postfix guards)
    n = 0
    for i in 0..10 {
        continue if i % 2 == 0
        break if i > 7
        n += i
    }
    w = 1
    while w < 100 { w *= 3 }
    spins = 0
    loop {
        spins += 1
        break if spins == 4
    }
    print("n={n} w={w} spins={spins}")
}
```

```text
$ super run loops.sr
0: 10
1: 20
2: 30
3: 40
after: 15 45
cells: 0 2 10 12
squares: 16
n=16 w=243 spins=4
```

A range does not include its end: `0..5` gives 0 to 4. Everywhere else it behaves like the list of its integers: `(2..6)[1]` is 3, `(0..3) == [0, 1, 2]` is true, and a range that you change, for example with `push`, is an ordinary list from then on.

`for @cells` puts the elements back when it ends. So the body may change `it`, but not `cells` itself; `@cells.push(1)` in there is E0306. An inner loop has its own `it`, so name the outer element if you need it inside.

### Pipelines

A pipeline says what happens to each element, and what to make of all of them:

```super
+User = {
    name: str
    age: i64
}

+main() {
    values = [3, -1, 4, -1, 5, -9, 2, 6]
    print("{values.sum()} {values.min()} {values.max()}")
    print(values.keep(it > 0).map(it * 10))
    print(values.map(it * it).sum())
    print("{values.any(it < 0)} {values.all(it < 0)}")
    print(values.reduce(1, it > 0 ? acc * it : acc))
    print((1..11).keep(it % 2 == 1).sum())

    users = [User{name: "Bo", age: 31}, User{name: "Al", age: 17}, User{name: "Amina", age: 45}]
    print(users.keep(it.age >= 18).map(it.name))
    print(users.map(it.name).group_by(it.len()))
}

test "a pipeline and its loop agree" {
    values = [1, 2, 3, 4]
    by_hand = 0
    for values { by_hand += it * it }
    assert_eq(values.map(it * it).sum(), by_hand)
}
```

```text
$ super run pipelines.sr
9 -9 6
[30, 40, 50, 20, 60]
173
true false
720
25
["Bo", "Amina"]
{2: ["Bo", "Al"], 5: ["Amina"]}
```

```text
$ super test pipelines.sr
Finished  pipelines.sr: 1 assertion(s) passed
Finished  super test: 1 passed, 0 file(s) failed
```

The steps are `map` and `keep`; the endings are `sum`, `product`, `min`, `max`, `mean`, `any`, `all`, `group_by` and `reduce`. Without an ending you get an array. In a step, `it` is the element and `index` its position; a function works as well, `values.map(double)`. In `reduce(start, …)`, `acc` is the result so far.

One element goes through all steps before the next one starts, so no arrays are made in between. `any` and `all` stop at the first element that decides the answer.

A type of your own can be added up too, if it declares `Add`; `product` asks for `Mul`. There is no zero for such a type, so the result is a `T?`, and `none` for an empty list:

```super
+Money: Add, Display = {
    cents: i64

    add(self, other: Money) : Money => .{cents: self.cents + other.cents}
    display(self) : str => "{self.cents} cents"
}

+main() {
    bill = [Money{cents: 1250}, Money{cents: 399}]
    print(bill.sum() or Money{cents: 0})
    print(bill.keep(it.cents > 2000).sum())
}
```

```text
$ super run bill.sr
1649 cents
none
```

`it` works the same way in the methods of arrays, `values.find(it > 4)`, and wherever a function with one parameter is expected, also in functions you write:

```super
twice(n: i64, step: Fn[i64, i64]) : i64 => step(step(n))

main() {
    print(twice(3, it * 10))
    print([4, 9, 2].partition(it > 3).yes)
    print((1..6).chunks(2))
}
```

```text
300
[4, 9]
[[1, 2], [3, 4], [5]]
```

A type of your own joins in by declaring `Iter`. `next` gives the following element, and `none` at the end:

```super
+Countdown: Iter = {
    left: i64

    next(@self) : i64? {
        if self.left == 0 { return none }
        self.left -= 1
        self.left + 1
    }
}

+main() {
    for n in Countdown{left: 3} { print(n) }
    print(Countdown{left: 4}.map(it * it).sum())
}
```

```text
$ super run countdown.sr
3
2
1
30
```

### Loops that run in parallel

`par` promises that the rounds of a loop do not need each other. A native program may then divide them among several threads. It does so when it knows the types of all values in the function and can show that no two rounds touch the same memory; `super run` goes through the rounds in order, with the same result. The simplest way to keep that promise is to give every round an element of its own to write to:

```super
+ROWS = 64
+COLS = 64
+MAX_ITER = 40

+escape_time(cx: f64, cy: f64) : i64 {
    zx = 0.0
    zy = 0.0
    iter = 0
    for 0..MAX_ITER {
        zx2 = zx * zx
        zy2 = zy * zy
        break if zx2 + zy2 > 4.0
        zy = 2.0 * zx * zy + cy
        zx = zx2 - zy2 + cx
        iter += 1
    }
    iter
}

+main() {
    rows = [0; ROWS]
    par y in 0..ROWS {
        cy = (y * 1.0 / ROWS) * 2.0 - 1.0
        local = 0
        for x in 0..COLS {
            cx = (x * 1.0 / COLS) * 3.5 - 2.5
            local += escape_time(cx, cy)
        }
        rows[y] = local
    }
    checksum = rows.sum()
    print("CHECKSUM={checksum}")
    serial = (0..ROWS).map(rows[it]).sum()
    print("same={checksum == serial}")
}
```

```text
$ super run parallel.sr
CHECKSUM=52168
same=true
```

The result does not depend on how the rounds were divided. What a round makes for itself, such as `local` here, belongs to that round and is released at its end. Adding up in a variable (`total += i`) works too; each thread adds its part, and the parts are added at the end. `par_sum`, `par_product`, `par_min`, `par_max` and `par_mean` are the pipeline endings that may use several threads.

Floats are the one thing to watch: adding them in another order can change the last digits. Add integers, or add in a loop of your own, when every digit has to be the same each time.

## 14. Tasks and channels

A task is work that runs beside the rest of the program. `spawn` starts one, and `await` waits for its result:

```super
+fetch_user(id: i64) : i64  => id * 100

+fetch_cache(id: i64) : i64  => id + 7

+main() {
    scope {
        t_user = spawn fetch_user(3)
        t_cache = spawn fetch_cache(3)
        user = await t_user
        cached = await t_cache
        print("user={user} cache={cached} total={user + cached}")
    }
}

test "two tasks join before the scope ends" {
    scope {
        a = spawn fetch_user(1)
        b = spawn fetch_cache(1)
        assert_eq((await a) + (await b), 108)
    }
}
```

```text
$ super run scope_spawn.sr
user=300 cache=10 total=310
```

`scope { … }` does not end before all tasks started in it have ended. Use it when no task may outlive the block, for instance because the next line reads what they wrote.

Tasks run on a pool of operating-system threads, which grows when tasks have to wait. A panic in a task comes out at its `await`. A task whose function returns `T!` gives that error at the `await`, where `or` handles it:

```super
+square(n: i64) : i64! {
    ensure n < 3 else { fail "{n} is too big" }
    n * n
}

+main() {
    tasks = [1, 2, 3].map(spawn square(it))
    for t in tasks {
        n = await t or err {
            print("failed: {err}")
            continue
        }
        print(n)
    }
}
```

```text
$ super run many_tasks.sr
1
4
failed: 3 is too big
```

A task has values of its own. It gets copies of the local variables it mentions, which costs little, because a copy is made only when one side writes (Chapter 2). So two tasks never see each other's changes by accident. What they share, they share through one of two things.

A **channel** carries values from task to task. `chan[i64](4)` holds up to four numbers that nobody has fetched yet; `send` waits while it is full. That way a fast producer cannot run far ahead of a slow consumer. `close` says that nothing more will come, and a loop over the channel then ends:

```super
+main() {
    jobs = chan[i64](4)
    results = chan[i64](4)
    total = 0
    scope {
        // three workers take jobs until there are none left
        for 0..3 {
            spawn { for n in jobs { results.send(n * n) } }
        }
        spawn {
            for 1..11 { jobs.send(it) }
            jobs.close()
        }
        for 0..10 { total += results.recv() or 0 }
    }
    print("total={total}")
    print(jobs.send(1))
}
```

```text
$ super run workers.sr
total=385
false
```

`recv` gives the next value, or `none` if the channel is closed and empty; `or` deals with that. `send` answers `false` if the channel is closed.

A **`shared` cell** is one value that all tasks reach. `@cell += n` adds to it in one step that no other task can interrupt, and `.load()` reads it:

```super
+main() {
    hits = shared 0
    scope {
        for 0..4 {
            spawn { for 0..1000 { @hits += 1 } }
        }
    }
    print(hits.load())
}
```

```text
$ super run hits.sr
4000
```

Use a cell for counters, and a channel for everything that is handed over. A `state` is no way to share: a task works on its own copy of it.

**`select`** waits for several things at once and runs the arm of the first one that is ready. `after` gives a time limit, and `else` runs at once if nothing is ready:

```super
+main() {
    news = chan[str](4)
    quit = chan[bool](1)
    spawn {
        for ["one", "two"] { news.send(it) }
        quit.send(true)
    }

    letters = 0
    loop {
        select {
            text = news.recv() => letters += (text or "").len()
            after 50.ms => break
        }
    }
    print("letters={letters}")

    select {
        _ = quit.recv() => print("asked to stop")
        else => print("nothing to do")
    }
    select {
        _ = quit.recv() => print("asked again")
        after 5.ms => print("nobody asked again")
    }
}
```

```text
$ super run multiplex.sr
letters=6
asked to stop
nobody asked again
```

An arm without a name has the value in `it`; `_ =` says that you do not need it.

Three habits help. Give every wait a limit if the other side may disappear. Let the side that sends close the channel. And start tasks inside a `scope` unless they are meant to run on.

## 15. Errors, types, modules, Pods and compile time

### Conditions, absent values and errors

`if` with braces gives a value, and `c ? a : b` is its short form. `ensure condition else { … }` runs its braces when the condition is false; they have to leave the function or the loop. So the checks stand at the top and the real work is not indented.

Two kinds of types say that a value may be missing. A `T?` is a `T` or `none`. A `T!` is a `T` or an error, made with `fail "reason"`. Neither fits where a plain `T` is expected (E0202), so you cannot forget the other case. `or` deals with it:

```super
+User = {
    id: i64
    name: str

    greet(self) {
        ensure self.id > 0 else {
            print("skipping invalid user")
            return
        }
        print("hello {self.name}")
    }
}

+find_user(id: i64) : User?  => if id == 1 { User{id: 1, name: "Amina"} } else { none }

+find_port(name: str) : i64?  => if name == "http" { 80 } else { none }

+read_port(path: str) : i64! {
    if path == "" { fail "empty path" }
    8080
}

+tier(score: i64) : str {
    name = "bronze"
    when score {
        score >= 1000 => name = "gold"
        score >= 100 => name = "silver"
        else => name = "bronze"
    }
    name
}

+main() {
    // `if` is an expression; `?:` is the compact form
    port = find_port("custom") or 3000
    label = if port > 1024 { "unprivileged" } else { "privileged" }
    mode = port == 3000 ? "default" : "explicit"
    print("{port} {label} {mode}")

    // optionals and value errors are discharged with `or`
    guest = find_user(2) or User{id: 0, name: "Guest"}
    known = find_user(1) or User{id: 0, name: "Guest"}
    print("{guest.name} {known.name}")

    configured = read_port("Pod.toml") or err {
        print("configuration failed: {err}")
        return
    }
    fallback = read_port("") or 9090
    print("configured={configured} fallback={fallback}")

    print("{tier(1500)} {tier(250)} {tier(7)}")
    known.greet()
    guest.greet()
}

test "fallbacks only run on failure" {
    assert_eq(find_port("http") or 1, 80)
    assert_eq(find_port("smtp") or 25, 25)
    assert_eq(read_port("") or 1, 1)
    assert_eq(read_port("x") or 1, 8080)
}
```

```text
$ super run control.sr
3000 unprivileged default
Guest Amina
configured=8080 fallback=9090
gold silver bronze
hello Amina
skipping invalid user
```

```text
$ super test control.sr
Finished  control.sr: 4 assertion(s) passed
Finished  super test: 4 passed, 0 file(s) failed
```

What may stand after `or`:

| Form | When the value is missing |
|---|---|
| `or 3000` | take this value; it is worked out only if needed |
| `or return none`, `or return` | leave the function |
| `or break`, `or continue` | leave the loop, or go on with the next round |
| `or fail "no port"` | make it an error of this function |
| `or panic "no port"` | stop the program |
| `or err { … }` | run the braces, with the error in `err` |

Where one line sets several variables, each value can have an `or` of its own:

```super
use std.core.str

+area(text: str) : i64! {
    w, h = text.split_nth("x", 0).to_i64() or fail "no width", text.split_nth("x", 1).to_i64() or 1
    w * h
}

+main() {
    for ["3x4", "3", "?x4"] { print(area(it) or -1) }
}
```

```text
$ super run area.sr
12
3
-1
```

A test helps the compiler, too. After `ensure user != none else { return }`, and inside `if user != none { … }`, `user` is a plain `User`:

```super
use std.core.str

+User = {
    name: str
    email: str?
}

+domain(user: User) : str? {
    email = user.email
    ensure email != none else { return none }
    parts = email.split("@")
    parts.len() == 2 ? parts[1] : none
}

+main() {
    for [User{name: "Al", email: "al@example.org"}, User{name: "Bo"}] {
        print("{it.name}: {domain(it) or \"unknown\"}")
    }
}
```

```text
$ super run domains.sr
Al: example.org
Bo: unknown
```

`fail` is for what can go wrong in a correct program: a missing file, wrong input. The caller decides what happens then. `panic` is for a mistake in the program itself. It prints its message and the place to standard error, and the program ends with status 1. An index outside an array, a division by zero and a failed `assert_eq` or `#assert` do the same:

```super
+main() {
    print("before")
    #assert(1 + 1 == 3)
    print("after")
}
```

```text
$ super run panics.sr
before
assertion failed at 3:5
  #assert(1 + 1 == 3)
  1 + 1 == 3 = false
error: assertion failed
   left: false
  right: true
  --> panics.sr:3:5 in main
      #assert(1 + 1 == 3)
```

A program that ends normally has status 0. If you need another one, declare `main() : i64` and return it.

Use a fallback for a real default, such as a missing optional setting. For everything else, handle the error where you know what to do about it, and write it to the log once.

### Types

Super knows the type of an expression before the program runs, and refuses a program in which two known types cannot meet. You rarely write types for that: literals, calls and fields bring their own, and `if`, `when` and blocks have the type of their branches. What stays open is the dynamic type `_`: a parameter without a type, a result that is not declared, a value read from a map with mixed values. `_` fits everywhere, and everything fits in `_`.

```super
+Order = {
    id: i64
    item: str
    price: f64 = 0.0
    note: str?
}

+label(order: Order) : str {
    note = order.note or "no note"
    "{order.id}: {order.item} ({note})"
}

+total(orders) : f64 {
    sum = 0.0
    for order in orders { sum += order.price }
    sum
}

+main() {
    tea = Order{id: 1, item: "tea", price: 3}
    cup = Order{id: 2, item: "cup", price: 7.5, note: "blue"}
    print(label(tea))
    print(label(cup))
    print(total([tea, cup]))

    either: _ = if tea.price > 5.0 { tea.item } else { tea.id }
    print("{either}")
}
```

```text
$ super run orders.sr
1: tea (no note)
2: cup (blue)
10.5
1
```

The rules behind it are short:

- An integer becomes a float where a float is declared (`price: 3`). A float never becomes an integer by itself; write `x.to_int()`.
- A `T` may stand where `T?` or `T!` is declared. The other way needs `or`, or a test such as `if x != none { … }`.
- Lists and maps have the type of what is in them: `[i64]`, `{str: f64}`. An empty one gets it from the declaration, `names: [str] = []`; then `@names.push(3)` is an error. Reading a map gives a `T?`, because the key may be absent.
- A literal gives every field that has no default. A field of type `T?` or `_` may be left out and is `none`.
- A local keeps its type. `x = 1` followed by `x = "a"` is an error; `x: _ = 1` accepts both.
- The branches of an `if` or `when` whose value is used have one type, unless the place that takes the value is declared `_`.
- A function that declares a result gives one on every path, or leaves with `return`, `fail` or `panic`.
- Conditions are `bool`. `+` joins text only with text, so numbers go into a string as `"{n}"`.
- A method runs only on its own type. On a `_` value the type is looked up while the program runs, and a value without the method stops it.
- A `_` value is tested when it reaches a declared number, `bool`, `str` or struct: `port: i64 = settings["port"]` stops the program with ``expected `i64`, found `str` `` if the setting is text.

### Types with a condition

A month is a number, but not every number is a month. `where` says which values belong to a type, and `it` is the value:

```super
use std.fmt.json.{json_decode}

+Month = i64 where 1 <= it && it <= 12

+Invoice = {
    month: Month
    cents: i64
}

+next(m: Month) : Month => m == 12 ? 1 : m + 1

+main() {
    due = Invoice{month: 12, cents: 4_950}
    print("{next(due.month)} {due.month + 1}")

    month = Month.of(13) or err {
        print(err)
        1
    }
    print(month)

    text = r#"{"month": 13, "cents": 500}"#
    json_decode(Invoice, text) or err { print(err) }
}

test "the year starts again" {
    assert_eq(next(11), 12)
    assert_eq(next(12), 1)
}
```

```text
$ super run months.sr
1 13
13 is not a Month: `1 <= it && it <= 12` is false
1
month: 13 is not a Month: `1 <= it && it <= 12` is false
```

The condition is checked wherever a plain value reaches a place that is declared as a `Month`: a variable, a field, a parameter, a result, an element of a list. A constant is checked while the program is compiled:

```super
// super check: error[E0201]: this is not a `Month`
+Month = i64 where 1 <= it && it <= 12

+main() {
    due: Month = 13
    print(due)
}
```

```text
$ super check thirteen.sr
error[E0201]: this is not a `Month`
 --> thirteen.sr:5:18
  |
5 |     due: Month = 13
  |                  ^^
  = help: a `Month` is a value where `1 <= it && it <= 12`
```

A wrong value that shows only when the program runs is a panic, since it is a mistake in the program. For input, use `Month.of(n)`, which gives a `Month!`. Decoding gives an error too, as the last line above shows.

A condition may call functions and use constants, but it cannot look at a `state`: what is a `Month` today has to be one tomorrow. When `super run --watch` takes in a program with another condition, a `state` that does not meet it starts again.

What you read from such a place is a plain `i64`, so `due.month + 1` may be 13. The type exists only for the compiler; in memory and in C a `Month` is an `i64`. A condition can stand behind the number types, `bool`, `str`, `duration`, and another type with a condition. For a list or a struct, give the elements or fields such a type: `[Month]`.

### Modules

Every `.sr` file is a module. `+` exports a declaration, and everything else is private.

| Line | What it does |
|---|---|
| `use models` | imports the file `models.sr` next to this one |
| `use models.{Task, new_task}` | imports only these names |
| `use std.net.http` | imports a module of the standard library |
| `use std.net.http.{App, #routes}` | imports a type and a macro, which is written with its `#` |
| `use std.gui as App` | gives the module another name here: `App.Gui.new(…)` |
| `use std.core.str.{byte_len as size}` | gives one function another name here |
| `+use models` | imports the module and passes its exports on to whoever imports this file |

The examples in this book list the names that they import, so you can see where each one comes from. In a program of your own, `use std.net.http` alone is enough: it imports everything that the module exports. If a name in the braces is not there, that is E0101, and E0104 if the module keeps it private. What you leave out of the braces is not there either:

```super
// super check: error[E0102]: `m_sqrt` is not imported
use std.math.core.{hypot}

+main() {
    print(hypot(3.0, 4.0) + m_sqrt(4.0))
}
```

Names belong to the module that declares them, so two files can use the same name for different things:

```super
// metric.sr
SCALE = 100

+to_base(x: f64) : f64 => x * SCALE
+label() : str => "cm"
```

```super
// imperial.sr
SCALE = 12

+to_base(x: f64) : f64 => x * SCALE
+label() : str => "in"
```

A program that imports both says which one it means by naming the module:

```super
// units.sr, next to metric.sr, imperial.sr
use metric
use imperial as us

+main() {
    print("{metric.to_base(1.5)} {metric.label()}")
    print("{us.to_base(2.0)} {us.label()}")
}
```

```text
$ super run units.sr
150 cm
24 in
```

A bare `label()` could be either, and the compiler asks instead of picking one:

```super
// units_broken.sr, next to metric.sr, imperial.sr
// super check: error[E0102]: `label` is exported by both `us` and `metric`
use metric
use imperial as us

+main() {
    print("{metric.to_base(1.5)} {label()}")
}
```

```text
$ super check units_broken.sr
error[E0102]: `label` is exported by both `us` and `metric`
 --> units_broken.sr:7:35
  |
7 |     print("{metric.to_base(1.5)} {label()}")
  |                                   ^^^^^
  = help: say which: `us.label` or `metric.label`
```

`metric.SCALE` would be E0104, because the module keeps that name to itself. Types and constants are named the same way: `shapes.Circle{r: 1.0}`, `config.LIMIT`, `net.Mode.Slow`. The file's own declarations come before imported ones.

Here is a program of two files, `models.sr` and `main.sr`:

```super
// models.sr
+Task = {
    id: i64
    title: str
    done: bool = false
    -owner_token: str

    describe(self) : str => "#{self.id} {self.title}"
}

+new_task(id: i64, title: str) : Task => .{id, title, owner_token: "own-{id}"}

test "private fields are visible to this module's tests" {
    task = new_task(4, "write chapter")
    assert_eq(task.owner_token, "own-4")
    assert_eq(task.describe(), "#4 write chapter")
}
```

```super
// main.sr, next to models.sr
use models.{Task, new_task}

+show(task: Task) : str => "{task.describe()} is {task.done ? \"done\" : \"open\"}"

+main() {
    task = new_task(1, "ship 0.1.0")
    print(show(task))
    task.done = true
    print(show(task))
}
```

```text
$ super run main.sr
#1 ship 0.1.0 is open
#1 ship 0.1.0 is done
```

### Tests that try many values

The tests so far check one example each. A test with parameters checks a statement about all values:

```super
+shares(cents: i64, people: i64) : [i64] {
    each_one = cents / people
    (0..people).map(each_one)
}

test "nothing gets lost" (cents: i64, people: i64) { // super test: fails for {cents: 1, people: 2}
    if people < 1 || people > 50 { return }
    assert_eq(shares(cents, people).sum(), cents)
}
```

`super test` runs it for a hundred pairs of numbers, from simple to large. When one fails, it looks for the smallest pair that fails too, and that is the one it prints:

```text
$ super test shares.sr
fails for {cents: 1, people: 2}, the smallest of 9 cases that do
Failed    shares.sr
error: assertion failed
   left: 0
  right: 1
  in test "nothing gets lost"
```

One cent for two people: the remainder of the division is lost. The first person gets it now, and the test passes:

```super
+shares(cents: i64, people: i64) : [i64] {
    each_one, rest = cents / people, cents % people
    (0..people).map(it == 0 ? each_one + rest : each_one)
}
```

The parameters can be numbers, texts, lists, maps, structs, sums and more. `return` skips values that the test says nothing about. The values are the same in every run, so a failure does not come and go; `SUPER_CASES=10000 super test` tries more of them. A law (*Laws and proofs*) goes further and covers all values, but a test may use files or the clock, and needs no proof.

### Tests without the world outside

Code that reads files or asks a server is hard to test. `#replace(function, closure)` lets a closure answer in place of a function until the test ends:

```super
use std.sys.fs.{fs_read_str}

forecast(city: str) : str! => fs_read_str("/var/weather/{city}.txt")

+advice(city: str) : str {
    today = forecast(city) or { return "look out of the window" }
    today == "rain" ? "take an umbrella" : "leave it at home"
}

test "rain means an umbrella" {
    #replace(forecast, |city| => "rain")
    assert_eq(advice("Cairo"), "take an umbrella")
}

test "a forecast that is missing" {
    #replace(forecast, |city| { fail "no such file" })
    assert_eq(advice("Cairo"), "look out of the window")
}
```

`advice` has no parameter for this and does not know about it. The closure must have the types of the function, so a test cannot fall behind when the function changes.

`super test` remembers files whose tests passed. As long as neither the file nor anything that it imports changes, it reports them as `Unchanged` and does not run them again. That goes only for tests that touch nothing outside of the program. `super test --all` runs all.

### Pods: packages

A **Pod** is a directory with a `Pod.toml` and its source in `src/`. `kind` is `bin` for a program, `lib` for a library, or `macro` for a library of compile-time code. Dependencies are other directories or Git repositories; a Git entry names exactly one `tag`, `branch` or `rev`:

```toml
[pod]
name = "orders"
version = "0.1.0"
kind = "bin"

[dependencies]
geo = { path = "../geo" }
router = { git = "https://github.com/acme/router.git", tag = "v1.4.0" }
codec = { git = "https://gitlab.com/acme/codec.git", rev = "abc123" }
```

`super new --bin app`, `super new --lib geo` and `super new --macro tables` create one. `super add ../geo` adds a dependency on a directory, `super add github:acme/router@v1.4.0` one on a repository. `super fetch` gets them all and writes `Pod.lock`, which records the exact commit of every Git source. Commit that file for a program, and everybody builds the same code. `super update` looks for newer commits, and `super vendor` copies all dependencies into `vendor/`.

`super run`, `super build` and `super check` without a file name use the Pod of the current directory. The entry is `src/main.sr`, `src/lib.sr` or `src/macros.sr`. The result of a build lies in `target/<profile>/<name>`. `[build] profile` in `Pod.toml` chooses the profile, and a flag on the command line comes before it.

`super install` builds a program for release and puts it on your `PATH`; `super uninstall`, `super list` and `super which` go with it. `super clean` deletes what was built. A workspace is a directory of Pods with a `[workspace] members` list; these commands then work on every member. Appendix A has all commands.

### What code may touch

A function that adds two numbers should not open a socket, and neither should a package that you added for its colors. Super knows what each function can reach outside of the program: `files`, `net`, `env`, `process`, `clock`, `random`, `console`, `screen` or `native` (C libraries and raw memory). `super uses` shows it:

```text
$ super uses weather.sr
forecast  files
advice    files
```

`#uses(…)` before a function makes that a promise. This one promises to touch nothing, and breaks its word:

```super
// super check: error[E0601]: `greeting` uses `files`, but declares `#uses()`
use std.sys.fs.{fs_read_str}

settings() : str => fs_read_str("settings.txt") or ""

#uses()
+greeting(name: str) : str => "Hello, {name}!" + settings()
```

```text
$ super check guard.sr
error[E0601]: `greeting` uses `files`, but declares `#uses()`
 --> guard.sr:7:50
  |
7 | +greeting(name: str) : str => "Hello, {name}!" + settings()
  |                                                  ^^^^^^^^^^
  = help: `settings` → `fs_read_str` → `host.sys_read_str`; add `files` to `#uses`, or take what it gives as an argument
```

For a dependency the promise stands in `Pod.toml`, and without one it may touch nothing at all:

```toml
[dependencies]
colors = { path = "../colors" }
router = { git = "https://github.com/acme/router.git", tag = "v1.4.0", uses = ["net", "clock"] }
```

`super add` writes the list and shows it to you. If a later version of `colors` starts to read your files, your program stops compiling, with the path from call to call that leads there.

### Code for one system

A line above a declaration can make it depend on the system or on a feature of the Pod. What does not apply is removed before the compiler looks at it:

```super
#cfg(target_os = "windows")
+config_dir() : str => r"C:\ProgramData\orders"

#cfg(not(target_os = "windows"))
+config_dir() : str => "/etc/orders"

+main() { print(config_dir()) }
```

On Linux and macOS this prints `/etc/orders`.

### Compile-time code

Some things are known before a program runs: a table of squares, the fields of a struct, the text of a file next to the source. `#` tells the compiler to work them out while it compiles.

`#NAME = expression` computes a constant, and `#NAME` reads it. The code behind it is ordinary Super: functions, loops, structs and texts work as they do in a running program. What depends on the running program, such as `state`, tasks or printing, is E0501.

```super
fib(n: i64) : i64 {
    if n < 2 { return n }
    fib(n - 1) + fib(n - 2)
}

#FIB = fib(20)

#PRIMES = #{
    out = []
    for n in 2..30 {
        if (2..n).all(n % it != 0) { @out.push(n) }
    }
    out
}

Point = {
    x: f64
    y: f64
}

/// The fields are read from the type, so a new one shows up by itself.
describe(p: Point) : str {
    out = ""
    #for f in Point.fields { out += "{#f}={p.(#f)};" }
    out
}

+main() {
    print("{#FIB} {#PRIMES}")
    print(describe(Point{x: 1.0, y: 2.5}))
    print("{#PRIMES[3]} {#fib(10)} {Point.size}")
    #if #FIB > 5000 { print("large") } else { print("small") }
}
```

```text
$ super run comptime.sr
6765 [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]
x=1;y=2.5;
7 55 16
large
```

- `#{ … }` computes a block, and `#fib(10)` calls a function while compiling. The function is an ordinary one and gives the same there as in the running program. It may use the library, such as `std.core.str`; only what needs the running machine is an error: `state`, tasks, printing, files, the clock. So is a value of a type with a `drop`, because only the running program knows when it ends.
- `#for x in list { … }` writes its body once for every element. `#if` keeps one branch and drops the other.
- Durations are computed as well: after `#WAIT = 200.ms`, `#LONG = WAIT * 3 + 1.s` is 1.6 seconds.
- A type answers questions: `T.name`, `T.fields`, `T.field_types`, `T.variants`, `T.size`. `p.(#f)` is the field of `p` whose name is in `#f`.

`embed` puts the content of a file into the program. The path starts at the file with the source or at the root of the Pod; a bare name is also found in `assets/`. With a `banner.txt` that says `Super 0.1.0`, this prints that line:

```super fragment
// banner.sr, next to banner.txt
banner = embed "banner.txt"

+main() { print(banner) }
```

```text
$ super run banner.sr
Super 0.1.0
```

The file is read when the program is built, after the constants are computed. So `#TEXT = embed "banner.txt"` works, and a constant that is computed from `TEXT` is an error.

A function can also take and give *code*. `'{ … }` is a piece of code, and `${…}` puts a piece into another one:

```super
power(base: _, n: i64) {
    if n == 0 { return '{ 1 } }
    rest = power(base, n - 1)
    '{ ${base} * ${rest} }
}

cube(x: i64) : i64 => #power('{ x }, 3)

+main() { print(cube(4)) }
```

```text
$ super run cube.sr
64
```

`cube` contains `x * x * x * 1` and no loop. Variables inside a piece of code never clash with the variables around it.

A few attributes stand on the line before a function or a loop: `#inline` suggests to insert a function where it is called, `#unroll(4)` repeats the body of a loop, `#simd` was described in Chapter 3, and `#assert_size(T, n)` at the top level fails if a type has another size than expected.

### Keywords, macros, functions

Keywords are the only words with a meaning of their own. A name with `#` in front is a macro or something the compiler offers at compile time, and everything else is a function or a method. `#assert`, `#dbg` and `#todo` are macros from `std.core.macros`, which every module sees; `#routes` comes from `std.net.http`.

A macro is a list of rules. Each has a pattern and a template, and the first pattern that matches the whole call wins. `$x:expr` stands for an expression, `$( … ),+` repeats, and a `$name` that the pattern does not mention is a new local that cannot clash with yours:

<!-- source: examples/doc_macros/main.sr -->

```text
$ super test examples/doc_macros/main.sr
Finished  examples/doc_macros/main.sr: 4 assertion(s) passed
Finished  super test: 4 passed, 0 file(s) failed
```

A `+` exports a macro like a function, and it is imported with its `#`: `use shapes.{#square}`. The functions, types, states and macros that a template uses are those of the file the macro is in, so whoever calls it does not have to import them. Section 3.9 of the specification lists the kinds of patterns and what the compiler offers to templates (`#stringify`, `#concat`, `#location`, `#error` and others).

### What happens when you run a program

`super check` reads the program with everything it imports, and reports errors. `super run` then translates it to instructions for Super's virtual machine. The machine counts how often functions are called and loops go round. After 100 calls or 200 rounds, its just-in-time compiler turns that part into machine code, if it works with integers, floats, `bool` and arrays of numbers. Everything else stays in the machine, and the results are the same either way. `SUPER_JIT=off` turns the compiler off, and `super disasm --jit FILE` shows for each function its machine code or the operation that keeps it in the machine.

`super build` translates the program to C23 instead, and the C compiler makes an executable of it. That takes longer and gives the fastest program. Use it for what you hand out.

`super run --jit` is a third way: it builds an executable like `super build`, keeps it in a cache, and starts it.

`super run --watch FILE` keeps a program alive while you edit it. When you save a file, the next call of a function runs its new version. `state` keeps its values, and all other module variables are computed again. A function that is running already goes on with its old code, so put the work of an endless loop into a function that the loop calls:

```super
use std.sys.time.{sleep_ms}

state ticks = 0

step() {
    ticks += 1
    print("tick {ticks}")
}

+main() {
    loop {
        step()
        sleep_ms(500)
    }
}
```

Start this with `super run --watch ticks.sr`, change the text in `step` and save: the next line has the new text, and the count goes on. A mistake in the source is reported, and the program goes on with the code it has.

That completes the tour of the language. The next part uses it.
