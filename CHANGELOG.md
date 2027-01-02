# Changelog

## v0.1.0 — 2027-01-02

This publication replaces the one of 2026-11-26. The sections up to *First publication* say what is different from it.

### Super in Super

- `examples/43_super_in_super` is a compiler from Super to C, written in Super (about 46,000 lines and 12,000 lines of C for its runtime). It compiles itself, and the result compiles the same source to the same C, byte for byte. It runs on Linux, macOS, FreeBSD and Windows, on Intel and ARM processors.
- `check FILE` infers types and finds the mistakes that `super check` finds. `emit` and `build` check first.
- It has the tools too: `fmt`, `lint` (all eight rules, `--fix`, and the `[lint]` part of `Pod.toml`), `doc` and `uses`. Tests compare them with those of `super` on every source of the repository, and on copies with other white space or with mistakes: they write and say the same.
- It works with projects as `super` does: `new`, `init`, `add`, `remove`, `fetch`, `update`, `vendor`, `publish`, `clean` and `run`, with dependencies from directories, git repositories and the registry, `Pod.lock`, and the services that `Pod.toml` grants. A test does the same work with both and compares every file and message.
- `pod pack`, `pod extract` and `pod verify` work on the same archives, and `install`, `uninstall`, `list` and `which` on the same programs: what one of the two has packed or installed, the other one reads. `bindgen` writes the same C headers.
- The server for coding agents is there too: `mcp` answers as `super mcp` does, which a test compares for more than a hundred questions. What the two know is in one place, in `src/knowledge/`.
- `lsp` is the language server, with everything that `super lsp` answers except for proving laws while you type. A test holds the same session with both. It also shows the types of loop variables. Cut off and damaged sources do not stop it.
- The standard library is in the compiler, so that it needs no `SUPER_STD`.
- `check` reports changes that are lost (E0306): to a variable that a function value or a task holds a copy of, and to the list that a `for @` loop goes over.
- It takes the whole language, and brings all host functions of the library: files, processes, sockets, the HTTP server, terminals, windows, hashes, ciphers, password hashes and signatures. Those that need no C are written in Super. Values own their memory; there is no garbage collector.
- `test FILE` builds the tests of a file and runs each in a process of its own. All modules of the library pass their tests with it.
- The drivers for PostgreSQL, MySQL and ClickHouse are written in Super, down to the bytes that they send. Their passwords, pools and `sslmode` work as with `super`. SQLite is the library `libsqlite3` of the system.
- TLS 1.3 and 1.2 are written in Super too, for clients and servers, with client certificates, the hybrid key exchange X25519MLKEM768, and certificates with P-256, P-384, P-521, Ed25519 and RSA. TLS 1.2 is there with ECDHE and with AES-GCM or ChaCha20-Poly1305 only. A handshake costs about four times the processor time of the one that `super` does; what follows is encrypted at the same speed or faster.
- So are the functions of `std.sec.pq` (ML-KEM-768 and ML-DSA-65). They are about as fast as those of `super`. Nobody outside has checked these ciphers, and nothing shows that their time never depends on a secret.
- `check` finds host functions that do not exist, which otherwise only fail when the program runs.
- `build` takes the C compiler from `CC` and more options for it from `CFLAGS`. It compiles large programs in parts and keeps the parts that did not change. The compiler that it makes of itself translates its own source in 3.5 seconds; the one that `super` makes of it takes 15.
- The rounds of a `par` loop over numbers run on several threads where they share only sums of whole numbers and different elements.
- Numbers, `bool`s, structs of them and lists of all these are C values without tags.
- A number outside of 0 to 255 that is stored into binary data stops the program, as with `super`. It was cut off.
- On Windows it needs GCC (MinGW-w64) or Clang for that system.
- Still missing: tasks take turns on one thread. Sum types, and structs that hold texts or lists, are values with tags.

### Numbers take the space that they declare

- A `[u8]` takes one byte for each element in native programs, a `[f32]` four, and the fields of a struct lie as in C. Until now every number in a list took 8 bytes, whatever its type said. Both compilers do this; the VM keeps 8 bytes for each number in a list.
- Typed native code knows each field by its declaration: a struct of an `f32`, an `i16` and two `u8` takes 8 bytes, and a field keeps its type when a value of unknown type is stored in it or `[]` is its first value.
- A place of fewer than 64 bits takes only numbers that fit. `x: u8 = 300` is a compile error, and a value that is only known when the program runs is tested where it arrives: ``expected `u8`, found `300` ``. Until now it was stored as it was. An `f32` is rounded when it is stored. Arithmetic stays 64-bit.
- This also holds for fields and elements that are reached through a value of unknown type. Storing into a field that the type does not declare, and setting a field of a struct by a text, are errors there.
- Buffers of bytes are `[u8]` in the library (`std.core.bytes`, `std.fmt.bin`, `std.sec.sha2`). They refuse numbers outside of 0 to 255 instead of cutting them off.
- `a + b` for two lists of numbers is as wide as both need: `[i8] + [i64]` is an `[i64]`, and `[i8] + [u8]` too.
- An optional field that a literal leaves out is `none` when the value is printed, compared or written as JSON. It was missing before, so `R{n: 1} == R{n: 1, o: none}` was `false`.
- A native program no longer loses the error that a function passes on after a test of its result.

### Processors without a system, and memory by its address

- `super build --target` makes programs that need no operating system for x86-64, ARM64, RISC-V (32 and 64 bits) and Cortex-M (M3, M4, M7). They bring their start code, a heap, formatted output and a mathematics library whose results are correctly rounded. A full stack, an address that is not there and memory that runs out end the program with a message. Before, such a target needed a C library of your own. `examples/44_bare_metal` is one, and CI boots 97 test programs on each machine in an emulator and compares what they print with the VM.
- The clock of a Cortex-M program could go back by a millisecond when it was read just before the interrupt of the timer.
- `std.sys.mem`: numbers, bytes and texts at an address, `MemBuffer` for memory with a fixed address, and `MemRegister` for the registers of a device.
- `std.sys.ffi` calls C functions with a declared signature: whole numbers and floats of every size, texts, structs by their layout, and callbacks. `std.sys.mmap` maps files and shared memory through the system; it kept a copy of the file before.
- `link-args` takes C and assembly files, which are compiled along.

### Security

- `std.sec.sign`: signatures with ECDSA, RSA and Ed25519 keys, from PEM files, certificates and JSON Web Keys. `std.sec.jwt` signs and checks tokens with them, and `std.sec.passkey` is the server side of WebAuthn.
- `std.net.oauth2` exchanges codes and refreshes tokens over HTTPS, and signs a program in (`for_program`). It only built the requests before.
- `std.sec.vault_client` talks to a HashiCorp Vault server. `std.sec.vault` is the vault inside of a program, and no longer has the parts that stood for a server.
- `open_seal` of `std.sec.secret` no longer takes a blob of the current format, with three characters put into it, for one of the old format. It opened as a wrong text. An empty key is an error.
- `std.sec.jwt` does not read the header of a token when it is longer than 8 KiB. Before the signature is checked, anyone can send one that takes long to read.
- Argon2id runs natively instead of in Super code, and `std.ai.mcp_client` starts servers as programs and speaks HTTP to others.

### Modules

- Every file has its own names. Two modules may define the same private name, export the same name, or each hold a `state` of the same name; before, such programs failed to compile or mixed the definitions up.
- `module.name` works for functions, constants, types and enum cases, in every file, in strings and in macro arguments.
- A private method, `-turn(self)`, can be called in the file of its type, in tests and in laws only (E0104). Before, every file could.
- A private function, constant or type of another module is an error (E0104). A bare name that two imports export is an error that names both (E0102).
- `if user.active { name }` no longer reads the braces as a struct literal, and `"{Status.Paid}"` prints the case instead of `none`.
- A local that holds a function hides every function and method of that name. Before, `start = r.take` followed by `start(3)` called some type's `start` method.

- A private function that is only called as a method, and a private `#NAME` constant or function, comes along when its module is imported. The first was missing, and in place of the second a constant of the same name in another file was used.

- `module.name` means what the module exports. It no longer finds what the module itself imports, or a function of the same name in any other file: `secret.new(…)` called the `new` of `std.diag.log`. A name that is not there is an error (E0101). `+use other` passes the exports of another module on.

- `use std.net.http.{App, #routes}` imports a macro by its name. Before, macros came only with the whole module.
- `use m.{outer}` brings `outer` and nothing else. Every other name that one file of the program exported could be used as well, without an import, and so could every macro. It is an error now that shows the `use` line to write (E0102), also inside `#assert(…)`, other macro calls and the templates of macros.
- Two modules may export a macro of the same name, and a macro and a function may share one: `use a.{#x}` and `use b.{x}`. Before, the first was an error, and the second made `x` ambiguous.
- A macro uses the functions, constants and macros that its own file sees. One of the same name in the file of the call took their place before.
- A macro whose template changes a `state` changes the one of its own file. If the file of the call had a `state` of that name, the change was lost or went there.
- `use b.{total as model}` brings `model` alone. The plain `total` came along, which in a law could make two different functions look like one.
- Code that `#if` drops only has to parse, in tests, constants and defaults of fields too. A name in it that was not imported was an error.
- What is given to a macro as `$($t:tt)*` keeps its lines: a line that starts with `[` or `(` is a statement of its own there too.
- Files may define what they like without getting in the way of others: functions called `acc` or `duration` and types called `Ord` or `Eq` in one file change nothing in the rest of the program.
- A variable hides the definition of its own name and nothing else. `height = tall(x)`, with `tall` imported as another name for `height`, called the variable or counted with it, and the same went for `b.height(x)` next to a variable `height`, for a macro that uses a function called like a variable or a type parameter at the call, and for one that calls `len` or `abs`. In a law this could prove something false.
- The variable of a macro is not the `state` that the calling file has under that name; the macro changed it before.
- In `xs.reduce(…)` and `xs.par_reduce(…)`, `acc` is the result so far also if the program has a constant or function called `acc`. In a function with its own parameters, `xs.reduce(0, |sum, n| => …)`, an `acc` is the one from outside.
- `f(.)` without a variable for one of the parameters is an error where it is written (E0101). It passed `none`.
- `b.rate` is the constant `rate` of `b`. Printed or put in a list directly, it gave `none`, and `xs.map(b.tick)` failed.
- `x.area()` calls the method of `x` before a function `area`, also where nothing says what `x` is. A function of that name with one parameter took its place, which in a law could prove something false.
- `f(.)` passes a constant or `state` of the file if there is no variable for a parameter.
- A parameter may be called like its type: `move(Pos: Pos)`, and `open(port: port)` for a type with a condition.
- `use std.core.traits.{Display as Shown}` works for every trait of the language: values in lists and in functions with type parameters ignored the method of such a type.
- A trait of the language that a file writes down for itself, as in `Drop = trait { drop(@self) }`, is that trait in every file. In an imported file a private one was ignored: `drop` never ran, texts and comparisons did not use the methods of the type. Its signatures count for the types of its own file: one with `add(self, other: Money) : Money` in the main file rejected the types of the standard library.
- `use b.{size as vol}`: `x.vol()` calls that function. It called the method `size` of `x`, if there was one, which in a law could prove something false.
- `#assert_size(T, n)` and `#{ … }` in an imported file are checked, and the routes of its private handlers are registered. Nothing said that they were left out.
- `x.put(v)` calls the method of `x` before a function `put[T](pile: Pile[T], v: T)`, and code that runs while compiling no longer calls a private method of another file.
- `super verify` prints counterexamples with the names of the source, and the lock file of the laws does not depend on which other files a program has.
- `super run --watch` and programs that embed Super keep every `state`, and running loops call the new code, when an edit puts a variable next to a macro or an import of the same name. A host finds functions, types and globals by the names of the source.
- What a law file imports is for the laws only. It could change what a name meant in the program itself, without a message.
- `use a.{f as g}` gives `f` another name in that file only. The name counted in every file of the program, and one like `index` or `area` could change what another module called. `use a.{f as g, g as f}` swaps two names, `+use a.{f as g}` passes the new name on, and giving two things one name is an error.
- Functions called `index`, `draw`, `bool` or `str` in a program no longer cause errors inside the standard library.
- A type that declares a trait with a type of its own (`Item: type = i64`) can use `Item` if another module has an `Item` too, and if the trait is imported under another name.
- A name in the braces that the module does not export is an error (E0101, or E0104 if it is private). It was ignored without a word.
- An import that is only there for its macros, for the cases of a `when`, or for a value computed while compiling is no longer called unused.
- Completion in the editors offers what the file can write: the names that it imports, under the names that it gives them.
- The examples in the README, the quickstart, the specification, the book and `examples/` list the names they import, so it is clear where each comes from.

- What the language provides without an import (`abs`, `round`, `len`, …) keeps its meaning unless the
  file itself imports another one. Before, `use std.net.http` turned the absolute value of an integer
  into a float and made `round(x, 2)` an error. `std.math.core` has `abs` for integers and `round`
  with places too.

### Generic types and functions

