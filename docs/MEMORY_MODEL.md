# Super memory model (0.1.0)

Super has no garbage collector and no manual memory management. Nothing traces memory, no
background task or threshold starts a clean-up, and there is no `free` for a program to call.
Every value has an owner, and the compiler writes the release into the program at the point where
the owner is done with it.

This document describes the rules, how native code (C23) carries them out, and the arenas that
servers use on top.

## Ownership

- Every variable, field, array element, map entry, `state` and captured value **owns** what it
  holds.
- The last read of a local **moves** the value. Nothing is copied or counted.
- Overwriting a place, or leaving the scope of a variable, **releases** what was there. The memory
  is returned at once, together with everything the value owned.
- When the source really creates a second holder (`b = a` with `a` still in use, storing a value
  that is read again), the block of memory is **counted** and both share it.
- A write needs the only holder. If there is another one, the writer gets its own copy first
  (copy on write). So a value never changes behind the back of another holder.
- Function parameters are borrowed: the caller keeps the value alive during the call. A function
  returns a value that the caller owns.

The VM follows the same rules with Rust's `Arc`; `moves.rs` finds the last reads for both.

### Why counting is enough: values cannot form cycles

Counting fails to release values that contain themselves. In Super they cannot exist:

- A block can be written only by its sole holder.
- To put a block inside itself, a program must hold it twice at the moment of the write: once as
  the value to store and once as the place to store into. Then the writer is not the sole holder,
  so it writes to a copy.

After `m["self"] = m`, the map `m` holds the *earlier* version of itself, not itself. Function
values capture copies, and `state` is a place like any other, so neither opens a way around this.

`shared` cells and channels are reached by several holders, so they need a rule of their own:

- Putting a cell into itself, directly or through other cells, stops the program with `a shared cell
  cannot hold itself`.
- A channel may carry channels, also itself. A message that is in the queue of a channel and holds
  that channel keeps both in use until somebody receives it, or until the program ends.

### Destructors

A type that declares `Drop` has a method that runs when the last holder of a value goes away.
SPECIFICATION.md §3.2 lists the moments. This is how they come about:

- A struct or sum literal of such a type gives the value a **guard**. Copies share the guard, also
  copies that are changed later, and the last one to go runs `drop` with the content it has.
- `drops.rs` follows these values through the whole program: locals, calls, fields, globals,
  function values, channels, lists. A variable that may hold one is not released at its last read
  but by a `Release` op at the end of its block. All other variables, and all programs without such
  values, get the code they always had.
- A value that loses its last holder in the middle of an operation is put on a list, and `drop`
  runs when the operation is done. So `drop` always finds the program in a consistent state, and
  long chains of values need no stack.
- In C, functions that may hold such a value are boxed and own their operands. The arenas below are
  not used, since they give their memory back without looking at what is in it.
- The law engine does not model `drop`. A law that can make such a value is tested, not proved.

Tasks work on copies of the module-level values and give them back when they end. When a hot reload
gives a type its `drop`, it counts for values made from then on; when it takes `drop` away, values
that are already there keep the old method. Module-level values that a reload computes again are
dropped, a `state` lives on. A `state` that the reload added is dropped at the earliest at the next
reload, since tasks that come to the new version later take its first value from there. A value that
an embedding host got as a result is the host's: its `drop` does not run.

## What a value costs

The memory of a program follows from its values. Nothing is kept for a collector, and no block is
larger than its layout says, so the use can be calculated before the program runs:

