# Super, Rust and Rattle

What Super has of Rust, what it does differently, and what it does not have. The last section says
what Super took from Rattle.

Short answer: Super covers what a server, a command-line tool, a data program or a game needs from
Rust. It does not cover what Rust offers for kernels, drivers and other code that places bytes in
memory itself, and its libraries and tools are far younger.

## Memory

| | Rust | Super |
|---|---|---|
| Garbage collector, manual `free` | none | none |
| Owner of a value | the binding it was moved to | the same; the last use of a local moves it |
| Second holder | `clone()`, `Rc` or `Arc`, written by hand | the compiler counts holders, and a write copies first if there is another one |
| Reference to a place | `&T`, `&mut T` with lifetimes, stored and returned | `@x` as an argument only; it cannot outlive its call |
| Use after free, double free, data races | excluded by the type system in safe code | excluded: values have no addresses, tasks work on copies, and shared state goes through `shared` cells and channels |
| Null | `Option<T>` | `T?` |
| Destructors | `Drop` | `Drop`, at the same moment in the VM and in native code |
| Cycles | possible with `Rc` and `RefCell`, and they leak | cannot be built, since only the sole holder of a value may change it |
| Cost that is not in the source | none | counting and copy on write, where a second holder exists |

The rules are in [MEMORY_MODEL.md](MEMORY_MODEL.md).

## Language

| Rust | Super |
|---|---|
| `struct`, `enum` with data, `match` that must be exhaustive | the same (`when`) |
| A newtype whose constructor checks the value | `Month = i64 where 1 <= it && it <= 12`: checked wherever a plain value becomes a `Month` |
| `Option`, `Result`, `?` | `T?`, `T!`, `or`, `or return`, `or err { … }` |
| Traits, static dispatch, operators, default methods, generic traits | the same |
| Associated types and constants | the same: `Item: type` and `LIMIT: i64` in a trait, `C.Item` and `C.LIMIT` where they are used |
| `impl Trait for Type` | in the header of the type, `User: Loud = { … }`, or later and in any file, `User: Loud = extend { … }`. There is no orphan rule: the compiler sees the whole program and reports a second one |
| `dyn Trait` | a parameter or field typed as the trait |
| Generic functions and types with bounds | the same: `largest[T: Ord](items: [T]) : T?`, `Stack[T] = { … }`. Checked against the bounds where they are declared, and compiled once for each type. The arguments, or the type declared for the result, say what `T` is |
| `impl Trait` arguments | a parameter with a trait as its type; one without a type is specialized for each call |
| Closures, iterators | function values with captured copies; pipelines that are fused into one loop |
| `const fn`, `const` generics | any function runs at compile time (`#f(x)`, `#for`, `#if`), also over the fields of a type |
| `macro_rules!`, procedural macros | rule macros with hygiene, and code as values (`'{ … }`) |
| `async`, threads, channels, `select!`, scoped threads | tasks (`spawn`, `scope`), channels, `select`, `par` loops |
| `Mutex`, atomics | `shared` cells, with atomic `+=` |
| `u64`, `u128`, `i128`, checked arithmetic | operators work on signed 64-bit integers and wrap; widths of fields give the C layout. `std.core.wide` has the types `U64`, `U128` and `I128`, `std.core.int` checked and saturating functions, and `std.core.decimal` exact decimals. Slower than in Rust, where the processor does it |
| Raw pointers, volatile access | `std.sys.mem`: numbers and bytes at an address, each read or written exactly once and in order; `MemRegister` for the registers of a device, `MemBuffer` for memory with a fixed address, checked and freed by itself |
| `extern "C"`, `libloading`, callbacks | `std.sys.ffi`: functions of C libraries with a declared signature, structs, callbacks |
| `no_std` programs for bare processors | `super build --target` for x86-64, ARM64, RISC-V and Cortex-M without a system: the heap, texts, lists, maps and closures work as everywhere |
| Slices without a copy | a slice is an array of its own |
| `#[test]`, doc tests | `test` blocks, with parameters that try many values (`proptest` in Rust), and `#replace` for a function that a test has to do without (`mockall`) |
| Modules, visibility, `cfg`, features | the same |

## What Rust has and Super does not

- **Inline assembly, unions and custom allocators.** Super's own values live where the compiler puts
  them. An instruction that C cannot write goes into a C file that is linked along.
- **`unsafe` as a word of the language.** Raw memory is a library, below; a review has to look for
  `use std.sys.mem` and `use std.sys.ffi` and not for a block.
- **Interrupt handlers and tasks on bare processors.** A handler has to be written in C, and
  channels need a system.
- **Traits for all types at once.** No `impl<T: Display> Loud for T`, none for `i64` or `[T]`, and no
  associated types that have parameters themselves.
- **Explicit SIMD.** `#simd` checks that a loop may be vectorized and leaves the rest to the C
  compiler.
- **Tuned layouts.** No `repr(packed)`, niches or bit fields. Structs have the C layout.
- **An ecosystem.** 160 modules of one author stand against crates.io. No independent audit, and no
  large installation in production.
- **Years.** Rust has a specification effort, several compilers in the making and a decade of use.

## What Super has and Rust does not

- Laws and contracts in the language, proved, bounded or tested by `super verify`.
- `#uses(files)`: what a function or a package may touch outside of the program, checked through all calls.
- `#memory(limit)` on a function, and formulas for the size of every value that the tests of the compiler enforce.
- A VM and a native compiler for the same program, and code that is exchanged while it runs.
- HTTP server with TLS and workers, databases, JSON, templates and a GUI in the standard library.
- One tool without plugins for packages, formatting, linting, tests, proofs and editors.

## What Super took from Rattle

[Rattle](https://github.com/anthropics/rattle) is a research language from Anthropic, published in
December 2026. Its programs carry `requires` and `ensures` contracts, and its compiler refuses a
program whose contracts are not proved, down to the bytes of the executable.

| Idea in Rattle | In Super |
|---|---|
| The contract stands on the function: `requires`, `ensures`, `result` | `#requires(…)`, `#ensures(…)`, `result`, and `old_x` for the value of an `@` parameter before the call |
| A caller has to show what a function requires | a broken requirement is a panic, a panic falsifies a law, and calls are inlined in laws. So the contract of a caller covers it |
| Proofs cannot contain holes, and their quality need not be trusted | `#todo` in a proof is an error, a lemma has to be proved itself, and the law is still decided on its own statement |
| Only what was stated needs a review | laws stand in files of their own, and `laws.lock` with `--locked-laws` shows any change of a law or contract |
| Say what is trusted | the trusted base in SPECIFICATION.md §7.1 and [SAFETY_CLAIMS.md](SAFETY_CLAIMS.md) |

Super's prover is a different and smaller thing:

- Rattle has a proof assistant, so a person or a model can prove anything that is true. Super decides
  laws by itself, with symbolic execution, what is known about each number, and a SAT solver. That
  needs no proof text, and it gives up sooner: loops without a known limit, square roots and calls of
  the system are out of reach. Integers, floats, structs, and texts, bytes and lists up to a length
  are within it.
- Rattle proves what the executable does. Super proves what the bytecode does and trusts its own
  compiler, the VM, the C compiler and the runtime library.
- In Rattle a proof is a condition for the guarantees. In Super the checks at run time (indexes,
  division, requirements) stay in every build, and memory safety does not depend on a proof.

[LAWS_STATUS.md](LAWS_STATUS.md) lists for every law of the standard library whether it is proved,
checked, bounded or only tested.