- Types take types as parameters: `Stack[T] = { … }`, `Tree[T] = { Empty Node(left: Tree[T], value: T) }`. Each use makes a type of its own, `Stack[i64]` or `Stack[str]`, with its own layout.
- Functions and methods do too: `largest[T: Ord](items: [T]) : T?`. A call finds the types from its arguments; they can also be written, `filled[str](["a"])`, and have to be where no argument shows them, `make[Point]()`.
- `T: Ord + Display` asks for traits. The body is checked against them where it is declared, so an error in it shows before anybody uses it.
- `[T]` and `{str: T}` are the types of lists and maps. What goes into such a list is checked while compiling, and `Dict[K, V]` of `std.core.collections` is a map with keys of any type. Elements that are only known at run time are tested when they arrive.
- `json_decode(T, text)` and `req.json(T)` fill lists, maps and types with parameters, and an error names the place: `items[2].price: expected f64, found str`.
- Functions with parameters can be passed as values: `xs.map(twice)`.
- What a function is told follows from its arguments where it can: `filled("a")` is `filled[str]("a")`, also inside another function with parameters. `S[i64]{…}` may stand in the head of an `if` or `for`.
- `#requires` and `#ensures` work on them; `#ensures` is decided for `i64`.
- Functions with type parameters can be overloaded, called as methods (`stack.top()`), call themselves that way, and be hidden by a parameter or variable of the same name.
- What reaches a list, map or channel of a known type is tested also when it went through a function without types: `m.a = "text"` on a `{str: i64}` is an error, and a wrong message in a `chan[i64]` stops the program where it is received.

### Traits

- A trait method with a body is there for every type that declares the trait and does not write its own: `describe(self) : str => "covers {self.area()}"`.
- Traits take types as parameters: `Container[T] = trait { … }`, `Stack[T]: Container[T] = { … }`. A bound may name them: `f[C: Container[str]](c: C)`.
- Traits ask for types and constants: `Item: type`, `Item: type + Ord`, `LIMIT: i64 = 100`. A type answers with `Item: type = str` and `LIMIT = 8`, and `C.Item`, `C.LIMIT` and `C.zero()` work in functions with type parameters. Types may have both without a trait.
- A type that is declared elsewhere gets a trait with `User: Loud = extend { … }`, in any file of the program.
- A trait may ask for a private method, `-turn(self)`, which only its own file calls. A private method of another file can no longer be reached by code that runs while compiling, or through a value of unknown type.
- `NAMES[0] = "a"` and `@NAMES.push("a")` are errors (E0301) if `#NAMES` is a constant. So is `NAMES[0], n = "a", 1`.
- `module.Type.{…}` keeps the type. The result was a record without a name.
- A variable of a block hides a function, type, module or constant of the same name up to the end of the block. It did so to the end of the function, which gave wrong values when the block had not run.
- A module that is imported by two `use` lines, `use bank` and `use bank.{open}`, keeps its private fields and methods within reach of its own functions.
- `#WAIT = 200.ms` and `#PAGE = embed "page.html"` can be used while the program runs. The compiler called them undefined. Constants can be computed from durations: `#LONG = WAIT * 3 + 1.s`.
- A variable with the name of a type is that variable everywhere. `P = P{x: 3}` followed by `P.show()` ran the method without its value, and passing `P` on passed the type.
- `{a, b} = value` changes the variables and states that are there, as `a, b = 1, 2` does, and a value of another type is an error (E0201). It could store a number in a variable for text.
- After a block with a variable named like a state, `hits = 2` stores in the state again.
- `_ => …` in a `when` over one value takes every value, as `else` does. It was accepted and never ran, so the `when` gave `none`.
- `when (a, b) { (S.A { x }, S.B { y }) => … }` takes fields out of several values at once.
- `print(User)` with a type is an error (E0201); it showed an internal number.
- `Shape.Square(4) =>` in a `when` takes only squares of 4. It took every square, whatever stood in the brackets.
- `Circle =>` and `Shape =>` in a `when` take the values of a type, or of every type with a trait. For several values the arm was accepted and never ran; for one value it was an error.
- `1 == true` is false in native code too when the types are only known at run time. It was true there. `when n { ready => … }` with a number `n` and a `bool` is an error (E0201), as `n == ready` is.
- `when (a, b)` over sums has to cover every combination also where nobody uses its value (E0202, with the missing ones). It just did nothing for the others. A `_` arm for each case is enough where another value is no sum.
- Patterns that are values or conditions are never called ambiguous (E0205): the first that fits runs.
- A record with more than 65,535 names is an error (E0201), and a constant map may have more. The compiler crashed at both.
- A condition in a pattern for several values, `(n > 5, _) => …`, is tested. It always held.
- The default of a field, `a: i64 = LIMIT`, knows only the names of its own file. A variable `LIMIT` at the place where the struct was made took its place.
- `for @text { … }` and `for @map { … }` are errors (E0301). They turned the variable into a list.
- `xs.sum()` on a list of texts whose type is not known stops with an error. It gave the texts in reverse with a `0` at the end.
- `index` and `err` can be assigned to in the loop or handler that they belong to.
- A macro argument that is used twice, `$x`, may have another type each time. `a: f64 = $x` followed by `b: i64 = $x` stored a float in both.
- Many expressions made by one macro call could be mistaken for each other by the compiler, and a test for one then stopped the program at another. Each has a number of its own now.
- `xs.map(wrap)` works also where another call says `wrap[i64](3)`, and `xs.map(wrap[i64])` passes the function for one type.
- A function over a trait that no type declares, as a library may have, is no error any more.
- `"_" => …` in a `when` over a text takes the text `_`. It took every text.
- A module that only another file imports is not there in this one (E0102). `socket.name()` was accepted, and failed when the program ran.
- `1.5.ms` is a duration in a variable too, not only in a constant. `abs` of a duration is a duration; it gave 0. A duration next to a value whose type is not known, as in `z + 3.ms`, is no error.
- A destructor no longer runs before the last use of its variable when the block ends in `panic`.
- `super lint` accepts `@self` in a method whose trait asks for it (S006).
- A type may be named `Range`, `Str` or like another name of the C runtime; such a program did not build natively.
- A parameter or field typed as a trait accepts every type that declares it, and sum types may declare traits. Before, no argument was accepted.
- What a type declares about itself now counts everywhere. `Display`, `Debug`, `Eq`, `Ord`, `Hash` and the operators used to work only where the compiler knew the exact type; inside lists, structs, maps and `_` values they were ignored. `[a] == [b]`, `contains`, `sort`, `min`, `group_by`, `print` and `assert_eq` follow them now. In particular, printing a list or struct that holds a `Secret` no longer shows it.
- A variable declared with a trait or `_` calls the method of the value that it holds. If it got a value of another type somewhere, the last assignment in the source decided, whether it had run or not: `k: Shape = Square{…}`, then `if … { k = Circle{…} }`, and `k.area()` was that of a circle.
- A value that is known by a trait only is tested where one certain type is expected. Before, a `Circle` passed as a `Shape` could end up in a variable declared as `Square`.
- `Drop` works: `drop(@self)` runs exactly once for each value, when its last holder goes away, at the same moment in the VM and in native code (§3.2 of the specification). It was accepted and never called.
- The defaults of a struct literal are computed in the order of the fields. The order used to change from one compilation to the next, and with it the result of defaults that change something.
- Files, sockets, TLS and WebSocket connections, database connections and pools, HTTP clients, rings, text builders and the terminal close themselves when nobody holds them any more, and a `Secret` is cleared. `close()` works as before.
- `!x`, `x[key]`, `for n in x` and `x.map(…)` work for types that declare `Not`, `Index` and `Iter`. `fail x` and `panic x` take a type that declares `Error`.

### Embedding

- Texts, structs and sums cross the C interface by value, in calls and in host functions. They used to arrive as opaque memory, and a text as nothing.
- `super_call` and `super_call_sig` return -1 when an argument does not fit, when a `T!` function fails, or when the number of arguments is wrong. They used to pass 0.
- Small integers in a signature (`u8`, `i16`) take the space they take in a C struct; they were read as 4 bytes.
- `super bindgen` writes only the declarations of the file itself, with correct types for private fields, sums and escaped texts, and functions that return a status and write the result to a pointer.

- A host function may call back into the running program. Numbers that do not fit the C type are errors instead of being cut, a layout wider than the element is refused, and a loop over a shared array no longer loses it.

### Language

- Seven more operators store what they compute: `%=`, `&=`, `|=`, `^=`, `<<=`, `>>=` and `>>>=`.
- A warning (E0308) names a call that converts a whole list there and back, because the function changes a parameter without a type: declare `@buf: [u8]`.
- Hexadecimal, binary and octal numbers may have a minus sign: `-0xff`.
- A text that ends inside of `{…}` is an error where it begins.
- `when` arms take alternatives and ranges: `0 | 1 => …`, `Shape.Circle { r } | Shape.Ball { r } => r`, `(Up, Down) | (Down, Up) => …`, `10..20 => …`.
- `#uses(files, net)` before a function says what it may touch outside of the program. `super check` works out what every function uses, through everything it calls, and reports the way to a service that is not allowed (E0601). The nine services are `files`, `net`, `env`, `process`, `clock`, `random`, `console`, `screen` and `native`.
- A dependency in `Pod.toml` may use no service unless its entry has them in `uses = […]`. `super add` writes that list for a new dependency.
- `#memory(limit)` before a function says how many bytes a call may have in use at once.
- `#never_panics` before a function: `super verify` has to show that every call returns.
- Tests with parameters hold for all values: `test "…" (xs: [i64]) { … }` runs for a hundred of them, and a failure is reported with the smallest values that still fail (`std.diag.cases`).
- `#replace(function, |args| …)` in a test puts a closure in the place of a function until the test ends.
- A `(` at the beginning of a line begins a new statement, as `[` does. It was taken for the arguments of a call in the line above.
- `shared` may be the name of a variable or field again.
- The mark `(+)` of a loop is gone. It computed a sum and dropped it; `par xs { total += it }` is the form that gives one. The attributes `#template_html` and `#template_text` are gone too: they only repeated the check that `HtmlTpl.compile("…")` has.
- `@x.f()` checks what comes back in the same way as `f(@x)`. A variable that a function had made absent, or had given another type, kept its old one, and the VM and native code could print different numbers.
- Two lists may change places in a loop (`a, b = b, a`) without a copy in native programs; each round used to copy one of them.
- In a text, `{…}` around something that is no expression is text, but the holes inside it now count: `"{\"n\": {n}}"` used to keep `{n}` as written. `std.sec.vault` answered its status requests with the word `{sealed}` because of it.
- An unused import of a standard module is reported (E0305), as those of other files were. It is a warning in release builds too; `SUPER_DENY_UNUSED=1` makes it an error. Calling an imported function as a method, `x.sqrt()`, is a use of the import; it was not counted.
- A channel equals itself. `a == a` was false for a channel, and for a struct that holds one.
- `when` and `select` are values anywhere: `size = when n { … }`. That was a syntax error outside the last line of a block.
- `len(x)` and `x.len()` call the type's own `len`, also when the type is only known at run time; `len(x)` was 0 for such a value. For a value that has no length it is an error now.
- An assignment to something that is no variable, field or element (`none = 5`, `f() = 3`) is an error; it did nothing.
- `it` stands for a function wherever one of one value is expected: `xs.count(it > 3)`, `users.max_by(it.age)`, `twice(3, it * 10)`. It used to be an undefined name outside of pipelines.
- New methods of arrays: `position`, `binary_search`, `min_by`, `max_by`, `take_while`, `skip_while`, `partition`, `sorted`, `sorted_by`, `reversed`, `unique`, `zip`, `chunks`, `windows`, `flat`, `flat_map`. They and the older ones work on ranges, and a range has `len()`.
- `@x.show()` where `show` takes `self` without `@` is an error (E0301). In the VM the changes that `show` made to its own copy came back into `x`, natively they did not.
- `fs_walk` gives every file below a directory; it stopped at 1,024 without a word. It does not follow links to directories. `fs_is_link` is new.
- `return` can end before a closing bracket: `(find(id) or return).name`.
- `ch.try_send(v)` and `ch.try_recv()` do not wait.
- `min`, `max` and `clamp` of integers are integers; they went through `f64`, which changes numbers above 2^53.
- `m[3] = v` on a map says that its keys are text.
- A map equals the same map written another way: `counts = {}` filled by key, and `{"a b": 1}`. They compared as different when a key was not a plain name.
- `ch.recv()` has type `T?`: a closed, empty channel gives `none`. The compiler used to call it `T`, so `none` could reach arithmetic unannounced.
- `return world` for a `state world` that holds an array, map or struct returns its value. It was refused (E0401), which now is only about the place, `@world`.
- `value.name(…)` no longer reaches a function that only some other file imports. With `std.math.linalg` and `std.math.ad` in one program, `x * x` on an untyped `x` called the wrong `mul`.
- A second function with the same parameter types is reported once (E0206), without further errors about its parameter names.
- An error that `main` fails with is printed (`error: gone`) and the exit status is 1. Such a program used to end silently with status 0.
- A call that may fail on a line of its own gives warning E0307: its error would go unnoticed. The standard library had 9 such places outside its tests; a full `io_uring` queue could make `std.io.fs` wait for an operation that was never started.
- `xs.map(f)` calls `f` whenever its value is a function. If the compiler did not know that, as with `f = adder(5)` and an `adder` without a declared result, the list held the function itself, once per element.
- Changing a captured local inside a function value or a task is an error (E0306). Function values capture copies, so such a change was silently lost.
- `<`, `<=`, `>` and `>=` between values without an order, such as `none < 3` or `"a" < 3`, stop the program; they answered `true` or `false` at random. Arrays of mixed integers and floats, and enum cases, now order correctly.
- An `@` argument is read after the other arguments, so `@xs.push(@xs.pop() or 0)` and `@b.add(@b.add(1))` keep what the inner call changed. It was silently lost.
- `@` before a chain is about every call in it. `@xs.pop().name` and `@r.next()[0]` changed a copy, without a word.
- Where the type of `x` in `x.method(a)` is known only when the program runs, `a` is tested for what the method declares. It was not, so that a wrong value went on to give a wrong result, and a list could come back from `x.method(@list)` with elements of another type. If a function had the name of the method, the value was tested for what the function takes, which stopped correct programs.
- A function that is a value tests its arguments: in `apply(half, x)`, `xs.map(half)` and `|n: i64| => …`, a value of unknown type went into `half(n: i64)` as it was.
- `or` after a value that is never missing is an error (E0309). `a == 1 or b == 2` was accepted and gave only `a == 1`; two conditions are joined with `||`. In a generic function the rule looks at the function itself, not at its copies: `x or y` may be needed for one type and not for another.
- A call without a value in front of it never means a method. `load(7)` took the function `load` of any type that had one, `min(3, 5)` without an import was `Duration.min(3)` where `std.sys.time` was in use, and a function value `double` was not called where a type had a method of that name. The first two are errors now, and the third calls the value.
- `@index.add(1)` and `f(@err)` change a variable that is named `index` or `err`; the change was silently lost. `index[0] = 1` was an error.
- `@a.n = 1` and `@xs[0] = 1` write the place; they were silently ignored. `@n += 1` on an ordinary local adds to it.
- A slice or a row of a nested array may be returned, stored, sent and captured, as the value it is. E0402 is gone.
- Braces in an arm hold a block unless they read as a map or record. `{ n: i64? = none … }`, `{ out += x }`, `{ xs[0] = 1 }`, `{ a, b = b, a }`, `{ #assert(ok) }`, `{ n * 2 }` and `{ -1 }` were syntax errors there.
- A type may contain itself (`Expr = { Num(value: i64) Pair(left: Expr, right: Expr) }`) in native builds too. The C compiler refused such programs, also when two types contain each other.
- `out += piece` appends in place on every backend, also as the last statement of a block and for fields (`self.out += piece`). It copied the whole text each time, so building 3 MB took minutes.
- Text is shared in the VM like arrays and maps are. Reading one from a variable, a field or an argument copied it.
- `@self.items.push(x)` appends in place also when the field has no type and when `x` reads another field of `self`. It copied the whole array each time.
- A quote inside the braces of a string, `"{f("x")}"`, which ends the string there, is reported with a hint to write `\"`.
- An integer literal that does not fit in 64 bits is an error, and `-9223372036854775808` has its value. Both were 0.
- Keywords may name fields and map keys: `{type: "word", for: 2}`. `{name, type}` takes a variable called `type`, and a name alone next to a quoted key, `{host, "x-id": 1}`, is no longer dropped. `for type in types` works like a variable called `type`.
- A line that starts with `[` begins a new statement instead of indexing the line before it.
- A `select` that ends a function or block gives the value of its arm, as `when` does; it gave `none`.
- Maps with the same entries are equal however they were written: `{a: 1} == {"a": 1}`, and `m = {}`, `m["a"] = 1` too. They were different when one of them was written with quoted keys.
- `@cell -= n` changes a `shared` cell atomically, like `+=`. It stopped the program. The number both give may be used as a number: `id: i64 = @next += 1` was an error. Cells made by `a, b = shared 0, shared 0`, or taken from a list in a `for`, may be changed in tasks and function values; that was reported as a lost change (E0306).
- `after n` in `select` takes a number of milliseconds, so that a timeout can be computed. Only literals such as `after 5.ms` were accepted.
- Native builds run tasks that use variables around them, as in `spawn work(k)`. They saw `none` instead of the value.