| Value | Its data | Native | Native, general code | VM | Compiler in Super |
|---|---|---|---|---|---|
| number | 8 | 8 | 8 | 8 | 9.3 |
| fraction | 8 | 8 | 8 | 8 | 9.3 |
| bool | 1 | 1 | 16 | 24 | 1.2 |
| text of 8 bytes | 8 | 48 | 56 | 104 | 98.7 |
| struct with a bool | 1 | 1 | 120 | 120 | 1.2 |
| struct with 2 fractions | 16 | 16 | 136 | 152 | 18.7 |
| struct with an f32, an i16 and 2 u8 | 8 | 8 | 184 | 200 | 9.3 |
| struct with a number and a text | 16 | 56 | 176 | 232 | 178.7 |
| sum with 2 fractions | 17 | 136 | 136 | 152 | 98.7 |
| list of 4 numbers | 32 | 72 | 144 | 104 | 82.7 |
| map with 2 numbers | 16 | 16 | 136 | 152 | 178.7 |
| entry of a map | 16 | 72 | 72 | 76 | 168 |
| node of a tree | 24 | 152 | 152 | 144 | 96 |

These are bytes for each of 2^20 values, with the value's place in the list or map that holds it, on
a 64-bit Linux system. *Native* is code whose types are all known, *general code* the native code
for everything else (see below), and *Compiler in Super* what programs take that
`examples/43_super_in_super` has compiled.

### How the numbers come about

- `block(n)` is what the allocator of glibc sets aside for `n` bytes: `n + 8` rounded up to a
  multiple of 16, minus 8, and at least 24. From 128 KiB on a block consists of whole pages, which
  adds up to 4,096 bytes.
- **Place of a value.** In typed native code it is the value itself: 8 bytes for a number, 1 for a
  bool, 8 for a pointer to a text, 24 for a list (data, length, room), and the sum of the fields for
  a struct, as in C. In general code and with the compiler in Super it is 16 bytes, a tag and a
  payload, and in the VM 24. Lists that hold only numbers or only fractions take 8 bytes per element
  everywhere.
- **Declared widths.** In typed native code, and with the compiler in Super, a list whose type says
  `u8`, `i16`, `f32` and the like takes that many bytes per element: 1, 2 or 4. The fields of a
  struct of plain values lie as in C, each at a multiple of its size. The VM and general native code
  keep 8 bytes per number. A variable is always 8 bytes, because it lives in a register.
- **`T?`** of a number, a bool, a text or a struct is a mark and the value in typed native code: 2
  bytes for a `bool?`, 16 for an `i64?`, and 8 more than the struct for a struct with 8-byte fields.
- **Text.** Native: `block(16 + n + 1)`, a header in front and a zero at the end. VM: `block(48)` and
  the bytes themselves, `block(n)`. Compiler in Super: `56 + n + 1`, rounded up to 16.
- **Struct, map or sum with `n` fields** in general native code: `block(72 + 24 n)`, where 24 is a
  name and a value. VM: `block(56)` and `block(24 n)`; the names of the fields exist once for all
  values that were made alike. Compiler in Super: `16 + 16 n` rounded up, and for a map a block with
  the entries. A variant without fields, such as `Tree.Empty`, takes no block at all.
- **List** in general native code: a head, `block(72)`, and `block(16 + 8 n)` for numbers.
- **Room to grow.** A list that grows doubles its room, and at 2^20 elements it is just full. With
  the compiler in Super it grows by a half, which leaves it 17 % larger here. Between two steps a
  list has at most twice (or one and a half times) the room that it needs; `[0; n]` has no room to
  spare.

### What work needs on the way

| Work | Native | Native, general code | VM | Compiler in Super |
|---|---|---|---|---|
| `map`, `keep` and `sum` in one chain | 0 | 0 | 0 | 0 |
| `map` to a new list | 8 | 8 | 8 | 8 |
| `for @xs`, which changes the list itself | 0 | 0 | 0 | 0 |
| `sort` of numbers | 4 | 4 | 4 | 4.1 |
| `join` of texts of 8 bytes | 16 | 12 | 16 | 10.4 |
| `split` into texts of 8 bytes | 48 | 56 | 104 | 98.7 |
| a text in each turn of a loop | 0 | 0 | 0 | 0 |

