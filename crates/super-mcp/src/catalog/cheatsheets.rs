//! Compact Super cheatsheets by topic.

#[derive(Clone, Copy)]
pub struct Cheatsheet {
    pub id: &'static str,
    pub title: &'static str,
    pub body_md: &'static str,
}

pub const ALL: &[Cheatsheet] = &[
    Cheatsheet {
        id: "syntax",
        title: "Syntax essentials",
        body_md: r#"# Syntax essentials

| Idea | Spelling |
|------|----------|
| Export | `+name = 1`, `+area(r: f64) : f64 => r * r * 3.14` |
| Typed local | `port: u16 = 8080` |
| Struct literal | `.{id, name}` |
| Mutable call | `@obj.method()` |
| Optional | `T?`, `none`, `x or default` |
| Error | `T!`, `fail "msg"`, `x or err { ... }` |
| Panic | `panic`, `panic "msg"`, `#todo`, `#unimplemented`, `#unreachable`, `#assert`, `#dbg` |
| Test | `test "name" { ... }` |
| Range for | `for 0..n { ... }` |
| Iterable reduce | `xs.keep(...).map(...).sum()` / `.mean()` / `.par_sum()` |
| Interp | `"hi {name}"` |
"#,
    },
    Cheatsheet {
        id: "reductions",
        title: "Trait-based reductions",
        body_md: r#"# Trait-based reductions

| Method | Notes |
|--------|-------|
| `sum` / `product` / `min` / `max` | Associative; fuse with `map`/`keep` |
| `any` / `all` | Optional predicate `xs.any(it > 0)` |
| `mean` / `variance` | Welford single-pass |
| `reduce(init, acc + it)` | Custom fold; `acc` + `it` bound |
| `par_sum` / `par_mean` / … | ParIterable; OpenMP on C23 when pure |
| `median` / `quantile` | `std.math.stats` on contiguous slices only |

```super
main() {
    xs = [3, 4, 5]
    print(xs.keep(it > 3).sum())            // 9
    print(xs.mean())                        // 4
    print(xs.reduce(1, acc * it))           // 60
}
```

`sum` and `product` of values with their own `add` or `mul` give a `T?`: `none` for an empty list.
"#,
    },
    Cheatsheet {
        id: "imports",
        title: "Common imports",
        body_md: r#"# Common imports

```text
use std.core.str
use std.fmt.json
use std.net.http
use std.game.ecs
use std.cli.cmd
use std.diag.test
use std.io.poll
use std.sys.time
```

Vendor Pods (not stdlib): `use openai`, `use neon`, … after declaring the Pod dependency.
"#,
    },
    Cheatsheet {
        id: "cli",
        title: "CLI commands",
        body_md: r#"# CLI

```
super new my_app [--bin|--lib|--macro]
super run [file.sr] [--jit]   # --jit: run a cached C23 build instead of the VM
super run --watch [file.sr]      # new code while it runs; `state` keeps its values
super test [path]                # --filter TEXT, --failed, --list, --slowest N, --native
super check [file.sr]
super verify [file.sr]           # laws: proved, checked, bounded, tested, falsified, unproved
super lint [path]
super build [--release] [--backend c23|vm] [--mode aot|bytecode]
super build --target wasm32-wasi
super build --target aarch64-unknown-linux-gnu -r
super targets      # list linux/windows/macos/android/wasm triples
super lsp
super mcp          # agent knowledge server (stdio MCP)
super doc [path]
super disasm --jit file.sr       # what the JIT compiles, and what keeps functions in the VM
super add github:owner/repo@tag  # also: remove, update, fetch, vendor
super fmt [path]
super install / uninstall / list / which
```

`[build] target` / `targets = […]` in Pod.toml select destinations; artifacts land under
`target/<triple>/<profile>/` (host keeps `target/<profile>/`). Cross/wasm prefer `zig cc`.
"#,
    },
    Cheatsheet {
        id: "types",
        title: "Types & visibility",
        body_md: r#"# Types

Primitives: `i64`, `u16`, `f64`, `f32`, `bool`, `str`, `none`.
Structs: `Point = { x: i64, y: i64 = 0 }`.
Lists and maps: `[i64]`, `{str: f64}`.
Generic: `Stack[T] = { items: [T] = [] }`, used as `Stack[i64]{}`; `largest[T: Ord](items: [T]) : T?`.
With a condition: `Month = i64 where 1 <= it && it <= 12`; `Month.of(n)` gives a `Month!`.
Integers wider than `i64`: `U64`, `U128`, `I128` of `std.core.wide`.
Sum types: one variant per line, `Pending`, `Paid(amount: f64)`; methods may follow.
Construct with `Status.Pending` / `Status.Paid(49.95)`; match with `when s { Status.Paid { amount } => … }`.
A variant without payload also stands for its position as an integer.
Middleware is the `Mw` sum (`Mw.Logger`, `Mw.Bearer(token)`); defaults are `before`/`after`; override via `App.replace` / `remove`.
Visibility: module private default; `+` export; struct members public; `-` private.
"#,
    },
];

pub fn find(id: &str) -> Option<&'static Cheatsheet> {
    ALL.iter()
        .find(|c| c.id == id || c.title.eq_ignore_ascii_case(id))
}