- A product in a loop could be computed too early. `for i in 0..4 { sum += (i < 2 ? i : base) * 10 }`, a `state` that the loop changes, and a variable changed by an `@` call gave wrong sums, on every backend, and `super verify` could prove a false law about such a loop.
- `x = arr_push(x, v)` no longer copies the list each time in a program where some list holds values with a `drop` method; 40,000 of them took 17 seconds in the VM.
- `@box.part.change(…)` no longer copies the part for each call in a program where some type has a `drop` method. Where the part held a map, or a list without a declared type, all of it was copied: 8,000 entries took the VM 5 seconds of processor time and now take 0.02. What the call replaces is dropped during the call, as in programs of the compiler written in Super.
- Templates given as text to `compile_html` and `compile_text` are checked while compiling wherever the call stands, by the same rules as at run time. Before, calls followed by `or` were missed, `{{#if}}` inside `{{#for}}` was refused, and so was a value after a `=` inside an address.
- `panic err` stops with the text of `err`; it stopped without one.
- Native programs take slices of a long text without measuring it again for each.
- `x + 0` and `x * 1` call the type's own operator; they gave back `x`.
- The name of a type is not a value of it: `x: User = User` is an error. It was accepted, and `x` was `none`. As an argument, a type still tells a decoder or a `t: type` parameter what to make.
- `+=`, `-=`, `*=` and `/=` call the type's own operator, for variables, fields and elements. They were accepted and then stopped the program. `text += value` shows the value with its `Display`, as `text + value` does.
- A type can have several overloads of an operator, such as `v * 2.0` and `v * w`. The first one was always called. The right side of an operator is checked, and an operator that a struct does not have is an error of the check.
- A method that is overloaded by type is selected by its arguments also when the type of the receiver is known only at run time.
- An index that is no integer stops the program: `xs["a"]` read the first element, and `xs["a"] = v` overwrote it. The same goes for the bounds of a slice.
- A range is the list of its integers: `(2..6)[1]`, `(0..3) == [0, 1, 2]`, `r + [1]` and slices work, and a range that is changed becomes a list.
- A task that changes a `state` is an error (E0302), also when a function that it calls does it. The change was silently lost. So is changing `xs` in the body of `for @xs` (E0306).
- Types, module values, fields, variants, parameters and entries of a literal that are defined twice are errors (E0206). One of the two won, not always the same.
- `break` and `continue` outside of a loop are errors (E0001), also in a function value within a loop.
- A module value whose initializer calls a function that reads a later module value is an error (E0101). It saw `none`.
- A field that only some variants of a sum have reads as `T?`. It was typed `T`, and `none` came out for the other variants.
- `ensure x != none else { … }` makes `x` a plain `T` only if the block leaves.
- A function value that is called with a wrong number of arguments stops the program with a message.
- Values nested deeper than 32 levels compare correctly, and values of any depth are released; the VM overflowed its stack at about 60,000 levels. `shared` cells compare by content.
- `(` at the start of a line begins a new statement also after a line that ends with `.name`.
- Code nested more than 1,000 levels deep is an error; the compiler crashed.
- `text[i]` and `text[a..b]` in a loop no longer start from the front of the text each time. Going through a text of 80,000 characters by slices took 1.6 s in native programs.
- Native programs: a struct assigned to an `@` parameter as a whole reaches the caller; joining a text and a very large or small float no longer writes past a buffer; `index = …` in a `for` keeps the bounds check; large functions with a text parameter compile.

- Durations calculate: `2 * pause`, `pause / 3`, `-pause`, `a / b` (how often `b` fits into `a`) and `a % b`. In native programs some of these gave numbers without the unit, and others were refused.
- `x or err { … }` after a `T?` is an error (E0202). Its block could never run, and `none` came out where a value was expected; write `or { … }`.
- A default that needs itself, as in `Node = { next: Node? = Node{} }`, is an error (E0201). The compiler ran out of stack.
- `embed` of a directory is an error; it gave an empty text.

### Types with a condition

- `Month = i64 where 1 <= it && it <= 12` declares the numbers from 1 to 12 as a type. The condition is checked where a plain value becomes a `Month`: in variables, fields, parameters, results and decoded data. `m: Month = 13` does not compile, and `Month.of(n)` gives a `Month!` for values that are not known before (§3.2 of the specification).
- `super verify` takes the condition of a parameter's type as given, so laws need no `ensure` for it.
- Hover, completion, the grammars and a snippet of the editors know these types.

- `super run --watch` checks a kept `state` against the conditions of the new version.

### Types

- Types are checked. Two known types that cannot meet are an error (E0201), wherever they meet: results on every path, arguments and their number, bindings, assignments, fields, array elements, operators, conditions and the branches of `if` and `when`. Before, most mismatches were accepted, because the checker took `i64` for everything it did not know. What is not known is now the dynamic type `_`, which fits everywhere.
- A `T?` or `T!` where a `T` is needed is E0202 in every position. A test such as `if x != none { … }` or `ensure x != none else { … }` makes `x` a plain `T`.
- A function that declares a result must give one on every path. `fail` needs a result `T!`.
- A struct literal must give every field that has no default, unless the field's type is `T?` or `_`. Unknown fields and variants are errors (E0103), and so are unknown type names (E0101).
- Conditions are `bool`. `+` no longer joins text and a number that is known to be one: write `"{n}"`.
- A method runs only on its own type. `xs.push(1)` on an array used to call the `push` of any type that had one, and did nothing; it is now E0101, or stops the program if the type is not known before.
- A `_` value that reaches a binding, argument, field or result declared as a number, `bool`, `str` or struct is tested there, on every backend. A wrong one stops the program with ``expected `i64`, found `str` ``; it used to pass through.
- Functions that share a name and differ only in the struct they take now call the right one. An ambiguous call is reported at the call.
- `.{…}` as an argument, field value or array element builds the declared struct, with its defaults. `-1` and `limits.MAX` as `when` patterns compare; they matched always.
- A struct may consist of methods only. A field named `align` reads its value; it always read 8.
- `print(a, b)` is an error; it printed only the last value.
- What a function stores through `@` is tested when it comes back, and a variable cannot be lent as something that it may not hold.
- Whole numbers that join a list of floats become floats: `([1.5] + [1])[1] / 2` is 0.5. It was 0.
- `main() : i64!` ends with the same status everywhere. Native programs used its number as the exit status, the VM did not.
- Setting an `@` parameter counts as using it.

Found by the checker and fixed in the standard library: vault operations on a sealed vault returned `none` instead of the error; failed `accept`, timeouts and failed writes in `std.net.http` lost their error; text alignment in `std.gui.ui` had no effect; `mime` searched for parameters from the start of the header.
- Built-in methods are checked like others: `"a".abs()`, `7.ms.round()`, `5.map(it + 1)`, `xs.sum(1)`, `5.to_str(1)` and `7.ms.len()` are errors. The first two gave 0, and the others stopped the program or lost the argument.
- `m.map(it)` on a map or record knows that `it` is a key, so a text.

### Compile time

- Code in `#NAME = …`, `#{…}`, `#if`, `#for`, `#name(…)` and quotes runs in an interpreter with the meaning it has at run time: functions, loops, structs, sums, maps, text and errors. Before, it knew little more than integer arithmetic and took much of the rest for zero or nothing.
- Constants may stand in any order and use plain module bindings. What depends on the running program (`state`, tasks, printing, host functions with effects, a type with a `drop`, the text of a function) is E0501, and so is code without an end.
- `T.fields`, `T.field_types`, `T.variants`, `T.name`, `T.size` and `T.align` describe a type, and `value.(#name)` reads a field by name.
- Quotes hold several statements and bring their own variables. A function that takes and returns quotes is a compile-time function.
- `#unroll(N)` keeps the results of the loop, `#simd` is an error where rounds cannot run side by side, and an unknown or misplaced attribute is E0001. `rewrite`, `#system` and `#blocking`, which did nothing, are gone.
- `.{…}` and `[.{…}]` become the struct that a function or constant declares as its type, with its defaults and methods; they stayed plain records. `#symmetric` functions take their arguments in both orders here too.
- The parts of a text in braces are ordinary expressions everywhere.
- The types of code that runs while compiling come from the type checker, as those of the running program do. They were guessed from the values, so `x: f64? = none` followed by `x = 3` kept a whole number, `m += 10` could leave a `Month` with 15, `.{x: 1}` in a list stayed a record, and an overloaded function could be the wrong one.
- Also as in the running program there now: own `next` methods are asked for one element at a time, a closure keeps the variables it uses, `it` of an outer loop stays in a `when` over several values, `@` arguments that overlap are written back in the same order, and maps with many keys are fast.
- That holds too for functions which contain `#if`, `#for`, `${…}` or `value.(#name)` themselves: their types are those that the replaced code has.
- Variables of quoted code never meet those of the code that is put into it. `'{ t = 1 ${b} + t }` with a `t` in `b`, or a quoted swap with a `tmp`, gave wrong values.
- Quoted code may hold `#if`, `#for`, `value.(#name)` and calls of functions that quote; the compiler crashed at some of these. `acc` works in a quoted `reduce`.
- `#BOX = boxed(1)` and `#boxed(1)` find the types of a generic function from the arguments.
- `for @y in it` inside `for @xs` changes the list; the change was lost.
- Code that doubles itself, and `#for` over millions, ends in E0501. It could take all memory.
- A failed `#assert` says what failed.
- Recursion with deep brackets ends in E0501. It could crash the compiler.
- Code that runs while compiling gives what the same code gives when the program runs. An own `eq`, `cmp`, `display`, `hash` or operator of a type was left out there without a word, `@` arguments and indices were worked out twice or too late, and a range was shown as a list. `_`, own `next` methods, `find(it > 1)`, `group_by`, `variance` and functions of `std.core.str` were missing altogether. A test runs the same functions both ways and compares.
- Reading a field or an element, and methods that change their value, no longer copy the whole value there, so longer computations fit into the 20 million steps.
- Copies of large values count towards the steps that the compiler takes for one expression, so code that copies without end stops with E0501 instead of taking all memory.