Bytes for each of 2^20 items: the most that was in use at once above the input, with the result. A
chain makes no lists in between. `sort` moves half of the list aside. `join` makes a text of 9 bytes
for each item, in a text with room to grow. What a turn of a loop makes is gone at its end.

### An increase is a regression

`crates/super-cli/tests/super_in_super/memory.rs` runs `tests/memory_model/values.sr` and `work.sr`
in all four ways, counts every block, and reads what it expects **from the two tables above**. A
number that is more than 10 % higher fails the test, and one that is more than 10 % lower does so as
well, so that the tables stay true. (Allocators of other systems round differently; there the limit
is 35 %. macOS may answer a request for a large block with a freed one of up to twice the size, so there
only more than twice the calculated number fails.) The workflow `memory-gates` does this on every push.

`peaks.txt` beside them has the most that whole programs have in use at once. The same 10 % hold for
them, on Linux with glibc.

### Limits in a program

`#memory(limit)` before a function states how many bytes a call may have in use at once, above what
was there when it began:

```super
#memory(16 * len(xs) + 256)
doubled(xs: [i64]) : [i64] => xs.map(it * 2)
```

A call that takes more ends the program: ``panic: doubled: `memory(16 * len(xs) + 256)` is broken,
bytes in use at once: …``. The limit may use the parameters. Limits can be nested, and before `main`
one covers the whole program. Native code compares the bytes themselves, so `super test --native`
checks a limit exactly; a limit for large lists needs room for the pages, 4,096 bytes for each
list, and on macOS up to twice the list (see above). Values take more room in the VM, up to 128 times for a struct with one bool,
so it stops a call only at 128 times the limit; that finds what grows without end, not what is a
little too large. All tasks of a program count together. `super verify` does not prove limits.

`std.diag.memory` measures a call without a limit: `measure(|| { … }).peak`. Programs that use
neither count nothing.

## How native code does it

Text and the elements of arrays live in blocks with a 16-byte header: the number of holders and the
capacity. Literals carry a header that says they are never released. The header is in front of the
data, so typed code can keep passing plain `const char *` and `int64_t *`.

Native code has two tiers, and both follow the rules above:

| Tier | Used for | Holds values in |
|---|---|---|
| typed | nearly all functions | C variables and structs (`int64_t`, `double *`, …), and `SuperVal`, a tagged value, for a value whose type is only known when the program runs |
| boxed | functions that handle values with a `drop` method, and a few kinds of changes deep inside a value of unknown type | `SuperVal` for everything |

- **Typed tier.** Each C variable that carries memory owns one hold. The compiler writes the
  releases: on overwrite, on every way out of a scope, at the end of each loop iteration, and for
  results that nobody reads. An array grows in place in its variable; the variable gives its buffer
  back when it is reassigned or left, and hands it over on return. Small arrays of a fixed size
  that stay in their function live in the C stack frame and need no release.
- **Boxed tier.** The same, per slot. Runtime functions borrow their arguments and return a value
  the caller owns, unless a comment says otherwise.
- A value of unknown type that meets a typed variable makes that variable boxed. It is never forced
  into the old type.
- A tagged value shares no memory with a typed list. A typed list that becomes part of one is handed
  over if nobody else holds it, and copied once if somebody does. So typed code never has to ask
  whether a list that it changes is also seen through a tagged value.
- A function that changes or returns an argument takes it over: a caller that has no more use for the
  value gives its hold away, and nothing is copied. Lists of one type are lent instead.
- `list = push(list, x)`, `@self.bag.items.push(x)` and `w.a.b[k] = x` take the old value out of
  its place, change it and put it back. There is one holder all along, so nothing is copied,
  however deep the place is.

### Loops that run in parallel

The compiler makes a loop parallel by itself only when its body holds and releases no memory.
An explicit `par` loop may allocate: what an iteration makes is owned by that iteration and is
released at its end. Programs with parallel loops count holders with atomic operations, others
without.