### Pipelines

- `keep` and `map` before a reduction run in written order, one element at a time, without arrays in between. `any` and `all` stop early. `xs.reduce(start, acc + it)` folds, and every step takes an expression or a function.
- A step with a wrong number of arguments is an error.

### JIT

- A loop with an `if` statement, or with operators on parameters without a type, stays in machine code. It went back to the interpreter in each round.
- A hot loop over a list goes on in machine code from where it is, as loops over numbers did. A program that is one long `for item in list` stayed in the interpreter: 5 million numbers took 235 ms.
- The VM compiles hot functions and loops to machine code while `super run`, `super test` or an embedding program runs: integers, floats, `bool` and dense arrays of numbers, on Linux, macOS and FreeBSD with x86-64 and AArch64, and on x86-64 Windows. Everything else is interpreted as before, and output, errors, traces and exit status are the same. `SUPER_JIT=off` turns it off; `SUPER_JIT_THRESHOLD=n` sets after how many calls or rounds a place is hot. Embedders have `Vm::set_jit` and `Vm::jit_stats`.
- It replaces a "JIT" that recognized two fixed loops. `JitEngine`, `disassemble_native`, `run_ecs_integrate` and the opcodes `ShlImm`, `LoadFieldOff` and `StoreFieldOff` are gone from the Rust API.
- `super disasm --jit FILE` prints the machine code of every function that can be compiled, and for the others the operation that keeps them in the VM.
- `super pod pack` runs the tests of the pod a second time with every function compiled at its first call.
- `super run --jit` still runs a cached C23 build. If there can be none, the program runs in the VM as usual.

### Hot reload

- `super run --watch FILE` (`-w`) runs a program and swaps in new code when one of its source files changes. The next call of a function runs its new version, `state` keeps its value, and a `main` that has ended runs again. Errors are printed and the old code goes on. Before, no command reloaded anything.
- `state` values are fitted to types that changed: fields come and go, integers become floats, sum cases are found by name. What cannot fit starts again and is reported with the reason.
- A function value calls the new version of a named function. An edited lambda that a `state` holds goes on with its old code, which is reported.
- A served `App` takes over declared routes that were added, changed or removed.
- Embedding: a loaded program keeps its module bindings between calls; every call used to start from the initializers. `Engine::reload_module` keeps `state` and returns a `Report`, or the errors, which leave the running version as it is. In C, `super_reset_count`, `super_reset_name` and `super_reset_reason` tell what started again, and `Engine::reload` in `super.hpp` returns it.
- Removed from the Rust API: `StackPool`, `DataStack` and `JitEngine::hot_reload`, which had no effect on running programs. `Vm::new` takes no stacks.
- The swap takes well under a millisecond, and the analysis before it 3 to 180 ms in the programs measured; §6.5 of the specification has the numbers.

### Examples

- `examples/doc_generics` shows types and functions with parameters. `scripts/build_examples.sh` builds every example and benchmark program with `--release`, in CI too.
- Examples 06 to 10, 14 to 17, 19 and 20 do the work their names promise; several only counted things. 07, 09, 14, 15, 16, 19 and 20 run real servers on a local port, 06 has friction, spin and a quadtree, 08 shards with expiry and eviction, 10 and 17 read real text. Chapters 38 to 42 of the book describe the new programs.

### Tools

- `super pod extract` and `super pod verify` stop unpacking at the size limit. A small hostile archive could fill the memory, because the limit was only tested afterwards. Names with `\` or `:`, which lead out of the directory on Windows, are refused everywhere.
- `while at != none { at = before(at - 1) }` is accepted for an `at: i64?`. The right side was read as if `at` could be missing there, and refused with E0202.
- `super install app` remembers where the Pod is from every directory. It wrote down the path as it was typed.
- `super bindgen` leaves generic types out of the header, where `Box[i64]` is no name, and no longer takes a law of the same name for a second version of a function.
- `super test` does not run a file again whose tests passed and touch nothing outside of the program, until the file, an import, the compiler or a `SUPER_…` variable changes. `--all` runs these too. The tests of the library take 15 seconds instead of 50 the second time.
- `super uses [PATH]` prints what every function of a file or Pod may touch.
- A function that calls `json_decode` needs no `native` in its `#uses(…)`. It was refused with E0601.
- The `tag`, `branch`, `rev` or address of a dependency cannot begin with `-`. `git` took such a text for an option, and with some of them a `Pod.toml` from elsewhere could start a program during `super fetch`.
- `super doc` lists exported names that have no comment, and shows the `+` before those that have one. It left the first out.
- `super fmt` and `super lint` take files with a tab or another white space behind a `///` comment. `fmt` stopped there with an internal error.
- The marks for failed assertions were lost where the optimizer removed code, so an `#assert` could count as output of the program.
- The benchmark harness is written in Super: `super run benchmarks/runner.sr` measures, `benchmarks/report_page.sr` writes the pages, and `scripts/check_docs.sr` compiles every example of the documentation.
- The benchmark was measured again under protocol 2.1.0, and Super no longer leads it. All programs were written anew: those in the other languages had not been as well tuned as those in Super, and some did more work. Now each is as fast as we could make it in its language, with the compiler options that suit it. Nim takes part as the eleventh language. Every program is timed 30 times instead of 10, and its memory is the median of all runs. The standings are in `docs/REPORT.md`, and how to repeat them in `benchmarks/REPRODUCE.md`.
- `proc_watch` told too much memory for programs that need less than the one that starts them: it could count the copy of the starting program as which a new one begins.
- Every example of the README, the website, the specification and the books is compiled in CI, and those that print are compared with the output beside them. Many used names that they did not define.
- The site shows every example program in full; the longest were cut after 300 lines and did not compile when copied. No page scrolls sideways on a phone, all documentation pages load the font of the site, and the page numbers in the book's own references are right.
- The language server, the grammars and the snippets know generic types: hover shows `Stack[T]` as it is written, a type parameter can be renamed and followed, and the outline lists a type once. Definitions of methods, fields and variants are found, and in a file outside of any project the search for names no longer goes through every folder below.
- Editors: variables and parameters inside a generic type or function are found and renamed every time. With two copies of the code in the program, `Stack[i64]` and `Stack[str]`, a rename could come back empty. Parameter help and hover write a result as the formatter does, `most(a: i64) : i64`.
- `install.sh` starts the downloaded program once before it replaces the installed one. The Linux bundles need glibc 2.39 or later; where it is older, the installer says so and names the way to build from source.
- `SUPER_REF=main` makes `install.sh` build that branch or tag from source. A branch that does not exist is an error; it installed another one.
- Editors: go to definition, references and rename work across the files of a project, in the holes of texts and in the files with laws. Before, renaming an imported function left its definition as it was, and renaming a variable or a type did nothing. A rename that would not compile is refused and says why.
- Editors: a mistake in an imported file is shown at its `use`; it was drawn over unrelated lines of the open file. Messages carry their code, closing a file removes its marks, unsaved files count for the files that import them, and positions are right after letters outside of ASCII, in paths too.
- The VS Code extension finds `super` where the installer puts it, brings the library it needs, and has tasks and commands for `check`, `test`, `lint`, `fmt` and `verify` with marks in the editor. It started `super-lsp run`, which does not exist. The Zed extension works outside of the author's machine.
- `embed` of a file that is not there is an error at its place (E0102).
- Editors: `#NAME` constants are found, renamed and explained like other names, functions have their colour where they are called, and calls and braces inside the holes of a text are coloured to their end. The extensions for VS Code, Zed and Neovim are started in real editors in CI.
- `super test` reports every test that fails; the first one used to end the tests of its file. `--filter TEXT` runs the tests whose name contains a text, `--failed` those that failed the last time, `--list` prints the names, and `--slowest N` shows which tests take the longest.
- `super test .` leaves out `vendor/`, `super new --macro` writes formatted files, and `super disasm … | head` ends without a panic.
- `laws.lock` holds the laws of the Pod only, and checking one file keeps the entries of the others. On a terminal, a failed build no longer erases the last line of the error.
- `super build FILE` outside a Pod always writes `target/<name>`. Programs with channels or tasks went next to the source.
- An error that two checks find is printed once.
- After a server has ended, Ctrl-C stops the program again; the signal was swallowed.
- `super check` on a file outside a Pod no longer writes a `.check.c` next to it, and works without a C compiler.

### Text

- `split`, `lines` and `join` of long texts are 4 to 170 times as fast: they counted characters from the start for every piece, or copied all that was joined so far. For 20,000 lines (0.9 MB), `split` went from 5.7 to 1.2 seconds in the VM and from 4.5 to 0.14 in native code, `join` from 0.9 to 0.04 and from 2.9 to 0.02.
- `url_encode`, `url_decode` and `base64_encode` work on the UTF-8 bytes of text; they replaced every other character with `?` or produced invalid escapes. `std.net.url` and `std.sec.encoding` share one implementation, and `url_decode` leaves `+` alone (use `form_decode` for form data).
- Checksums and LZ4 of text cover its UTF-8 bytes. Prefix, suffix and last-character helpers in twelve modules counted bytes but indexed characters; GUI text fields accept and delete any character.
- `serve_file` sends every file byte for byte; images arrived as an empty 200. Its ETag covers the whole file, so an edit in the middle is no longer answered with 304.

### Contracts

- `#requires(cond)` in front of a function is checked at every call, in every engine and every build. `#ensures(cond)` becomes a law about the function, `name.contract`, which `super verify` proves or tests for all arguments that meet the requirements. In it, `result` is the returned value and `old_x` the value of an `@x` parameter before the call. The idea is from Rattle: see `docs/COMPARISON.md`.

### Verification

- A law that the solver cannot decide is run on *every* input of a small domain, as large as there is time for, before it counts as `tested`: `bounded` then names the domain, such as "texts of up to 4 of the characters `a0`". If that is the whole type, the law is `proved`. This works for digests and other host functions that always give the same, and for types with a destructor.
- A law that starts tasks is `tested`, as tasks may run in another order the next time; it could be `checked`. Shared cells and channels in a `state` are new for every sample. They kept what the samples before had left in them.
- `super verify` gives each law 10 seconds, and a law that would need gigabytes stops with a reason; one law of the standard library took 7 GB.
- False laws that could be proved are not any more: about a record literal that gives a key twice, about types with parameters whose arguments contain a `:` and that define `Eq` or `Display`, about an entry of a sum, and about the length of something without one.
- A law that fills the memory or nests values thousands deep no longer ends the whole run. A law about the clock or random bytes is `tested`, not `checked` (a value that the setup of the program read from the clock counts too), and one that a waiting host function delays past its time is `unproved`.
- Laws about loops with any number of rounds are proved. `#invariant(cond)` in the body of a loop says what holds in every round, `#decreases(n)` why the loop ends, and `super verify` shows both by induction. Programs do not contain these lines.
- Products of unknown numbers, squares and sums of them are compared by algebra before the solver sees them.
- Claims about loops and contracts only look at values. One that stores, lends or jumps is an error, and one that calls a function which changes a `state` or a shared cell proves nothing. Such a contract could make a false law pass.
- A contract may use macros. The compiler said that the names in them are not defined.
- Laws about floats and about buffers in memory are run on every input of a small domain too, and are `bounded` instead of `tested`. Laws of ten library modules now state their inputs so that all of them can be run. Of the library's 1,470 laws, 66 are only `tested`; there were 119.
- `bicgstab` of `std.math.linalg` could stop before the answer was good enough, because the error that it kept count of had drifted away from the real one. It measures the real one before it stops. A law found this.
- `Engine.eval` of the embedding interface leaves the claims about loops out, like every other way to run a program.
- `super verify` reports one of six outcomes per law: `proved`, `checked`, `bounded`, `tested`, `falsified` or `unproved`. Before, sampled laws were reported as proved, a `#proof` could pass a false law, and code the evaluator did not support counted as success.
- New prover: symbolic execution of the law's own bytecode, bit-blasting, and a SAT solver written in safe Rust. Counterexamples are replayed on the VM before they are reported.
- Laws run on the VM with the real host functions. Inputs are generated for the declared parameter types, and counterexamples are shrunk.
- Laws about floats are proved: arithmetic, comparisons, conversions and rounding are encoded with the bits that the processor gives, NaN and `-0.0` included. Texts with characters outside of ASCII, cuts at unknown places and lists of unknown length up to a bound are understood as well. In the standard library this took the laws that hold for all inputs, or up to a length, from 257 of 1,215 to 810 of 1,470, with two minutes for each.
- Laws about raw bytes are proved as well: joining, cutting, searching, masking, CRC-32 and hexadecimal text are worked out bit by bit. A cut inside a character and a write to a list of mixed values at an unknown place are followed exactly.
- Two HMAC results with different keys and messages could count as the same one, if the text of an unknown number was followed by the start of the next argument. Such a law was called `proved`. The prover also reads lists of floats and ranges as bytes the way the program does, and gives up on byte data that grows without end instead of taking all the memory.
- Most goals no longer need the solver. For every word the prover works out an interval, known bits, a remainder and a small set of possible values, and passes these up and down the terms until there is a contradiction or an input that fits. On twelve slow modules of the standard library it answers about three times as many questions in the same time. Division by a constant has a smaller circuit, too.
- `super verify` decides several laws at the same time. `--jobs N` sets how many. Laws that read the input, print, open windows, start programs or read the environment run alone after the others. Before, two laws about the same input or window could disturb each other, and both came out as `falsified`.
- `super verify` tries shorter lists with larger numbers when more time gives no new inputs of the kind it has just run. A law could say less with a longer `--timeout` than with a short one.
- The solver keeps its clauses in one piece of memory, and conditions that have no input in common are decided separately, so more laws are settled in the same time.
- Laws can have lists, maps and types that contain themselves as parameters. Rounding is proved for floats of any size.
- `--require-proved` rejects laws that were only tested. `--locked-laws` also covers the helpers a law calls. A hash is that of the words in the source, without white space and comments, so both compilers make the same ones. Hashes in an existing `laws.lock` change once.
- `[verify]` in `Pod.toml` no longer has the keys `laws` and `proofs`, which did nothing. Laws and proofs are found beside a module, in `src/` and in `laws/`.
- The laws of nine stdlib modules described local copies of the code. They now call the real functions, and `scripts/lint_vacuous_laws.py` rejects laws that do not. `scripts/mutate.py` no longer counts mutants that fail to compile as caught.

Fixes in the standard library, found by the new laws:

- `sec.secret`: `seal` lost non-ASCII text and reused its key block every 32 bytes. Blobs sealed by earlier versions still open; seal long secrets again.
- `sec.csprng`: `fill(n)` above 1 MiB returned fewer bytes than asked for. It is now an error.
- `html.parse`: a `<` inside a script or style swallowed the text after it, and `data-href` was read as `href`.
- `core.collections`: `i_sdiv(i64::MIN, d)` returned a result with the wrong sign.
- `data`: NaN compared equal to every number in filters, and sorting an integer column that holds `i64::MAX` failed.
- `core.regex`: a class did not end at its `]`, quantifier characters, `[` and escapes in a class were refused or misread, and ranges outside the common ASCII characters failed. `\d`, `\w` and `\s` work inside a class. `RX_ORDER` is gone.
- `core.uuid`: `parse` read characters that are no hex digits as zero, and `from_bytes` kept negative bytes.
- `core.bytes`: negative numbers were written wrong, and `put_str` wrote `?` for `{`, `}` and everything outside ASCII. `skip`, `bytes_repeat`, `bytes_trim` and `bytes_prefix_at` handle negative arguments. `ASCII_SAFE` and `ascii_index` are gone.
- `core.decimal`: products, quotients, `modulo` and comparisons that need more than 64 bits on the way were garbage. `checked_div` fails when the result does not fit, and `/` keeps fewer digits. Texts with 18 fraction digits parse, and `to_f64` rounds once.
- `core.str`: `common_prefix`, `compare` and `extract_uint_after` mixed bytes and characters, the character class tests accepted empty and longer texts, and `split_nth` failed on an empty separator.
- A module can have several law files: `x.topic.law.sr` guards `x.sr` like `x.law.sr` does.
- `data.column`: the mean of large integers overflowed, and `smallest` and `largest` depended on where a NaN stood.
- `fmt.csv`: a row with one empty field was lost, and a `\r` inside an unquoted field was dropped.
- `fmt.bin`: varints of negative numbers and of values from 2^62 on were wrong, and a huge length passed the check in `unframe`.
- `fmt.mime`: a parameter without a value swallowed the next one, escapes and missing end quotes were misread, `type/` was accepted, and parameters after the 32nd were dropped.
- `fmt.protobuf`: a length near 2^63 passed the bounds check, and field numbers above 2^29 - 1 were accepted.
- `fmt.toml`: floats with an exponent, `inf` and `nan`, integers in base 2, 8 and 16, all escapes, and commas inside single-quoted strings are read; numbers that do not fit are refused. `toml_encode` groups keys by section. New: `toml_parse_float`, `toml_array_items`.
- `fmt.xml`: line ends and white space in attributes are normalised, and forbidden characters, `--` in comments, a late `<?xml` and malformed processing instructions are refused, by the writer as well. New: `xml_chars_ok`.
- `fmt.yaml`: `[a}` looped forever, negative integers were written as strings, 19-digit integers were not read, and missing commas were accepted. Block scalar headers and all escapes work. Anchors, aliases, tags, directives and complex keys are errors instead of being misread, and nesting is limited to 256. `yaml_opens_quote` is gone.
- `fmt.xlsx`: numbers below 1e-300 were written as 0 and those above 1e308 dropped, decimal text was not read exactly, rows out of order were misread (now refused), and empty rows at the end were lost.
- `math.complex`, `math.quat`, `math.geom`: small numbers were treated as zero: dividing by one, its square root, its rotation, and segments shorter than 1/1000 gave wrong results. `seg_aabb` compared bounding boxes only. The text of a complex number is `1-2i`, no longer `1+-2i`.
- `math.stats`, `math.fft`: `correlation`, `zscore` and `fft_peak_bin` returned 0 for data of small magnitude, and values on a histogram edge fell into the neighbouring bin.
- `math.special`: `sp_choose` was off by one for large results, `bessel_k0` and `bessel_k1` were wrong for tiny and large arguments, `bessel_jn` was garbage for orders above the argument, and `zeta`, `lgamma`, `bessel_i0`, `bessel_i1`, `bessel_yn`, `erfc` and Lambert W failed or lost digits near the ends of their range. New: `erfcinv`, `sp_sin_pi`.
- `math.algebra`: `ModP` works for every modulus (it overflowed above 2^31.5), the compensated sums return infinity instead of NaN, and `Normal.quantile` is finite for tiny probabilities.
- `math.ad`: the derivatives of `x^c` at 0 and of `powd` for a base below 0 were NaN.
- `math.linalg`: `qr`, and in principle `lu`, could take a singular matrix for a regular one and "solve" with it, if a small pivot came before the one that should be 0. Both now also look at how much the columns depend on each other. 256 random inputs never showed it; all small ones did.
- `math.linalg`: `Mat.det` and `Mat.solve` called matrices of small numbers singular, products dropped NaN, `m4_apply` ignored `w` near 0 and 1, and `cg` reported a residual that had drifted from the true one.
- `math.optimize`: `l_bfgs` crawled along curved valleys without arriving. `bfgs` and `l_bfgs` now use a line search that also looks at the slope (`opt_line_search`, which replaces `opt_armijo`). The results of `linprog` and `quadprog` no longer depend on the units of the input.
- `math.rand`: `Rng.range` was biased for wide ranges and could not reach all of them.
- `math.integrate`, `math.interp`, `math.poly`: `tanh_sinh` returned 0 for reversed limits, the ODE solvers never recovered from a NaN step and called very short spans converged without a step, NaN positions returned a sample, and `cheb_coeffs([])` failed.
- `data.frame`: filters on two columns could read the wrong column, and a text compared with a number counted as 0. Descending order was not stable, and NaN broke the order of the other rows. Rolling sums kept the rounding error, infinity or NaN of values that had left the window. Null keys were grouped with the integer -2^63 + 1, means of large integers overflowed, joins and stacked frames lost the dtype of columns without values and a column on a clash of names, `rename` could lose the renamed column, and numbers of more than 19 digits were read as 0. `fr_duration` refuses durations that are not a whole number of units.
- `ai.client`: replies kept their JSON escapes (`\n` as two characters), a reply without text read `null`, only the first of several text parts was returned, and JSON with white space after a colon was not read. `tool_calls` is the array itself, and `embedding` is filled. Request bodies escape roles and control characters.
- `ai.embed`, `ai.tensor`, `ai.tokenizer`, `ai.mcp_client`: a row of another length was the nearest one by distance, small vectors had no direction, two negative dimensions made a valid shape, NaN was close to everything, `approx_count` ignored `approx_cpt`, and the first of several mock results was returned. `EMB_EPS` is gone.
- `db.sql`: `sql_bind` left `$1` unbound after an apostrophe in a quoted identifier or a comment, replaced `$1` inside them, and read `$18446744073709551617` as `$1`. `sql_float` wrote `1` for `1.0`, which divides as an integer, and `NaN` and `inf`, which are not SQL. `sql_redact_url` showed the second password in a url, `sslpassword`, and passwords that contain `/`, `?` or `#`.
- `db.redis`: a negative database number and timeouts that overflow are refused. `db.clickhouse`: errors of special kinds, such as `DB::NetException`, are reported like the others.
- `cli.cmd`: help for a subcommand failed when the parent had a required option. `-vq` with one flag of the subcommand and one of its parent was refused. Stray words before a subcommand were ignored. Subcommands of subcommands were shown in the help but could not be selected. `as_int`, `as_float` and `choices` had no effect on positionals, and `from_env` none on flags. `--flag=text` accepts only yes and no words. Integers such as `00` are accepted, infinite floats are not. `-h` is listed under Options, not under the last group.
- `diag.log`: a line break in a message, a name or a field key started a line of its own. Control characters, `NaN` and `inf` made invalid JSON. Fields named like `X-Api-Key` are redacted. `diag.metrics`: quotes, backslashes and line breaks in label values are escaped, series of one name are printed together, and quantiles below zero are no longer reported as 0 or more. `diag.bench` measures laps with the monotonic clock. `diag.test`: equal infinities are close.
- `game.assets`: PNG pixels are decoded (every colour type and bit depth, palettes, transparency and
  filters; interlaced files are refused). Before, every pixel was white. A missing, short or damaged
  file is an error, as documented, where it gave a made-up picture or sound. `poll_reloads` reads a
  file again only when its time or size changed; it used to read every file at every poll, and an
  entry that cannot be read keeps its old content. The helpers `assets_u16_le` and `assets_u32_le`
  are gone.
- `game.audio`: 8-bit WAV files load; a square wave with an amplitude below -1 stays within 16 bits.
- `game.app`: the frame rate counts the real time, so a game slower than `max_frame` no longer shows
  a higher rate than it has; a time step that is not a number no longer stops the clock for good.
- `game.netcode`: the header of an endpoint that has received nothing no longer acknowledges packet 0.
- `game.tilemap`: a rectangle left of or above the map no longer collides with the first tiles, very
  large ones end at the map's edge, and chunks at negative places have their own ids. Text maps with
  short rows, blank lines or spaces load instead of failing or shifting.
- `game.ai`: `Grid.from_rows` counts characters, and rows may differ in length.
- `tui`: widgets stay inside the area they are given (block titles, gauge labels, tabs, tables and
  bars could paint over their neighbours); `wrap_text` keeps every word, blank lines and lines that
  fit; `layout_grid` fills its area; `min` parts of `layout_split` share what is left when there is no
  `fill`; a control character in a text shows as a space and no longer reaches the terminal; a full
  frame places every row, so a screen narrower than the terminal is no longer scrambled. `Term.poll`
  returns every key when several arrive together, it kept only the first, and is now called with `@`.
  `key_parse` no longer reports function keys as escape, and knows arrows with held keys.
  `mouse_parse` knows the wheel and motion, ignores held keys and refuses malformed events.
- `gui`: space can be typed into a field; tabs can be picked by pointer and arrows; the arrows also
  move a slider; enter leaves the selection of a list alone; lists longer than five rows show the page
  of the selection; a click needs press and release on the same control, and a slider follows the
  pointer until the release and reaches 100. Closed dialogs and hidden nodes take no clicks and no
  focus. Grids honour `span_r` and `gap` and no longer run over their edge with wide spans; a row
  stacks below 480 pixels like everything else (it was 520); stacks inside stacks get the height their
  children, padding and gap need. `text` wraps, as documented. A line break in a text can no longer
  add a drawing command.
- `io.archive`: a member whose path leaves the archive (`../x`, `/x`, `C:/x`, `a\\..\\x`) is refused when
  writing, and the new `ar_unpack_path(dir, name)` refuses it when unpacking. Sizes, times, owners, link
  targets and paths that do not fit a tar header fail; they were cut or wrapped, and the limits counted
  characters, not bytes. The new `ar_tar_entries` fails on a damaged or cut archive, where `ar_tar_list`
  returns the entries before the damage. `ar_zip_list` reads the central directory, so archives written
  as a stream or with a comment are listed. Names outside ASCII are marked as UTF-8, dates before 1980
  no longer wrap, and more than 65535 members are refused.