### Limits

- Memory that is reachable from `state` when the program ends is left to the operating system.
- The parts of a string builder made with a fixed size stay until their thread ends.
- When a value is taken out of a place that turns out not to hold one, the leftover is kept in one
  slot per thread until the next time.

`crates/super-cli/tests/memory_use.rs` holds programs that make far more garbage than they keep
(`tests/memory`) to 20 MB natively and 48 MB in the VM, and runs the corpus in `tests/backends`
under AddressSanitizer, UBSan and LeakSanitizer.

## Arenas of a server

`App.serve` adds two arenas. What a request or connection makes is not released piece by piece but
all at once, when it ends.

| Memory | Starts | Ends |
|---|---|---|
| **Owned blocks** (default) | when a value is made | when its last holder is done |
| **Request arena** | `sup_req_enter` | `sup_req_leave`: the cursor goes back, `MADV_DONTNEED` returns the pages |
| **Connection arena** | `socket_conn_enter` | `socket_conn_leave`, in the same way |

Blocks in an arena are never released one by one, and counting does not apply to them. A value that
must live longer is copied out (below); from then on it is an owned block. When a request replaces
such a durable value, for example an entry of a `state` map, the old one is released right there.

A program that never enters a request or connection is compiled without any arena checks.

Debug and ASan builds tag each object with its region (`SUP_REG_FRAME`, `SUP_REG_REQ`,
`SUP_REG_CONN`, `SUP_REG_DURABLE`) and abort when a request pointer is released on its own.

## Request boundary

The **request boundary** is the point in `Server.serve` (and equivalent host
loops) after the handler and response write have finished, and before the next
`read_request`:

1. Promote every value that must outlive the request (see below).
2. Call `sup_req_leave(mark)` — all non-promoted request-arena memory dies at once.
3. Resume with only durable (or frame) pointers live.

Crossing the boundary is allowed only for:

- Integers, floats, bools, and other immediate values.
- Durable-heap pointers (including freshly promoted graphs).
- Host handles (fds, timers) that are not arena pointers.

A durable object **must not** retain a pointer into the request arena after
`sup_req_leave`. The compiler’s escape analysis inserts the promote steps; the
runtime debug check aborts if a tagged REQ
pointer is observed from a DURABLE slot after leave.

## Escape analysis (compiler)

Intraprocedural dataflow (`opt::collect_request_alloc_sites` +
`escape_region::classify_*`) fills facts for every struct/record birth inside a
request-enter function. There is no blanket `has_boundary_promote = in_req`
heuristic: Stay / Promote / Conservative come from real uses (stores, returns,
closures, globals, channels, COW Conn/App updates). Set `SUPER_ESCAPE_VERBOSE=1`
(or `SUPER_ESCAPE_SUMMARY=1`) to print per-class counts and every Conservative
site with its reason.

| Class | Meaning | Codegen |
|---|---|---|
| **Stay** | Proven not to escape the request | Allocate in the request arena; no individual free |
| **Promote** | Proven to escape (stored into durable state, returned across the boundary, captured by a longer-lived closure, sent to another task, etc.) | Durable birth (`super_obj_alloc_durable`) / boundary deep-promote |
| **Conservative** | Analysis cannot prove non-escape (unknown call, complex lvalue, …) | Same as Promote (safe). Listed with reason in verbose output |

Escape sources handled:

- Store into a durable object (COW update of `App` / `Router` / caches).
- Store into a global / `state` / static.
- Return from the handler as part of durable state.
- Capture by a closure that outlives the request.
- Send to another task / thread.
- Insert into a durable collection.
- Unknown callee / complex store → **Conservative** (reason recorded).

**Graph promote** preserves sharing: one durable copy per arena object identity
in the reachable subgraph (a memo table finds objects that are reached twice).

Conservative fallback never leaves a dangling arena pointer in durable state.