- `io.stdio`: `read`, `read_line` and `read_all` no longer break characters of several bytes, and
  `read_line` takes `\r\n` as a line end.
- `io.fs`: `io_read_file` no longer breaks a character at each 64 KiB; `io_read_many` reads files over
  1 MiB whole, it cut them; a write that stops early, as on a full disk, goes on or fails, it was
  reported as done; reading 0 bytes gives 0 bytes; a closed pipe can still be read to its end;
  `io_multi_write` returns the bytes that reached every target, and `io_copy_string` counts bytes.
- `io.poll`: a socket that was closed before `unregister` is forgotten.
- When another task closes a listener or a datagram socket, the call that waits in it fails with "the socket was closed" on every system. On Linux it said "Invalid argument".
- `datetime`: the clock changes of London and Sydney were on wrong days or hours, and those of the years
  other than 2024 and 2025 were missing; all are now computed for 2008 to 2037. Dates before 1970 are no
  longer a day late, and `weekday` is never negative. `parse_date`, `parse_time` and `parse_iso8601`
  refuse wrong separators, offsets out of range and trailing text.
- `html`: `escape_url` keeps `#`, `+`, `@` and escapes such as `%20`, encodes characters outside ASCII
  as UTF-8, and refuses every `data:` URL that is not a plain picture. `render` checks URLs in
  `href`, `src` and the like, leaves out malformed tag and attribute names, and writes `<br>` and `<img>`
  without closing tags. `escape_js` escapes U+2028 and U+2029.

`net`, `sec` and `sys` now have laws for every module, which found these:

- `net.ip`: `10.0.0.0/` and prefixes too large for an integer matched every address. An octet with a leading zero is refused, because other programs read it as octal. Negative numbers in `Ipv4.new` and `from_bits` broke the address.
- `net.radix`: `/` and templates that end in `/` were never found, and a static segment hid a parameter or wildcard route that did match.
- `net.retry`: a failed trial call did not reopen a half-open circuit. A negative or non-finite factor gave negative or endless delays.
- `net.sse`: a line break in an event name, id, comment or data could add fields or whole events. The parser now takes CR and CRLF line ends, fields without a colon, and leading empty data lines.
- `net.dns`, `net.tcp`: `host_port` and `lookup_host` left IPv6 addresses without brackets. Ports above 65535 and bare IPv6 addresses are refused.
- `net.tcp`: `read_until` ignored its limit for data that was already buffered.
- `net.url`: `a/b` was read as host `a`, and `//host/path` not at all. `resolve` follows RFC 3986. Control characters, spaces, a backslash or a second `@` in the authority, bad ports, a missing host and unbracketed IPv6 are refused. `query_set` and `with_query` encode their values, and `query_get` decodes them.
- `net.oauth2`: a token with a line break could add HTTP headers. `expires_in=-5` was read as 5. A callback that repeats `code`, `state` or `error` is refused.
- `net.ws`: `ws_decode` accepted reserved bits, unknown opcodes, long or fragmented control frames and lengths in a longer form than needed; a 64-bit length with the sign bit gave a negative size. The upgrade check accepted `notwebsocket` and refused `Upgrade, keep-alive`; the client compared the accept digest without regard to case. A long close reason is cut to fit its frame.
- `net.tls`: `handshake_timeout_ms` and `timeout_ms` limit the whole handshake. They counted from each piece that came, so a client that sent a byte now and then could hold up `accept` for as long as it liked.
- The HTTPS server refused a client now and then with "this port speaks HTTPS": it looked for a request without TLS in every piece of the handshake, not only in the first.
- `net.tls`: a certificate request or an encrypted key was accepted as a certificate or key, and failed only later.
- `sec.crypto`: `aead_encrypt` and `ed25519_sign` were not the ciphers they are named after, and an Ed25519 signature could be made by anyone who could verify one. They are now ChaCha20-Poly1305 (RFC 8439) and Ed25519 (RFC 8032). Keys and nonces are hex of exactly 32 and 12 bytes, `ed25519_public` gives the public key that `ed25519_verify` takes, and wrong input is an error. **Data that an earlier version encrypted or signed does not open or verify.**
- `sec.crypto`: `bcrypt_hash` ignored everything after byte 72 of a password; such passwords are refused. Password records keep a salt with `$`, state the cost that was used, and a record with an absurd cost no longer keeps the program busy. `sys_hex_encode` of a byte array encoded its text.
- `sec.pq`: one-time signatures had no checksum, so one signature gave others for free. The hybrid key exchange now covers the public keys and ciphertext. A failure of the random generator stops the program instead of giving a zero key. Encapsulation and signing return an error for a wrong key. **Signatures and hybrid secrets of earlier versions do not match.**
- `sec.jwt`: tokens with a name twice, invalid JSON, times that are not numbers, or a `crit` header are refused; control characters in claims are escaped; an empty secret is an error; fractional times and lists in `aud` work.
- `sec.otp`: negative counters are refused and all parts of the `otpauth` URI are escaped.
- `sec.hash`: `fnv1a32` and `djb2` work on UTF-8 bytes. `sec.encoding`: base64 whose last character has stray bits is refused, so no two texts decode to the same bytes.
- `sec.x509`: numbers, tags, bit strings and object identifiers in a form that DER does not have are refused, and UTF8String must be UTF-8. A certificate may not repeat a field or carry unknown ones, its two signature algorithms must be equal with their parameters, and broken `basicConstraints` and empty `extKeyUsage` are errors. The holder of a version 1 certificate no longer counts as an issuer unless it is a root. IPv6 host names match an address in any spelling.
- `sec.vault`: any token could read, write, delete and issue `root` tokens, because policies were stored but never asked. Now a token may do what its policies allow and cannot give more than it has. Login tokens were built from the user name and the clock and are random now; passwords are hashed with Argon2id; token ids stay out of the audit log. A deleted version was still readable and its number was used again. `transit_encrypt` was a hash: it now encrypts, and `transit_decrypt(token, key, ciphertext)` returns the text. `http_kv_url` encodes its path and returns an error for `..`.
- `sys.fs`: `fs_remove` deleted a directory with everything in it, `/` included; it now removes files only. `fs_remove_all` refuses the root, the current directory and its parents in every spelling (`//`, `/a/..`, `../..`), which `fs_may_remove_all` tells without touching the disk. `fs_walk` ends for links that form a loop and keeps to its limit.
- `sys.path`: `path_has_prefix("/ab", "/a")` and `("/a/../b", "/a")` were true. It now compares whole components after normalizing. `path_rel` from `/` works. In `path_match`, `*` and `?` no longer match a `/`, and a pattern with many `*` no longer takes exponential time.
- `sys.time`: dates before 1970 were a day off. `DateTime.parse` ignored offsets such as `+02:00`, fractions and trailing text, and accepted wrong separators and 30 February. `Duration.format` wrote `1s.5` and cut off digits; it is exact now.
- `sys.env`: numbers that do not fit wrapped around; they give the default. `env_set` with an empty name or one with `=` stopped the program; it returns `false`. Variables that are not UTF-8 no longer stop `sys_env_all`.
- `sys.mmap`: negative values were stored as negative bytes, a huge length passed the bounds check, and `/..` was a valid name for shared memory.
- `sys.ffi`: negative addresses aligned the wrong way and could not be symbols; a range that ends past the address space counted as inside; `ffi_cstr_write` returns an error for a text with a NUL and for a negative offset; a second `define` of a symbol replaces the first.
- `sys.proc`: `command_line` quotes a command such as `A=1` or `if`, which a shell reads as an assignment or a statement.
- `net.smtp`: a display name such as `x@evil.example, <a@x.org>` added a recipient to the header. A message with a lone CR or LF, or with a dot line inside, is refused, so that no second message can hide in it. The client states `SIZE` only when the server offers it, and asks for `SMTPUTF8` when an address needs it. A server line too short to be a reply no longer makes it wait for ever. Long subjects and recipient lists are folded, and attachment names beyond ASCII are sent as RFC 2231 says.
- `net.grpc`: `grpc-status: 18446744073709551616` was read as 0, which is OK, and an OK answer without a message was accepted. Header blocks above 16 KiB made one frame that no peer accepts. Frames after the end of a stream, a reset stream and frames inside a header block are refused; PRIORITY and unknown frames are skipped. The HPACK decoder keeps to its own table limit, counts bytes when it drops entries, and refuses lengths that wrap around. Metadata can no longer replace `content-type`. Long timeouts are rounded up, not down.
- `net.quic`: a stream could not be completed once its window was full, and data sent again filled the window. `quic_stream` sent a negative offset as 0. An ACK gap near 2^63 passed the check. Data beyond the offset 2^62-1, stream limits above 2^60 and set reserved bits are refused. A padded first packet could be one byte short.
- `net.http`, requests and responses: a line break in a path, a header name given to the client, a content type or an entry of `headers` started a new line. `render_request` always states the real length of the body. Responses with two different lengths or transfer codings are refused, and `parse_request` refuses text after the request. Request targets may be whole URLs, as RFC 9112 asks; other text that is no path is refused. Programs built as plain C read chunk sizes as strictly as the others.
- `net.http`, routing and middleware: middleware of a group written `/admin/`, or with a parameter as in `/users/:id`, did not run. Redirects that add or take away a slash could lead to another host (`//evil.example/`).
- `net.http`, caching: `mw_etag` gave every binary body the same tag, so a changed one was answered with 304; that answer now keeps `Cache-Control` and `Vary`. CORS adds to `Vary` instead of replacing it, and sets it also for origins that are not allowed. `If-Range` with a weak tag sends the whole body. Tags with a comma are found.
- `net.http`, the rest: text in a quoted file name could pass for the `name` of a form part, and names given to `multipart_encode` could add headers. Cookie names, paths and domains could add attributes; a cookie for a whole top-level domain or for the end of an IP address is refused. Dates such as 31 Feb or with letters for the hour were accepted, and dates after 2262 were wrong. `parse_url` refuses control characters, a backslash and other characters in the host that programs read differently, and encodes spaces. `write_event` keeps empty lines, and a line break cannot add a field. A clock that is set back no longer gives `RateLimiter` tokens twice.

### Memory

- What values and work take is written down as formulas in `docs/MEMORY_MODEL.md`, for the VM, for native code and for the compiler written in Super. Tests count every block and fail when anything takes over 10 % more than the formula says. CI runs them on every push.
- `std.diag.memory` measures calls: `measure(|| { … }).peak`.
- In the VM a struct names its fields once for all values of its kind. Variants without fields take no block at all.
- `sort` and `join` work in place. A text that grows in a loop is appended to; before, some forms copied it every time, which took quadratic time.
- `xs[i] = v` under a condition, with a computed index, or on a field that is passed on with `@` no longer copies the list first.
- `fail` in native code gives back what the function held, and a `StrBuilder` in a `drop` method or in a task that panics is released too.
- Native programs release memory as soon as nothing uses it, at points the compiler chooses. There is no garbage collector and nothing to call. Before, everything made outside a request stayed until the program ended: a loop that replaced one text or list a million times grew to hundreds of megabytes, and now stays below 10 MB.
- Text, lists, maps, structs and function values follow one rule: every holder owns, the last use moves, and a write copies only if someone else still holds the value. `docs/MEMORY_MODEL.md` describes it.
- Durable values that a request replaces are released during the request.
- Writes to parts of parts, such as `w.a.b[k] = v` and `@shop.bag.items.push(n)`, change the value in place. They copied the whole container each time.
- The compiler no longer makes a loop parallel by itself when its body allocates. An explicit `par` loop releases what each iteration makes.
- `v = t.xs` followed by `t.xs = v` leaves `v` as it is. In the VM it was `none` afterwards.

### Libraries

- `std.fmt.toml` reads and writes the whole format: lists of tables (`[[server]]`), tables in braces, and lists and texts over several lines.
- `std.core.bitset` has `bs_popcount` and `bs_ctz` for all 64 bits of a number.
- `std.game.physics2d` finds pairs of bodies about twice as fast: the cells of its grid lie side by side in one list. The fields of `Grid2D` are different.
- `std.sec.sha2` hashes parts of a buffer without a copy (`sha2_256_range`, `sha2_hmac_range`). `sha2_bytes_of` gives the bytes of a text exactly, also those after a zero. `std.fmt.compress` computes CRC-32 several times faster.
- Signatures are compared in a time that does not depend on where they differ, in every module.
- `ProcStatus.peak_kib` is the most memory that a program needed.
- Functions that only a benchmark needs are no longer in the library. They are in the programs in `benchmarks/`, where their lines count.
- `json_decode(T, text)` and `req.json(T)` read the text straight into the type, in one pass and without a map for each object. Native programs need a tenth of the time and less than half of the memory: 10,000 orders are written and read again in 5.4 milliseconds instead of 56. `json_parse` and `json_tree` read in one pass as well.
- 24 modules are new. Text and data: `std.fmt.diff`, `std.fmt.markdown`, `std.fmt.cbor`, `std.fmt.snappy`, `std.fmt.zstd`, `std.fmt.semver`. Structures: `std.core.fuzzy`, `std.core.graph`, `std.core.trie`, `std.core.sketch`, `std.core.cache`. Numbers: `std.math.bigint`, `std.math.rational`, `std.math.color`. Systems: `std.io.walk`, `std.io.watch`, `std.net.ratelimit`, `std.net.jsonrpc`, `std.sec.merkle`, `std.datetime.local`. Tasks and tests: `std.core.tasks`, `std.diag.sim`, `std.diag.model`, `std.diag.trace`.
- `std.core.tasks` runs groups of tasks: `all`, `race`, `race_ok`, `within` a time, `limited` to a few at once, and a `Stop` that tasks can look at.
- `std.diag.sim` gives tests a clock that jumps and files that fail on request, so that code with timeouts and retries is tested in no time and the same way each time. `std.diag.model` tries every order of the steps of a model and shows the shortest way to a broken rule.
- `std.core.regex`: groups capture, with names too: `captures`, `captures_all`, `replace_with` and `replace_template`. A search for a pattern that begins with plain text is up to 50 times faster.
- `std.datetime.local` reads the time zone of the system and the zone files, with their rules up to 2099.
- `std.fmt.json`: `json_tree` reads a document into a `Json` value of its own kinds, for data without a declared type. `std.math.stats` has exact sums, `std.sys.proc` measures the time and memory of a program that it starts.
- `std.sys.proc`: `ProcCommand` starts a program that runs beside this one. A `ProcChild` can be written to and read from, by lines as well, waited for with a limit, and stopped, on Unix together with the programs that it started, also those that outlive it. `proc_watch` keeps what a program said before its time was up. Before, a program could only be run to its end.
- `std.net.ip` reads and compares IPv6 addresses and networks.
- `std.html.template`: `#if` is false for an empty list or map, `false`, `0`, an empty text and `none`.
- `std.core.wide` is new: `U64`, `U128` and `I128` with arithmetic, comparison, text and hashing, and `mul_div` and `mul_mod` that keep all 128 bits of the product.
- `std.net.smtp`: an address with an empty or padded name in quotes, such as `"" <a@b.c>`, changed when it was read twice.
- `curve25519-dalek` and `serde_json` are at versions without the known advisories (RUSTSEC-2026-0620, -0649, -0650, -0659).
- `std.core.collections`: `HashMap`, `Set`, `RingBuf`, `PriorityQueue` and `LruCache` take values of any type; they held only integers. `HashMap` and `Set` keep the order of adding, print, compare and work with `for`. New: `SortedMap` and `Deque`. The old `HashMap` for integers is `IntMap`. `PriorityQueue.pop` copied the whole queue. `LruCache.put` gives `none` when nothing had to go, not -1.
- SQLite: `$1`, `$2`, … take the first, the second, … value of the array, wherever they stand in the statement. SQLite counts such names by where they first appear, so `SET title = $2 WHERE id = $1` got the values the wrong way round.
- `std.net.http`: a long request can no longer stop a server. Splitting headers, cookies, forms and queries took time with the square of their length: 1 MB of header lines took 51 seconds, a 320 KB form 28. All of it is linear now. The head of a request may hold 64 KiB instead of 1 MiB; `header_limit` changes that. An `App` answers a form with more than 10,000 fields with 413.
- `std.net.http`: the middleware of a group, such as `use_bearer`, also applies to paths written with escapes. `/%61dmin/users` passed by the check of the group `/admin`.
- `std.net.http`: `use_rate_limit` counts by the address the connection comes from, and time goes on for clients that wait. It believed `X-Forwarded-For` from anybody, and never let a client in again that had stopped asking. `@app.trust_proxies(["10.0.0.0/8"])` names the proxies whose word counts; `req_client_ip(req)` gives the address.
- `std.net.http`: with `use_cors(["*"], true)`, any site could read answers with the cookies of the visitor. Credentials are now only for origins that the list names.
- `std.net.http`: `multipart_parse` takes `req.bytes()`, and `mp_bytes` gives a file as it was sent; what was not text came out damaged. A response has one length, also when the handler set `Content-Length` or `Transfer-Encoding`. A cookie without a path is for the directory of its page (`set_cookie_from`). `redirect_policy = "error"` makes `fetch` fail on a redirect, as documented.
- `Mw.Recover` is gone. It did nothing: a panic in a handler ends the server.
- `std.net.http`: a server that crashes answers first. The client whose request it was gets a 500, those that wait get a 503 with `Retry-After`; all of them used to lose their connection. `ServeConfig.restart_on_crash()` starts a new server for the clients after them.
- `std.net.http`: a request that has waited longer than `ServeConfig.queue_timeout` (10 seconds) for a handler gets a 503 with `Retry-After`. Under more load than a server can handle, every client used to wait longer and longer.
- `std.net.http`: on macOS and Windows, where all workers take clients from one listener, a busy worker lets the others go first. One of them could get most of the clients. A worker that runs out of work takes waiting clients at once; it could sleep on while they waited. One that is stuck in a long request, or has no room for another connection, leaves clients to the others for longer (up to 0.1 seconds each time) instead of taking clients that it cannot serve; it takes one only if clients have been waiting all that time. A worker that fails no longer uses a whole processor while it finishes.
- A connection with TLS on which both sides sent much at the same time could stop for ever, on every system: while one task waited to send, no other one could read. Closing such a connection from another task waited as well.
- A write over TLS that ran out of time half way left half a record behind, and the peer could not read anything that came after it. What was not sent goes out before the next write now. A write of more than 64 KB also failed when the peer had just asked for new keys.
- Shutting down a connection with TLS whose peer takes nothing any more held up the calls about all other sockets.
- On Windows, a large write waits for a peer that reads slowly, and its time limit counts; the system took all of it at once before. A read that another task ends by closing the socket gives the end of the data there, as elsewhere.
- A `StrBuilder` gives its memory back when nobody holds it any more. One of a fixed size, or one without `finish()`, kept it until the program ended.
- `std.net.http` on Windows: with several workers, one could stop until the next client came, and the clients it had already accepted got no answer. When another worker took the client that both wanted, Windows let the slower one wait inside `accept`. Only one worker at a time accepts now. The same goes for tasks that share a `TcpListener`.
- `std.io.fs`: `io_read_file`, `io_write_file`, `io_read_many`, `io_copy_file` and the like work on every system. They needed the ring that only Linux has.
- Closing a listener or a UDP socket ends an `accept` or a receive that waits in another task, on every system; so does closing or shutting down a connection on Windows. A `TcpListener` server on macOS or Windows never ended.
- On Windows, a second program can no longer take over an address in use, Ctrl-C reaches servers that were started with it ignored, binary data on standard input and output stays as it is, and paths in messages have no `\\?\` in front.
- On Windows, `std.sys.path` knows drives: `C:/x` is an absolute path, and joining, normalizing and comparing keep the drive. `fs_cwd` and `fs_temp_dir` give paths with `/`, which Windows takes everywhere, and `path_slashes` reads one that is written with `\`.
- `serve_file` on Windows: an address with `%5c..%5c` could leave the folder that is served, and one like `/NUL` opened a device. Both are not found now.
- `std.sys.proc`: with `group: true`, a signal reaches the programs that go on after the first one has ended on macOS too.
- PostgreSQL: a server that leaves out the password exchange is refused; it could pretend to know the password. With `channel_binding=require`, the password is never sent without it. After an answer that cannot be read, the connection is closed; the next statement used to get the rest of it. A statement that fails is prepared once, not again each time.
- PostgreSQL and MySQL: settings, variables, locks and temporary tables no longer reach the next user of a pooled connection, also when they were made by `set_config`, `@x := …`, a statement that starts with a comment, or inside a `session` or `tx`. A server that stops answering holds up a pool for `connect_timeout` at most, when an idle connection is checked or cleaned.
- Redis: `SELECT` and other commands that change a connection no longer affect the next user of it. `multi([])` answers `[]`; it panicked. A reply nested more than 64 deep is an error; it could end the program.
- SQLite: after another connection has changed a table, a statement that is known already gives the new columns with their right names. It took the names from before.
- MySQL: a pool goes back to the database of its URL before it gives a connection to the next user. A `USE` stayed in force.
- MySQL: an answer of more than a few megabytes over TLS no longer ends with "received plaintext buffer full".
- PostgreSQL: a row with more or fewer values than there are columns is an error.
- SQLite: `run` answers 0 for statements that change no rows, such as `CREATE TABLE`. It repeated the count of the statement before.
- `Grid.astar` of `std.game.ai` ends when it is at the goal; it went on through eight times the number of cells.
- `std.html.template` knows where in a page a value stands. In an address, `javascript:` and other schemes that run code are refused or made harmless, event attributes need `js(x)`, `style` needs `css(x)`, and a value among the attributes of a tag is an error (T004). Before, such values went in with the escapes for text. A dotted name such as `{{user.name}}` works.
- `std.sec.secret`: `FileKeyring.open` reads the file and fails when it cannot; before, it started empty and the first `put` lost what was there. Changes replace the file as a whole, and only its owner can read it.
- Copying a file to itself, also through a link, is an error. It used to leave an empty file.
- `std.fmt.compress`: LZ4 takes data of any size (it stopped at 4,096 bytes) and refuses damaged data. `lz4_read_ext` can fail.
- `std.core.regex` is a new engine. It has groups, alternatives, counted repetition and more escapes, and searches in linear time; what it cannot do, `compile` refuses. `(`, `)`, `{`, `}` and `|` are special characters now, and `\n` in a pattern is a line break. New: `regex_escape`.
- `std.datetime.cron`: lists, ranges, steps, names and the rule for two restricted day fields. `Scheduler.cron` and `Scheduler.interval` fail on a malformed schedule; an interval of 0 never ended. New: `cron_parse`, `cron_next`.
- `std.fmt.csv`: a quote inside a field is a character like any other. `csv_try_parse`, `read_csv` and lazy frames fail when a quote is not closed.
- `std.fmt.toml` fails on keys and tables given twice, on `[[table]]`, and on anything after a value; it used to take the last or the first.
- `std.fmt.yaml` puts quotes around keys such as `no` and `1`, and escapes characters that are not shown. `std.fmt.xml` refuses a malformed declaration or DOCTYPE; `XmlReader.pos` and `size` count bytes.
- `json_encode` escapes only what JSON says has to be escaped; U+007F to U+009F stand as they are. `json_escape`, `json_unescape`, the readers for XML, TOML, YAML, CSV, templates and expressions take linear time, also for text that is not ASCII.
- `std.data.expr`: `expr` fails when an expression is nested deeper than `EX_MAX_DEPTH`.
- `std.math`: `i_is_prime`, `i_next_prime`, `i_binom`, `i_sqrt` are right for the whole range of `i64`; `i_next_prime` and `i_binom` give 0 when the result does not fit. `m_expm1` and `m_ln1p` keep their digits near 0. `bessel_i1` of a large negative number is negative.
- `IntMap` no longer hangs after many removals, NaN is one key of a `HashMap` and an `LruCache`, and the median of equal values takes linear time.
- `userpass_login` of `std.sec.vault` takes as long for a user that does not exist as for a wrong password.
- `std.gui.ui`: a strip without tabs, which shows nothing, takes neither the focus nor clicks. A law found it.

### Examples

- The examples 01 to 05 are complete programs: a shooter and a roguelike for the terminal, a task API on SQLite with password hashes and tokens, an analyzer that counts a million log lines on sixteen workers, and a tower defense with 50,000 creeps.

### Native backend

- `par` loops run on threads of Super's own instead of OpenMP. So a program with such loops has no shared library to load, uses all cores on macOS and Windows too, and an error in a round can be caught by `or err` around the loop. Every round may make lists of its own, and a loop of a few long rounds is shared as well. The compiler written in Super does the same.
- `@cell *= 2` and the other combined stores on a `shared` cell, except for `+=` and `-=`, are compile errors. They stopped the program before.
- `total += xs.map(f(it)).sum()` reads a `state total` before `f` runs, as every other combined store does.
- A loop over a list tests its ends once instead of every index: `for i in a..b { s += xs[i + k] }` runs as fast as in C. If the ends do not fit, the loop stops at the same element with the same message as before.
- Up to eight bytes that are read or written one after the other become one instruction, and so do the steps that count the ones of a number.
- `xs[i] += v`, `rows[i][k] = v` and `for @xs { it.n += 1 }` change the element where it lies.
- Sums and products of floats, `[Point{…}; n]`, `a + b` of two lists, rows of nested lists, and lists in texts, structs and JSON are typed code. They ran as general code, which is up to ten times slower. `for @list` in a function without types and `a, b = f(), 3` with a value that has a `drop` no longer make a function general either.
- A value whose type is only known when the program runs (`_`) no longer makes the whole function general code. The function is compiled with plain machine values, and only that value carries its type with it. The same is true for results that may be missing, function values, ranges, `[]` whose elements come later, module variables of any type, and lists and structs that `@` changes or replaces. In the compiler written in Super, 665 functions ran as general code; now one does, and it checks its own source in half the time.
- A variable, parameter, result or field of type `T?` is a plain value with a note whether it is there, for numbers, `bool`, texts and structs. Following 20 million links of type `i64?` took 690 ms and takes 28 ms, 50 million results with `or` took 740 ms and take 15 ms.
- While one field of a value is lent, another field of it may change without a copy. A loop that did this with a list of 20,000 numbers took 460 ms and takes 1 ms.
- A list whose kind only the run shows goes into functions that declare `[i64]` or `[f64]` without a copy, and they stay typed. So do lists of lists that are all still empty.
- `i % 2 == 0 ? i : none` as the result of a function is a plain number with a note whether it is there. Results that no caller uses are not made at all.
- Programs are built for more systems from Linux: RISC-V, POWER, LoongArch, 32-bit ARM, FreeBSD, macOS and Windows.
- A release build on Linux that only computes and prints has no C library at all: the program asks the kernel itself, as on processors without a system. It starts in half the time and with 0.15 MB of memory. Programs that use functions such as `sin` and `exp`, the clock, the environment or `par` loops have the C library in them, and those that use files, processes, the network, windows or C libraries take the one of the system. Before, all did. `--static` did nothing for most programs before, because each was linked with OpenMP.
- A field, an element or a variable of the module that is lent with `@` to a parameter with a type is tested before the call, like a local variable: `fill(@box.kept)` with binary data in `kept` and a parameter `[i64]` gets a list of numbers, and anything that is no list stops the program there. The test was left out, so the error came later and named another type.
- The number that `main` gives is the exit status of a native program even if only the run shows that the result is a number, as with a value read from a list of anything. The status was 0 there.
- Output that cannot be written, as on a full disk, ends a native program with an error. It was lost without a word, and the exit code was 0.
- A list that is written out in a loop and only read there lies on the stack.
- Searching a text, the end of a SHA-256 hash and the grid of `std.game.physics2d` take less time.
- A program contains only the host functions that it calls, and finds them by number instead of by name. General code, whose types are only known when it runs, calls them faster.
- Release builds of programs with windows ended with a crash when the window opened: the C library was inside of them, where it cannot load GTK. Programs that use windows, the network or other libraries now use the one of the system, as described above.
- A window of a native program took no more keys after the 64th. Drawing gives the same picture in native programs and in the VM, and only takes as long as the part of a shape that lies in the window; a very wide one stopped the program for seconds.
- On Windows and macOS a window opens without `SUPER_GUI=1`. Before, programs looked for the display of a Linux system there and went on without a window.
- On macOS, drawings had wrong colors and stood on their head, the mouse was counted from the bottom, buttons ended the program, and hiding the window ended it too. Windows are only opened from the main thread, and not where nobody is logged in.
- On Windows, F5 or Delete came as a letter or a dot. Enter and Escape are seen in a field too, and Tab and the arrows go from control to control.
- A program notices that its window was closed while it drew, and can open another one. `super test` opens no windows unless `SUPER_GUI` is set.
- Native programs that use `std.sys.mem` were wrong when GCC 15 compiled them, the one of Ubuntu 26.04: it deleted what they had written into new memory. The C that Super writes keeps it from doing so.
- `panic` and contracts no longer move a function out of typed native code.
- A function that fails with a result of unknown type, `f() : _!`, keeps its error in native programs; `or err` got the text of an empty value.
- Functions of numbers, texts and lists run as typed code also when they are called from general code, with `for` and with `while` loops: a loop over 5 million numbers took 32 ms and takes 1 ms.
- Lists of numbers that are written out are dense from the start, and a typed function no longer kept the lists it was given.
- `--target wasm32-unknown-unknown` builds a WebAssembly module that needs no WASI: its host gives it at most `super.write`, `super.now` and `super.exit`. The build failed before. The `wasm64` targets, which no compiler here can build, are gone from `super targets`, and a target without a C library is refused with the reason. So is a build for another system with a `clang` that has none for it; it used to fail inside the headers of the system it ran on.
- WebAssembly modules are stripped in release builds: 26 KB instead of 860 KB for a small program.
- The same program gives the same C, byte for byte, every time it is built. When several files had private names of the same spelling, the numbering of module values depended on the order of a hash table.
- When `main() : T!` fails in a program that uses `Drop`, the native program prints the text of the error. It printed `error: ` alone.
- The summary of `super build` names the options that the C compiler was given, not those it would get elsewhere.
- `super pod pack`, and `super check` of a program with parallel loops, work on macOS. They passed `-fopenmp` to a compiler that does not know it.
- `super pod pack` and `super pod verify` delete the copy that they unpack. It stayed in the directory for temporary files.
- `super check` with Clang, and so on macOS, no longer prints warnings about the code that Super itself adds.
- On Windows, a native program says why it cannot use an address. The message ended with "The operation completed successfully".
- `super build` works with GCC 13, the compiler of Ubuntu 24.04, and with every profile on macOS. It asks the compiler what it is instead of judging by its name: `-std=c23` was unknown to the first, and `-fpartial-inlining` to the second.
- `super-lsp` and `super-mcp` start without `super` on the PATH, as in an editor opened from the desktop. The installer corrects the PATH of an earlier installation in another directory.
- Native programs on Windows have as much stack as those of other systems, 1 GB, of which only the used part takes memory. They had 2 MB, and calls that went deeper ended the program without a word; now they end with `panic: stack overflow`.
- Release programs that GCC compiles for Windows could crash at a place that had nothing to do with the program. GCC keeps AVX values on a stack that is aligned to 16 bytes, and moves them as if it were aligned to 32. Super now has the assembler write moves that take any address.
- `when value { Type => … }` looks at the type of the value and no longer at all that is in it. With large values it took as long as it takes to go through them.
- Native builds on Windows: a field with the name of a C macro, such as `stdout` in `std.sys.proc`, was a C error, and a program of the `dev` profile only started where MinGW's `libwinpthread-1.dll` was found. The smoke test of every release bundle now builds and runs programs in all profiles.
- On Alpine and other musl systems `super build` asked for the runtime library of glibc.
- Native programs find a function of the library by comparing a number, not by comparing its name with every other name. A request to a native HTTP server takes about half the processor time in the server's own code.
- Each test is a C function of its own, and small functions that call each other in a circle are no longer inlined by force: the C compiler ran for minutes on some files.
- `clear`, `truncate`, `pop` and `remove` shorten the array of the caller. In functions that native code compiles for plain numbers and texts, the length stayed as it was.
- `towers[i].ready_at = n` after an array was read through the same struct no longer reads a field that has moved away; it crashed.
- A mistake of GCC 16 no longer reaches Super programs. With `release`, a function that got `x < 0 ? 0 : x` or `max(x, 0)` could count with 0 in every call, without a message, if one call passed the constant 0. The optimization behind it is off.
- Native programs keep values apart in these cases, where a change to one showed up in another, was lost, or crashed the program:
  - an element or field held in a variable while its list is replaced, in a loop or on one of several paths;
  - `xs = ns[i].xs`, a write to `xs`, and `ns[j].xs = xs` with another index, or with `i` changed in between;
  - `g(u.leaf, @u.kids)`, and one list given both by value and with `@`; a later `push` could write beyond its memory;
  - `x = t.rows` followed by `t.rows = x`, which left the field empty;
  - an element given back through an `@` parameter, a parameter replaced in a loop, and a list literal stored in a parameter;
  - a list held by code without declared types, given to a function that has them and changes it;
  - a list or struct that comes back from a function which native code runs without types, such as one that joins it to a text;
  - `r.ns[i] = r.ns[i] + 1` followed by `r.one = r.cs[0]`, which left `r.ns` empty;
  - a list of texts or structs that is replaced in a loop after it was read for the last time, which stopped the program.
- `@self.items.push(x)` on a field with a declared list type, and `@self.nodes[i].kids.push(x)`, change the list in place in native programs. They copied all of it each time: 80,000 calls took 3.5 seconds, now less than a millisecond.
- A `push` on a field whose type is open, in a program where several types have a `push`, no longer copies the array every time.
- A variable that receives a value of unknown type keeps that value. Natively, text stored in a variable that held a number became `0`, and fields added by an untyped function were lost.
- Setting a field or an element of a value that has none, for example a number or text, stops the program; natively it was ignored. So do `pop` and `truncate` on something that is not a list.
- Very long functions with arrays of text compile.
- `@self.entries.remove(key)` on a field of unknown type changes the map in place. Natively it copied the whole map on every call.
- Native programs now answer like the VM: value semantics, `@` changes through fields and `state`, text counted in characters, U+0000 in strings, binary data, closures with captured values, enum names in output, float text in JSON, runtime errors, and exit status.
- A list of floats or a range that is given as bytes, for example to a digest or to `host.sys_bytes_concat`, counts as its numbers everywhere. The VM took the text of the list instead, and native programs did for a range. `host.sys_be32_get` with a position outside of the bytes gives 0 in native programs too, where some stopped.
- `release` builds keep IEEE-754 floats. `-ffast-math` is on in the `fast` profile only.
- Large literals, many locals, deep loops, and deep recursion no longer overflow fixed tables.
- A server whose `App` was also held elsewhere read freed memory from the third request on.
- Builds that run at the same time in one directory no longer mix up their intermediate files.
- A host function missing from a build stops the program instead of returning `none`.

## First publication of v0.1.0 — 2026-11-26

The product, crates, CLI, installers, site, and release tag are versioned together at 0.1.0.

### Round 6 (same product version)

- Request-scoped bump arena on the AOT `App.serve` path (`socket_req_enter` / `leave` / `keep_str`): strings and dense arrays reclaim; durable `SuperObj` calloc remains. `alloc_probe` pin: **42 alloc / 0 free** per `GET /ping` (was 256 / 7). Not zero-allocation. VM host `sys_req_*` API exists but does not reclaim owned values (PARTIAL).
- Windows C23 AOT sockets remain unsupported; wording + `scripts/check_windows_aot_net.py` enforce consistency.
- Law coverage: **40 / 127** modules have `.law.sr` (floor file); coverage/facts/version CI scripts; vacuous-tautology lint. Many new laws are pure sidecar models because comptime cannot execute full stdlib (mutation PARTIAL).
- Adoption: `ROADMAP.md`, `docs/SAFETY_CLAIMS.md`, `docs/REPRODUCE_BENCHMARKS.md`, `docs/VERIFYING_RELEASES.md`, issue/PR templates, supply-chain audit/deny + bounded fuzz workflow. Release attestations on `SHA256SUMS` (per-archive / byte-identical musl PARTIAL).

### Round 5 language revision

Breaking changes (clean break; each old form is a compile error that names its replacement):

- `routes { … }` is now the `#routes { … }` macro. A binding or function named `routes` is an ordinary value.
- `assert(expr)` and `assert_err(expr[, text])` are now the `#assert` and `#assert_err` macros. They still show the captured source expression and operand values on failure.
- `len` is an ordinary prelude function with no parser or sema special case.
- Specification §3.9 states the design rule: every construct is a keyword, a macro, a function, or a method.