## Conn copy-on-write / connection arena

`Conn` is born in the **connection bump arena** at `accept` (`socket_conn_enter`;
region `SUP_REG_CONN`), together with peer-addr / empty-buf strings that used to
be three durable `malloc`/`calloc`s per connection. During a request, COW
updates may allocate in the request arena (**Stay** for intermediates). Before
`sup_req_leave`, `conn_req_revive` deep-promotes connection-lifetime fields into
the connection arena (or leaves an already-`SUP_REG_CONN` Conn in place). After
the connection is finished, `socket_conn_leave` rewinds the conn arena with
`MADV_DONTNEED` (bytes reported as `reclaimed_bytes`; set `SUPER_CONN_TRACE=1`
to print each leave). A regression test covers keep-alive routing after revive.

It is **not** a zero-allocation claim:
request/connection arenas still bump; only durable heap growth per connect is
reclaimed.

`App` / `Router` COW that escapes the request is classified **Promote** (or
conservative promote): the updated aggregate is durable before leave so the
next request still sees routes.

## From the compiler to the generated code

`optimize_module` classifies request-scoped struct/record births and stores
`SiteClass` values on `OptMeta`. The bytecode compiler tags matching
`MakeStruct` / `MakeSum` ops with a birth region (`Chunk.escape_birth`):

| Class | Birth region emitted |
|---|---|
| Stay | `super_obj_alloc_region(..., SUP_REG_REQ)` |
| Promote | `super_obj_alloc_durable(...)` |
| Conservative | `super_obj_alloc_durable(...)` — **never** the request arena |

Untagged Make* ops keep runtime Auto (arena while a request is active). Emitted
C includes an `escape_analysis:` banner. Request leave rewinds the arena with
`MADV_DONTNEED`; **`malloc_trim` is not used**.

## The VM

A value takes 16 bytes in the VM. A list of only integers or only floats holds the bare numbers, 8
bytes each; it turns into a list of values when something else is stored in it.

The VM has no arenas. Its values own their memory and are released where the compiler decided, in
servers as anywhere else. `sys_req_*` and `sys_conn_*` do nothing there except keep track of
nesting (`crates/super-runtime/src/stacks.rs`), and `sys_req_stats` reports zeros.

## What the probes measure

| Probe | Measures | Does **not** measure |
|---|---|---|
| `scripts/alloc_probe.sh` / `LD_PRELOAD` `alloc_count.c` | Counts of `malloc` + `calloc` + `realloc` (and matching `free`) per `GET /ping`, and separately per connection | Arena bumps, mmap, stack |
| `socket_req_stats().arena_bytes` | Bytes bumped in the request arena **during the current request** (reset to 0 on `sup_req_leave`) | Process RSS; durable heap |
| `socket_conn_stats().reclaimed_bytes` | Bytes rewound on the **last** `sup_conn_leave` (`MADV_DONTNEED`) | Per-request malloc |

**Measured (this tip, Linux AOT, keep-alive `/ping` that returns `socket_req_stats`):**

```text
# Mid-request (includes building the JSON stats response itself)
arena_bytes=78568  stay_objs=24  promoted_objs=0

# Connection leave (SUPER_CONN_TRACE=1, fresh Connection: close)
super: conn-arena leave reclaimed_bytes=544 enter_count=N leave_count=N
```

**Public claim wording:** **zero malloc per request on the request path**
(`alloc_probe` pins `0.00` allocations / `0.00` frees per request; each new connection makes 4
heap calls in the event kernel). Never say **zero-alloc** —
request and connection arenas still bump and reclaim in bulk.

## What this is not

- Not a garbage collector: nothing searches for unused memory, and nothing runs on its own.
- Not a claim of zero heap allocations / “zero-alloc” (see `alloc_probe` and `docs/facts.json`).
- Not a freelist of individually freed request objects: an arena ends as a whole.