Tooling:

- `super fmt [--check] [paths | -]`: a deterministic, idempotent, layout-only formatter. It refuses files that do not lex and checks that the token stream is unchanged. Style guide: `docs/formatting-style.md`.
- `super lint [--fix] [--rules] [--config FILE] [paths]`: rules S001–S008 with stable ids and severities, safe `--fix` for S007/S008, and `[lint]` allow/deny/exception config in `Pod.toml`. See `docs/lint.md`.
- The LSP publishes lint findings as diagnostics (source `super-lint`) and supports whole-document formatting.
- CI runs `super fmt --check` and `super lint` on `stdlib/`, `examples/`, and `pods/`.

Measurement and honesty:

- New counting-allocator test (`crates/super-cli/tests/alloc_probe.rs`, Linux) for the AOT `App.serve` path: 42 allocations and 0 frees per `GET /ping` request. Known issue: the route-registering `main` falls back to the boxed runtime, whose per-request values are never reclaimed, so RSS grows with request count. Request-scoped bump reclamation covers strings/arrays; durable SuperObj calloc remains at net 42 (not zero-allocation).
- The placeholder `benchmarks/REPORT.md` fixture (no generation time, invented scores) was removed. The published measurement is `docs/REPORT.md` and `docs/results.json`, unchanged: SuperAot composite 89.2 and Zig wins Speed. All numbers come from a single machine.
- Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.

Fixes:

- C23 AOT servers built with GCC 15 (Ubuntu 26.04) answered every request with an empty reply. GCC 15 deleted the buffer writes in `sys_bytes_concat` / `sys_bytes_slice` because the same host function read a `volatile sig_atomic_t` signal flag; GCC 14 and GCC 16 compile the same code correctly. The flag is now a lock-free `_Atomic int`.

### Initial release

- Public specification, CLI (`super run`, `test`, `check`, `build`, `verify`, `lsp`, `mcp`, `pod`).
- Standard library: **179** `.sr` files, **127** implementation modules with law/proof sidecars where noted (`docs/facts.json`).
- Stage-1 benchmark data frozen at composite **89.2** (SuperAot); **Zig** wins Speed axis — see `docs/REPORT.md`.
- GitHub Pages site with static noscript score tables and reproducible harness in `benchmarks/`.

Known gaps are called out per module tier in `SPECIFICATION.md` and on doc pages marked **planned**.