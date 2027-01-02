# The Super Programming Language Specification

Language specification for Super 0.1.0 (Round 5 language revision)

## 1. Status, scope, and conformance

This document specifies the source language accepted by the Super 0.1.0
toolchain, including the Round 5 revision (block and assertion macros, the
§3.9 design rule, `super fmt`, and `super lint`). The product, crates, CLI,
installer, site, and release tag are 0.1.0; the Round 5 revision is not a
separate product version. Published benchmark measurements remain the frozen
0.1.0 measurement, taken on a single machine. This
document is normative where it uses “shall”, “must”, or grammar productions,
and explanatory where it describes implementation strategy. Super source files
use the `.sr` extension. Every source file is a module; there is no `mod`
declaration keyword. The reference implementation is the Rust workspace in
this repository.

A conforming implementation shall:

1. tokenize and parse the grammar in this document;
2. diagnose violations before execution where the static rules require it;
3. preserve observable evaluation order, integer/float results, mutation, and control flow across the VM, JIT, and C23 AOT paths;
4. implement module privacy, `@` mutation rules, optional/error handling, and root-lifetime checks;
5. accept `Pod.toml` Pods and produce reproducible `Pod.lock` Git pins.

The implementation may optimize, fuse, specialize, vectorize, or erase constructs when the resulting behavior is unchanged. Tests are compilation units for `super test`; release builds may strip them.

## 2. Source text and lexical structure

### 2.1 Encoding, layout, and statement boundaries

Source text is UTF-8. The lexer recognizes ASCII letters in identifiers; non-ASCII text is valid inside strings and comments. Horizontal and vertical whitespace separate tokens. Newlines normally have no token, but a newline before binary `+` or `-`, or before `(` or `[`, ends the preceding expression, so the next statement is never read as its continuation; that also holds for a `(` below a line that ends with `.name`. Statements are separated by newlines. The semicolon appears only inside array-repeat literals (`[0; n]`); using `;` as a statement separator or terminator is a syntax error.

Code may be nested 1,000 levels deep, and an expression may have 3,000 parts in a row (`a + b + …`, `x.f().g()…`). More is E0001.

An identifier starts with `A`–`Z`, `a`–`z`, or `_`, followed by zero or more ASCII letters, digits, or `_`. Names are case-sensitive. By convention, types and sum variants use `UpperCamelCase`, exported constants may use capitals, and values use `snake_case`.

```ebnf
letter        = "A"…"Z" | "a"…"z" | "_" ;
digit         = "0"…"9" ;
hex-digit     = digit | "A"…"F" | "a"…"f" ;
oct-digit     = "0"…"7" ;
bin-digit     = "0" | "1" ;
identifier    = letter, { letter | digit } ;
```

### 2.2 Keywords

The reserved keywords in 0.1.0 are:

```text
after await break chan Code continue each else embed ensure err fail false
for if in loop none or panic par parallel return scope select shared spawn
state test trait true type use when while
```

After a dot, and before the colon of a field, map key or struct literal entry, a keyword is an ordinary name: `{type: "word", for: 2}`, `token.type`. `after`, `Code`, `err`, `parallel`, `scope`, `state`, `test`, `trait`, `type` and `use` may also name variables, parameters and loop variables.

The contextual keywords are `as`, `it`, `index`, `self`, `where`, `extend`, and `_`. Each
has meaning in one grammatical position only (import renames; implicit loop and
closure names; method receivers; types with a condition; extensions; wildcards and inferred
types) and is an ordinary identifier everywhere else. No other identifier is special: names
such as `sum`, `len`, `routes`, `get`, `post`, `put`, and `delete` are ordinary
names resolved as values, functions, or methods.

The rule that governs this list is stated in §3.9.

### 2.3 Literals

Decimal integers and floats permit `_` separators. Integer literals also support hexadecimal `0x`, binary `0b`, and octal `0o` prefixes. Separators do not affect value. A decimal literal must fit in `i64`; the prefixed forms write up to 64 bits, so `0xFFFF_FFFF_FFFF_FFFF` is `-1`. A larger one is an error (E0001). A leading `-` is folded into a numeric token when it cannot be an infix subtraction; otherwise it is unary negation.

```ebnf
dec-int       = [ "-" ], digit, { digit | "_" } ;
hex-int       = [ "-" ], "0", ("x" | "X"), hex-digit, { hex-digit | "_" } ;
bin-int       = [ "-" ], "0", ("b" | "B"), bin-digit, { bin-digit | "_" } ;
oct-int       = [ "-" ], "0", ("o" | "O"), oct-digit, { oct-digit | "_" } ;
exponent      = ("e" | "E"), [ "+" | "-" ], digit, { digit | "_" } ;
float         = [ "-" ], digit, { digit | "_" },
                (".", digit, { digit | "_" }, [ exponent ] | exponent) ;
integer       = dec-int | hex-int | bin-int | oct-int ;
boolean       = "true" | "false" ;
none-literal  = "none" ;
string        = '"', { escaped-char | interpolation | string-char }, '"' | raw-string ;
interpolation = "{", expression, "}" ;
```

Examples:

```super
main() {
    mask = 0xff_00_ff
    limit = 1_000_000
    ratio = 6.022e2
    print("{mask} {limit} {ratio}")     // 16711935 1000000 602.2

    id, pos = 7, {x: 1.5}
    print("entity {id} at {pos.x}")     // entity 7 at 1.5
}
```

Strings are immutable language values. Interpolation is retained in the string token and lowered by the compiler. Each hole is rendered with `Display`: arrays, maps, records, structs, and commands have a witness, and a type that declares `Display` or `ToString` replaces it with a direct call. A hole that is not an expression (`{}`, `{1, 2}`, `\{`) stays literal text, and holes inside it still count: `"{\"n\": {n}}"` is `{"n": 5}` when `n` is 5. Raw strings do not interpolate.

#### 2.3.1 Escape sequences

Inside an ordinary string literal a backslash begins an escape sequence, which the lexer validates and the compiler decodes. An unrecognized or malformed escape is a syntax error (E0001).

```ebnf
escaped-char  = "\", ( "n" | "r" | "t" | "0" | "\" | '"' | "'" | "{" | "}"
                     | "x", hex-digit, hex-digit
                     | "u", "{", hex-digit, { hex-digit }, "}" ) ;
```

| Escape | Value |
| --- | --- |
| `\n`, `\r`, `\t` | U+000A, U+000D, U+0009 |
| `\0` | U+0000 |
| `\\`, `\"`, `\'` | backslash, double quote, single quote |
| `\{`, `\}` | literal braces; they never start an interpolation |
| `\xNN` | the code point `NN`, which must be at most `7F` |
| `\u{H…}` | a Unicode scalar value written with 1–6 hex digits |

#### 2.3.2 Raw strings

A raw string literal is `r`, zero or more `#`, `"`, a body, `"`, and the same number of `#`. The body ends at the first `"` followed by that many `#`. It contains no escapes and no interpolation (`\` , `{`, and `}` are ordinary bytes), may span lines, and has type `str` like any other string. `r` not followed by `#*"` is an ordinary identifier.

```ebnf
raw-string    = "r", { "#" }, '"', { any-char }, '"', { "#" } ;   (* hash counts equal *)
```

```super
main() {
    path = r"C:\Users\admin\notes.txt"
    quoted = r#"say "hi" \d+ {x}"#
    print(path)                         // C:\Users\admin\notes.txt
    print(quoted)                       // say "hi" \d+ {x}
}
```

Lexically a raw string is stored as the equivalent escaped string (`\` → `\\`, `"` → `\"`, `{` → `\{`, `}` → `\}`), so every later phase treats it as an ordinary string whose decoded value equals the source bytes.

### 2.4 Comments and documentation

`//` begins an inert line comment. `/* … */` is an inert block comment. Block comments are not nested.

Documentation comments are tokens, not trivia. The parser attaches them to the next declaration (module item, field, method, variant, or local binding) and `super doc` renders that text as Markdown. The language server shows the same text on hover, completion, signature help, and outline detail. Editors highlight the forms below as documentation rather than as ordinary comments.

| Form | Attached to |
|---|---|
| `/// text` | the next declaration |
| `/** text */` | the next declaration |
| `//! text` | the enclosing module, or the enclosing type when written inside its body |
| `/*! text */` | the enclosing module, or the enclosing type when written inside its body |

`////` and `/***` stay ordinary comments. A documentation comment that is not followed by a declaration is a syntax error.

Two legacy executable meta-comment forms are tokens rather than trivia: `//# directive` and `/*# directive #*/`. First-class `#inline`, `#simd`, and related attributes are preferred.

```super
/// Adds two values.
+add(a: i64, b: i64) => a + b

main() {
    total = 0
    //# unroll(4)
    for 0..10 { total = add(total, it) }
    print(total)                        // 45
}
```

### 2.5 Operators and punctuation

The lexical operators are:

```text
+  -  *  /  %  =  ==  !=  <  <=  >  >=
+= -= *= /= %= &= |= ^= <<= >>= >>>=  .  ..  ,  ;  :  ?  !  @  #
$  '{  ${  =>  |  &  ^  ~  &&  ||  <<  >>  >>>
( ) { } [ ]
```

`+` has two declaration roles in addition to addition: at module scope it exports the following declaration, and in a public struct redundant `+field` explicitly marks a public field. `-field` marks a private struct field. `@` creates or forwards an in-place mutable borrow and is also required at mutation-capable parameters and selected loop targets. `#` introduces compile-time declarations, references, blocks, conditions, loops, and recognized attributes.

Expression precedence, from strongest to weakest, is postfix call/field/index, unary (`-`, `!`, `~`, `@`, `await`, `spawn`, `shared`), multiplicative, additive, shifts, comparisons/equality, bitwise, logical `&&`, logical `||`, range `..`, ternary `?:`, assignment, then `or`. Assignments associate right-to-left; ordinary binary operators associate left-to-right.

## 3. Complete syntactic grammar

The EBNF is descriptive of the accepted 0.1.0 surface. `NL` denotes a source newline where statement separation is needed. Braced bodies remove most newline ambiguity.

### 3.1 Modules and items

```ebnf
module          = { item } ;
item            = { meta-attribute },
                  ( use-item | test-item | state-item | comptime-item
                  | declaration ) ;

visibility      = [ "+" ] ;
declaration     = visibility,
                  ( function-def | type-def | binding | multi-binding )
                | multi-binding ;

use-item        = [ "+" ], "use", module-path, [ ".", "{", use-name,
                  { ",", use-name }, "}" ], [ "as", identifier ] ;
use-name        = identifier, [ "as", identifier ] | "#", identifier ;
module-path     = identifier, { ".", identifier } ;

binding         = identifier, [ ":", type-expr ], "=", expression ;
multi-binding   = multi-bind-target, { ",", multi-bind-target }, "=",
                  expression, { ",", expression } ;
multi-bind-target = [ "+" ], identifier, [ ":", type-expr ] ;
comptime-item   = "#", ( binding | comptime-if | comptime-for
                  | comptime-block ) ;

state-item      = "state", identifier, "=", expression ;
test-item       = "test", string, block ;

```

Every `.sr` file is a module. Items are private unless prefixed by `+`. `use auth` resolves a sibling `auth.sr`; `use models.{User, Task}` imports selected exports, with `#` before a macro as in `use std.net.http.{App, #routes}`, and a name that the module does not export is `E0101` (`E0104` if it is private there); `use std.net.http` resolves an embedded or installed standard-library module (canonical manifest path `layer.module`; short aliases like `use std.http` still resolve but are deprecated in new code). **Braced multi-import:** when every name in `use std.data.{column, frame, plan}` resolves as a *loadable sibling module* under the path prefix, the brace expands to the same bindings as separate `use std.data.column` / `use std.data.frame` / `use std.data.plan` lines (LoC-friendly). If no selector is a loadable module, braces keep export-select semantics (`use models.{User}`, `use std.poll.{POLL_READ}`). A mix of loadable modules and unknown names is an error (`braced multi-import`). `use std.gui as App` binds that module under the local name `App`, so `App.Gui.new(...)` and `App.byte_len(...)` resolve through the alias. `use std.gui.{Gui as Desk}` adds `Desk` as another name for the exported type or function; `Desk.new(...)` calls `Gui.new`. `as` is contextual and is not a reserved word. The original export stays available. An unused import is still `E0305`, and using either the alias or an imported name counts as a use. `state` is module-root mutable storage that keeps its value across a hot reload (§6.5).

### 3.2 Types, structs, and sums

```ebnf
type-expr       = primary-type, { "?" | "!" } ;
primary-type    = module-path, [ type-args ] | "type"
                | "Code", "[", type-expr, "]"
                | "chan", "[", type-expr, "]"
                | "[", type-expr, "]"
                | "{", type-expr, ":", type-expr, "}" ;
type-args       = "[", type-expr, { ",", type-expr }, "]" ;
type-params     = "[", type-param, { ",", type-param }, "]" ;
type-param      = identifier, [ ":", bounds ] ;
bounds          = trait-ref, { "+", trait-ref } ;

type-def        = identifier, [ type-params ],
                  [ ":", trait-ref, { ",", trait-ref } ],
                  "=", "{", ( struct-body | sum-body ), "}"
                | identifier, "=", type-expr, "where", expression ;
trait-ref       = identifier, [ type-args ] ;
struct-body     = { struct-member, [ "," ] } ;
struct-member   = field-def | method-def | own-type | own-constant ;
field-def       = [ "+" | "-" ], identifier, ":", type-expr,
                  [ "=", expression ] ;

sum-body        = sum-member, { [ "," ], sum-member } ;
sum-member      = variant-def | method-def | own-type | own-constant ;
variant-def     = identifier,
                  [ "(", identifier, ":", type-expr,
                    { ",", identifier, ":", type-expr }, ")" ] ;

method-def      = [ "+" | "-" ], function-def ;
```

The built-in scalar names are `bool`, `i8`, `i16`, `i32`, `i64`, `i128`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`, and `str`. Unannotated integer literals default to `i64`; unannotated floats default to `f64`. Every whole number can go where another whole type is declared, but only if it fits: a literal that does not is a compile error (E0201, ``expected `u8`, found `300` ``), and a value that the compiler cannot be sure of is tested when it arrives and stops the program with the same words. Nothing is cut off silently; write `n & 0xff` for that. Overflow of signed `i64` arithmetic wraps with two's-complement semantics (`-fwrapv` / VM wrap) in all profiles; division by zero is a runtime error. Explicit wrapping, checked, and saturating helpers for narrower widths live in `std.core.int`. C23 mapping: `u8`→`uint8_t`, `u16`→`uint16_t`, `u32`→`uint32_t`, `u64`→`uint64_t`, `i8`→`int8_t`, `i16`→`int16_t`, `i32`→`int32_t`, `i64`→`int64_t`, `i128`→`__int128`. A width decides the space in lists and structs, the numbers that fit there, and the type in C, not the arithmetic: that is done with signed 64-bit integers and with `f64` everywhere, so sums of small numbers do not overflow, an `i128` holds nothing beyond `i64`, and the upper half of `u64` appears as negative numbers. `u64` and `i128` are not tested. A value that is stored as `f32` is rounded to one. A variable without a declared type, a list literal and the result of arithmetic are `i64` or `f64`, whatever they were computed from. `a + b` for two lists is as wide as the numbers of both need: `[u8] + [i32]` is an `[i32]`, `[i8] + [u8]` an `[i64]`, and `[u8] + [7]` stays a `[u8]`. In native programs whose types are known, a `[u8]` takes one byte for each element and a struct has the size of its layout in C; the VM and values of unknown type keep 8 bytes for each number in a list (`docs/MEMORY_MODEL.md`). `std.core.wide` has numbers of the full width: `U64`, `U128` and `I128` with arithmetic, comparison and text, and `mul_div` and `mul_mod` with a 128-bit intermediate result. `_` in a parameter type position requests inference/specialization. A named struct uses flat C-compatible field layout. In an exported struct, fields and methods are public by default; prefix a member with `-` to keep it file-private (this module and `test` blocks). A leading `+` on a field or method is redundant and ignored — only top-level declarations use `+` to export. Sum variants have a discriminant and an inline payload sized to the largest variant.

```super
+User = {
    id: i64
    name: str
    balance: f64 = 0.0
    -secret: str = ""

    credit(@self, amount: f64) {
        self.balance += amount
    }

    -recompute(@self) {
        // file-private helper
    }
}

Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}
```

`[T]` is the type of a list whose elements are `T`, and `{str: T}` that of a map from text to `T`. The keys of a map are always `str`; `Dict[K, V]` of `std.core.collections` takes keys of any type.

#### Types with parameters

A name in brackets after the name of a type stands for a type that each use chooses:

```super
Stack[T] = {
    -items: [T] = []

    push(@self, item: T) { @self.items.push(item) }
    pop(@self) : T? => @self.items.pop()
    each[U](self, change: Fn[T, U]) : [U] {
        out: [U] = []
        for self.items { @out.push(change(it)) }
        out
    }
}

Tree[T] = {
    Empty
    Node(left: Tree[T], value: T, right: Tree[T])
}

main() {
    names = Stack[str]{}
    @names.push("Amina")
    print(names.each(|name| => len(name)))      // [5]
    tree: Tree[i64] = Tree.Node(Tree.Empty, 7, Tree.Empty)
    print(tree)     // Tree[i64].Node{left: Tree[i64].Empty, right: Tree[i64].Empty, value: 7}
}
```

`Stack[str]` and `Stack[i64]` are two types with nothing in common but the source: each has its own layout, and a value of one does not fit the other (E0201). The compiler makes one the first time its arguments appear, so there is no cost at run time. Two uses with the same arguments name the same type.

- Inside the type, `T` is a type about which only its bounds are known. `Heap[T: Ord]` accepts types that declare `Ord` (the built-in types count as declaring the language traits that they support), and its methods may order values of `T`. Several bounds are joined with `+`: `T: Ord + Display`. An operation that no bound allows is an error in the declaration, whatever the uses are: `a < b` needs `Ord`, `a + b` and `xs.sum()` need `Add`, `-a` needs `Neg`, `for a` needs `Iter`, `a[i]` needs `Index`. `==`, text and storing need none. An argument that lacks a bound is E0203 at the use, and so is a type whose `add` gives something else than the type itself: `a + b` is taken to be a `T`. Code that asks the type itself something at compile time, such as `#for f in T.fields`, is checked for each use instead.
- The number of arguments has to match, and a bare `Stack` is not a type (E0203). A case of a sum may be written without them where the type is known, `Tree.Empty`; the other side of `==`, `or` or `?:` can say it too. `.{…}` takes them from the place.
- A type may contain itself with the same arguments, not with ever larger ones.
- A method may have parameters of its own, as `each[U]` has. One with the name of a parameter of the type hides that one.
- A function with parameters can be passed on as a value, `xs.map(twice)`. It then takes anything, and what it gives has type `_`. `xs.map(twice[i64])` passes the one for `i64`, and its result is known.
- `Stack[i64]` can be passed where a type is expected, as in `json_decode(Stack[i64], text)`.

#### Types with a condition

`Name = type where condition` declares a type whose values are those of `type` for which the condition is true. In the condition, `it` is the value:

```super
Month = i64 where 1 <= it && it <= 12

Invoice = {
    month: Month
    cents: i64
}

next(m: Month) : Month => m == 12 ? 1 : m + 1

main() {
    invoice = Invoice{month: 12, cents: 4_950}
    print(next(invoice.month))              // 1
    print(invoice.month + 1)                // 13

    month = Month.of(13) or err {
        print(err)                          // 13 is not a Month: `1 <= it && it <= 12` is false
        1
    }
    print(month)                            // 1
}
```

- `type` is a number type, `bool`, `str`, `duration`, or another type with a condition; then both conditions have to hold. A list or struct is E0201: give its elements or fields a type with a condition. The condition is a `bool` and may use constants and functions of the module, but no `state` and not the type itself (E0201): a value that has the type once must keep it. `where` stands on the line of the type and is an ordinary name elsewhere.
- The condition is checked wherever a value of the plain type reaches a place of the type: a variable, a field, a parameter, a result, an element of a list or map, the payload of a sum, a `state`, a message to a channel. That includes assigning (`m += 1`), what a function does to the place through `@`, and values of type `_`. `T?` accepts `none`. A variable that a loop or a `when` arm names (`for m in months`, `Case.One { m } => …`) is one of the plain type; `for @months` changes the places themselves and is checked.
- A constant that breaks the condition is E0201: `m: Month = 13` does not compile. This holds where the compiler can work out the condition, which takes comparisons, `&&`, `||`, `!`, `+`, `-`, `*` and `%` of literals. Any other value is checked when the program runs, and a wrong one is a panic. A value that comes from a place of the same type is not checked again, except that a function always checks its parameters.
- What is read from such a place has the plain type: `m + 1` is an `i64`, and so is `n` after `n = m`. The type exists only for the checker: a `Month` is stored, printed and passed to C as an `i64`.
- `Month.of(value)` gives a `Month!`: the value, or an error that names the condition. For a type that stands on another one with a condition, `of` takes a value of that type, so a value that breaks the inner condition is a panic.
- Decoders check the condition too: `json_decode(Invoice, text)` with `"month": 13` gives the error ``month: 13 is not a Month: `1 <= it && it <= 12` is false``. A `state` that outlives a change of the program has to meet the condition as it is then (§6.5).
- `[Month]` fits where `[i64]` is declared. The other way round is E0201, and so is lending a `[Month]` with `@` as an `[i64]`: nothing would check the elements. Build the list element by element, or write it as a literal.
- In a law, the condition of a parameter's type is given: `super verify` looks only at values that meet it (§7.1).

#### Traits, declared inline

```ebnf
trait-def       = identifier, [ type-params ], "=", "trait",
                  "{", { trait-method | trait-type | trait-constant }, "}" ;
trait-type      = identifier, ":", "type", [ "+", bounds ], [ "=", type-expr ] ;
trait-constant  = identifier, ":", type-expr, [ "=", expression ] ;
trait-method    = [ "+" | "-" ], identifier, "(", [ parameter-list ], ")",
                  [ ":", type-expr ], [ function-body ] ;
conforming-type = identifier, [ type-params ], ":", trait-ref,
                  { ",", trait-ref }, "=",
                  "{", ( struct-body | sum-body ), "}" ;
extension       = identifier, [ type-params ], ":", trait-ref,
                  { ",", trait-ref }, "=", "extend",
                  "{", { method | own-type | own-constant }, "}" ;
own-type        = identifier, ":", "type", "=", type-expr ;
own-constant    = identifier, "=", expression ;
```

A trait is a method contract: signatures, and methods with a body for types that have none of their own. A struct or sum type declares the traits it satisfies in the type header, in the same place a binding declares its type: `+Toggle: Widget = { … }`. Several traits are a comma list: `+Sprite: Widget, Anim = { … }`. The methods are written once, inline, on that type.

Conformance is static and nominal. For each declared trait the type must provide every method. A match requires the same parameter count (the receiver counts), the same `@` on each parameter, the same parameter types after the receiver, and the same return type when the trait names one. The receiver's type is the owner on each side and is not compared. A trait parameter written `_`, or left untyped, accepts any type on the struct. A header that names an unknown trait, omits a method, or disagrees on that signature is `E0203`.

**Methods that a trait supplies.** A trait method with a body is a method of every type that declares the trait and does not write one itself. The body sees `self` as that type, and may call the other methods of the trait.

```super
Shape = trait {
    area(self) : f64
    describe(self) : str => "covers {self.area()}"
}

Square: Shape = {
    side: f64
    area(self) : f64 => self.side * self.side
}

main() {
    print(Square{side: 2.0}.describe())     // covers 4
}
```

**Traits with parameters.** `Container[T] = trait { … }` is a trait for each `T`. The header of a type gives the arguments: `Stack[T]: Container[T] = { … }`, `Ages: Container[i64] = { … }`. A bound names them too: `f[C: Container[str]](c: C)`.

**Types and constants that a trait asks for.** `Item: type` in a trait is a type that every conforming type chooses, `LIMIT: i64` a constant whose value it gives. `Item: type + Ord` asks the chosen type for traits, `Item: type = i64` and `LIMIT: i64 = 100` are what a type has that says nothing.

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

main() {
    names = Names{items: ["Amina", "Omar"]}
    print(last(names, "nobody"))            // Omar
    print(names.room())                     // 98
    print(Stack[i64]{items: [1]}.room())    // 7
    print(Stack[i64].LIMIT)                 // 8
    first: Names.Item = names.at(0)
    print(first)                            // Amina
}
```

- A type writes `Item: type = str` and `LIMIT = 8` among its members, in any order. A missing one without a default is `E0203`, and so are a type that lacks a bound and a constant of another type (`E0201`). Both also work without a trait: `Clock = { TICKS = 60, now: i64 }` has `Clock.TICKS`. They have no visibility of their own and are not fields: a value does not store them, and they do not appear in its text or its JSON. None of them may have the name of a field, method, case or type parameter of the type (`E0203`).
- The types of one type may use each other: with `Item: type = str`, `Many: type = [Item]` is `[str]`. One that stands for itself is `E0203`.
- Outside of the type, the name of the type stands before the dot: `Names.Item`, `Stack[i64].Item`, `Stack[i64].LIMIT`, and `C.Item`, `C.LIMIT` for a type parameter `C`. If the type is a struct, its values can be made that way too, `Names.Entry{…}`; if it is a sum, so can its cases, also in the arm of a `when`: `Paint.Kind.Grey(3)`, `Paint.Kind.Grey { depth } => …`. Chains are allowed: `C.Keys.Item`. Inside of the trait or type, `Item` alone is enough, and `self.LIMIT` or `Stack.LIMIT` is the constant. `Container.LIMIT` is `E0203`: every conforming type has its own.
- A constant is computed while compiling, like `#name = …` (§3.9), and may use functions of its module. It may be a function, called as `Paint.double(4)`, or a duration such as `200.ms`. Its value never changes: assigning to it, or lending it with `@`, is `E0301`. So is changing a part of a `#name`, as in `NAMES[0] = "a"` or `NAMES[0], n = "a", 1`. A copy may change: `own = Stack[i64].LIMIT`.
- In a generic function, `C.Item` is a type about which only the bounds in the trait are known: `last(a, b) + 1` is an error unless the trait says `Item: type + Add`. A method without `self` is called on the type: `C.zero()`.
- `Item` counts as the last type of the trait where the trait stands for a value: `show(c: Container[str])` takes any container of texts, and `Container` alone there is `E0203`, since the type of `c.at(0)` would not be known. A bound may say it as well, and then `C.Item` is that type: `f[C: Container[str]](c: C) : str => c.at(0)`.

**Extensions.** `Type: Trait = extend { … }` gives a type that is declared elsewhere, in this file or another, a trait. The body has the methods, types and constants that the trait asks for, and further methods.

```super
User = { name: str }

Loud = trait {
    shout(self) : str
    twice(self) : str => "{self.shout()} {self.shout()}"
}

User: Loud = extend {
    shout(self) : str => self.name + "!"
}

main() {
    print(User{name: "Amina"}.twice())      // Amina! Amina!
}
```

- Structs and sum types can be extended, also those with type parameters, which get names of their own there: `Box[U]: Loud = extend { … }`. Built-in types and types with a condition cannot (`E0203`). An extension adds no fields and no cases, and it has no `+`.
- It is there in the whole program as soon as its file is a part of the program, wherever a value of the type goes. A type has each trait once, so two files that give a type the same trait are `E0203`, and so are two methods of the same name.
- The methods see what the file of the extension sees. Of the type they may use what is public, and private members only in the file of the type. A type that the extension gives, `Item: type = Row`, has that short name in the braces of the extension only; everywhere else it is `User.Item`, and an own `Item` of the file that declares `User` keeps its meaning.

**Private methods and traits.** A trait may ask for a method with `-`, as in `-turn(self) : i64`. It is there for the file of the trait, which calls it on any type behind the trait; elsewhere `m.turn()` is `E0104`. The other way round, a type may write `-` before a method that the trait asks for without it: `car.go()` is then for the file of the type, and through the trait the method can be called everywhere.

A parameter or field may have a trait as its type: `show(w: Widget)` takes a value of any type that declares `Widget`, and `w` then has the methods of the trait and nothing else (`E0101`). If the argument's type does not declare the trait, that is `E0201`.

There is no vtable and no separate `impl` block. A call stays a direct call to the method written on the type when that type declares the trait. Otherwise a language trait uses the builtin witness. `Display` renders arrays as `[a, b]`, maps and anonymous records as `{k: v}` with sorted keys, and named structs as `Name{k: v}`. `Eq`, `Ord`, `Hash`, `Add`, and the other core traits follow the same split. The VM and the C23 backend implement one algorithm. A method whose signature matches a language trait, but whose type does not declare it, is `E0204`. A definition of `Display`, `Eq`, or any other name in that table that drifts from `std.core.traits` is also `E0204`. Missing or mismatched methods on a trait the type did declare stay `E0203`.

**What a type declares holds wherever its values are.** The table lists what each language trait stands behind. The method also decides when the value is part of a list, map, struct, enum or optional, when its type is only known at run time (`_`), and in what the library does with it. If `User` declares `Eq` by `id`, `[a] == [b]`, `users.contains(a)` and `assert_eq` compare users by `id`; if it declares `Ord`, `users.sort()` and `users.max()` use it.

| Trait | Used by |
|---|---|
| `Display`, or else `ToString` | `"{x}"`, `print(x)`, text `+ x`, the keys of `group_by` |
| `Debug` | `x.debug()`, failed assertions, and a value inside another one in a text; without it, `Display`, then the fields |
| `Eq` | `==`, `!=`, `assert_eq`, a value in a `when` arm, `contains`, `index_of`. Values of two different types are never equal |
| `Ord` | `<`, `<=`, `>`, `>=`, `sort`, `min`, `max`. Lists compare element by element. A negative `cmp` means "before" |
| `Hash` | `x.hash()`, also of a list or struct with such a value inside |
| `Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg` | `+ - * / %` and unary `-`; the left operand decides. `sum` uses `Add`, `product` uses `Mul` (§3.7) |
| `Not` | `!x`, where the type of `x` is known. The result has the type that `not` declares |
| `Index` | `x[key]`, reading |
| `Iter` | `for n in x` and the pipeline methods (`x.map(…)`, `x.sum()`), where the type of `x` is known: `next` is called until it gives `none`. The loop works on a copy, so `x` itself stays as it was; `for @` is `E0301` |
| `Error` | `fail x` and `panic x`: the text is `x.message()` |
| `Drop` | the end of a value: `drop` runs when its last holder goes away (below) |

`Clone`, `Copy`, `Default`, `From`, `Into`, `AsRef` and `Borrow` name a method and check its signature; they are called by name.

A widget tree adopts a custom value by calling `paint` and mounting the display list with `custom`. `std.gui.widgets` defines `Widget` (`paint`, `hit`, `measure`) and the controls that declare it. `std.game.fx` sprites declare the same trait. Import the module that defines the trait; `use std.gui` also sees `Widget` because `std.gui` imports `std.gui.widgets`. The language traits are ambient: `: Display` is valid without importing `std.core.traits`. A file that writes one down for itself, private or not, means the same trait.

```super
+Widget = trait {
    paint(self) : str
    hit(self, x: i64, y: i64) : bool
    measure(self, max_w: i64) : i64
}

+Badge: Widget = {
    label: str = ""
    w: i64 = 72
    paint(self) : str  => "text 0 0 230 230 236 |{self.label}\n"
    hit(self, x: i64, y: i64) : bool  => x >= 0 && y >= 0 && self.w > 0
    measure(self, max_w: i64) : i64 {
        w = self.w
        if max_w < w { return max_w }
        w
    }
}

test "a badge" {
    badge = Badge{label: "new"}
    assert_eq(badge.measure(50), 50)
    assert_eq(badge.hit(3, 4), true)
}
```

#### Destructors: `Drop`

A struct or sum type that declares `Drop` says in `drop(@self)` what happens at the end of a value: a file is closed, a secret is overwritten. Nobody has to call it.

```super
+Door: Drop = {
    name: str
    drop(@self) { print("{self.name} closed") }
}

main() {
    _front = Door{name: "front"}
    _back = Door{name: "back"}
    print("inside")     // inside, back closed, front closed
}
```

`drop` runs exactly once for every value that a literal or a constructor makes, at the moment its last holder goes away. Assigning, passing, capturing and storing a value shares it. A copy that is changed later still stands for the same thing: `t = s` followed by `t.name = "x"` is one door with two names, and `drop` gets the content that the last holder had.

Holders go away at fixed points, the same in the VM and in native code:

- A local at the end of its block, in reverse order of declaration, after the value of the block has been computed. `return`, `break`, `continue` and `fail` end the blocks they leave.
- What a variable, field or element held before, right after the new value is stored.
- A result that nobody uses, at the end of its statement, and the result of `main` when it returns; `_ = f()` is such a statement, while `_x = f()` is a local. A value that only an expression uses goes away as soon as the operation that used it is done.
- A parameter when the function returns. What a call replaces through an `@` parameter is dropped at the latest when that call returns.
- A captured value with the function value, a sent one with the channel, and the values of a task when it ends, also when it fails. A `for` loop holds the list it runs over until it ends.

`drop` of a value runs before its fields go away. Those follow in the order in which they are declared, the elements of a list in their order, the entries of a map by key. Inside a `drop` method the same rules hold as in any other: its locals go at the end of their block, and a field that it replaces goes right after the new value is stored.

`@x.drop()` runs it now, and it does not run again, also not for copies of `x`.

`drop` does not run:

- for `state` and other module-level values when the program ends;
- after a panic, which ends the program. The exception is a panic that ends only a task: the values of the task are dropped, and then its failure is reported. A panic in a handler of `App.serve` ends the server, except in a `takeover` handler, which is a task;
- for values that were not made by a literal in Super code, such as those a host function decodes.

A program in which no type with `Drop` is used pays nothing for it: its code is the same as without the trait. In a program that does, native servers use counted memory in place of the arenas (§5.2), and programs with tasks run on the VM of the runtime library.

The standard library closes what it opens in this way: `IoFile`, `TcpStream`, `TcpListener`, `UdpSocket`, `TlsStream`, `TlsListener`, the client end of `WsConn`, the idle connections of an HTTP `Client`, `Sqlite`, `Pg`, `Mysql`, `Redis`, `RedisSub`, `IoUring`, `Epoll`, `RingReader`, `RingWriter` and `Term`. `close` still closes at once, and the end of the value does nothing after it. A number taken out of such a value, such as `stream.fd`, does not keep it open.

### 3.3 Functions and calls

```ebnf
function-def    = identifier, [ type-params ], "(", [ parameter-list ], ")",
                  [ ":", type-expr ], function-body ;
parameter-list  = parameter, { ",", parameter } ;
parameter       = [ "#" ], [ "@" ], identifier,
                  [ ":", type-expr ] ;
function-body   = "=>", expression | block ;

call            = postfix-expr, "(", [ argument-list ], ")" ;
argument-list   = argument, { ",", argument } ;
argument        = expression | "." ;
field-access    = postfix-expr, ".", identifier ;
ufcs-call       = postfix-expr, ".", identifier,
                  "(", [ argument-list ], ")" ;
```

`=>` gives a function whose body is one expression, `{ … }` one with statements, whose last expression is the result. A function has at most 254 parameters. An omitted parameter type is inferred and monomorphized. A `#` parameter is a compile-time parameter. `@` marks a mutable, non-escaping parameter.

**Functions with type parameters.** `largest[T: Ord](a: T, b: T) : T` has one type `T` in all three places. A call finds it from its arguments, `largest(3, 9)`; if they disagree, that is E0201. In the body `T` has what its bounds give, as in a type (§3.2). A function that names a type such as `Stack[T]` with its own `T` is called in the same way: `T` comes from the arguments, and where they do not say it, from the type that the place of the result declares. Whole numbers beside floats are floats, and a record whose fields are of one type counts as a map. A function with type parameters may share its name with others, with and without parameters; one without, whose parameters fit exactly, comes first. A parameter or local variable of that name hides them all. If neither does, or if an argument has an unknown type, the call is E0203. Write the types then: `empty[str]()`.

```super
largest[T: Ord](items: [T]) : T? {
    if len(items) == 0 { return none }
    best = items[0]
    for items { if it > best { best = it } }
    best
}

Stack[T] = { items: [T] = [] }

filled[T](items: [T]) : Stack[T] => .{items}
top[T](of: Stack[T]) : T? => of.items.last()
empty[T]() : Stack[T] => .{}

main() {
    names = filled(["Amina", "Noor"])       // a Stack[str]
    print(top(names) or "nobody")           // Noor
    print(largest([3, 9, 4]) or 0)          // 9
    ages: Stack[i64] = empty()
    print("{ages} {empty[str]()}")          // Stack[i64]{items: []} Stack[str]{items: []}
}
```

Uniform Function Call Syntax rewrites `receiver.method(args…)` to the applicable method or free function with `receiver` as the first argument. The receiver form and the nested-call form are **first-class and equivalent**: `recv.f(a, b)` ≡ `f(recv, a, b)`, for a receiver of any type (numeric, `str`, array, struct, optional, …). UFCS is left-associative and chainable: in `a.f().g(x).h()` each stage's result is the next stage's receiver, so the chain denotes `h(g(f(a), x))`.

Resolution of `recv.f(args)`: (1) if `recv` is a struct, a method `f` declared on that struct; (2) a free function `f` of arity `1 + len(args)` whose first parameter accepts `recv` (an exactly matching parameter type is preferred over an inferred `_` parameter); a method of another type never runs on `recv`, and if the type of `recv` is `_`, the value selects at run time, and there too a method of its own comes before a function `f`; (3) a language builtin (`print`, `println`, `assert_eq`, `abs`). The chain's static type is the declared return type of each resolved function, or `_` where the value may select one with another. `keep`, `map`, `sum`, `group_by` and channel verbs are lowered by the compiler and are not resolved as free functions.

#### Method families (`FuncFamily`) and trait-constrained parameters

Multiple top-level (and `+`-exported) functions may share an identifier when their parameter lists differ in arity, concrete types, `#` compile-time parameters, trait constraints, or `@` mutability. UFCS resolves against the unified `FuncFamily` in scope. A parameter written `x: TraitName` (where `TraitName` names a `trait`) is a statically monomorphized generic constrained to types declaring `: TraitName` (`E0203` on missing conformance).

Specificity ranking per parameter position: **Concrete** (4) > **narrowed sum variant** (3) > **trait constraint** (2) > **unconstrained `_`** (1). Candidate $A$ dominates $B$ iff every rank of $A$ is ≥ the corresponding rank of $B$ and at least one is strictly greater. Residual ties emit `E0205` (ambiguous dispatch) at the call site; identical canonical signatures in one module emit `E0206` (duplicate overload).

`#symmetric` on a 2-parameter function with distinct parameter types or `@` flags synthesizes the swapped mirror `f(b, a) => f(a, b)` with matching visibility. Invalid `#symmetric` (arity ≠ 2 or identical types/mutability) is `E0501`. C23 AOT mangles specialized family members as `mod__fn__T1__T2` (param tags) while preserving `restrict` on `@` parameters.

```super
use std.core.str
use std.math.core.{floor, sqrt, to_int}

main() {
    print(49.0.sqrt().floor().to_int())     // 7
    print(to_int(floor(sqrt(49.0))))        // 7
    print("Hi".byte_len())                  // 2
    print([3, 1, 2].sorted().len())         // 3
}
```

`@receiver.method(…)` lets the method change the receiver (§4.5). In a longer chain each call may change what it is called on: `@jobs.take().name` changes `jobs`, and `@a.f().g()` lets `f` change `a` and `g` change the result of `f`. A lone `.` argument requests call punning: each remaining argument is what the name of its parameter means at the call: a variable, or else a value of the file. If there is neither, that is E0101. Where several functions have the name and their parameters are called differently, it is E0201.

```super
User = {
    balance: f64

    discount(@self, percent: f64) : f64 {
        self.balance -= self.balance * (percent / 100.0)
        self.balance
    }
}

add_tax(amount: f64) => amount * 1.5
wave(kind: str, count: i64, speed: f64) => "{count} {kind} at {speed}"

main() {
    u = User{balance: 200.0}
    print(@u.discount(10.0).add_tax())      // 270
    print(u.balance)                        // 180

    count, speed = 3, 1.5
    print(wave("bats", .))                  // 3 bats at 1.5
}
```

#### Function values

`|x| { … }` and `|x| => x + 1` are function values, `|| { … }` one without parameters, and so is the name of a function. Calling one looks like any other call; a local that holds a function hides functions and methods of the same name.

A function value captures the locals it mentions by copy, when it is created. It can outlive the function that made it. It reaches module `state`, `shared` cells and channels, which are not copied. A task reaches `shared` cells and channels, but gets a copy of the module's values, `state` included (§3.10). Because a change to a captured copy would be lost, assigning to a captured local, or calling an `@` method on it, is E0306. Tasks follow the same rule for assignments; an `@` call on a captured value is allowed there, since a task may be handed a value to work on.

```super
counter() : i64 {
    total = 0
    for [1, 2, 3] { total += it }          // a loop body is not a function value
    total
}

main() {
    hits = shared 0
    count = |n| { @hits += n }             // a shared cell is reached
    count(2)
    count(3)
    print("{counter()} {hits.load()}")     // 6 5
}
```

#### Output builtins

`print(x)` and `println(x)` are always in scope. Both write the display form of `x` followed by a single newline; `println` is the explicit name and is an alias of `print`. With no argument either writes a bare newline. Both are usable in receiver form (`x.println()`). A user-defined free function `println` takes precedence over the builtin. Output without a trailing newline, stderr, and binary-safe writes are provided by `std.io.stdio`.

### 3.4 Statements and control flow

```ebnf
block           = "{", { statement }, "}" ;
statement       = { meta-attribute },
                  ( binding | destructure | expression
                  | return-stmt | fail-stmt | panic-stmt | ensure-stmt
                  | when-stmt | select-stmt | loop-stmt
                  | scope-stmt | comptime-stmt | multi-assign ),
                  [ guard ] ;

return-stmt     = "return", [ expression ] ;
fail-stmt       = "fail", expression ;
panic-stmt      = "panic", [ expression ] ;
guard           = "if", expression ;
ensure-stmt     = "ensure", expression, "else", block ;

loop-stmt       = for-stmt | par-stmt
                | "while", expression, block
                | "loop", block | "break" | "continue" ;

for-stmt        = "for", [ "parallel" ], [ "@" ],
                  ( ecs-binders, "in", expression
                  | [ binder, "in" ], expression ), block ;
par-stmt        = "par", [ "@" ], [ binder, "in" ], expression,
                  block ;
binder          = identifier, [ ":", identifier ] ;
ecs-binders     = "(", binder, ")", { ",", [ "@" ], "(", binder, ")" } ;

scope-stmt      = "scope", block ;
destructure     = "{", destruct-field, { ",", destruct-field }, "}",
                  "=", expression ;
destruct-field  = identifier, [ ":", identifier ] ;
multi-assign    = assign-target, { ",", assign-target }, "=",
                  expression, { ",", expression } ;
assign-target   = identifier | postfix-expr ;
```

`{id, name: label} = user` takes fields out of a value: `id` gets `user.id`, `label` gets `user.name`. Like `a, b = …`, it changes a variable or state of that name if there is one, whose type has to fit (E0201), and makes a new variable otherwise.

`for` installs implicit `it` and `index`. `it` is the current element or range value; `index` is the zero-based iteration index. `for @array` permits in-place element mutation; the parts of a text, a map or a struct cannot be changed that way (E0301, or an error when the program runs if the type is not known). A body may assign to `index`, which changes nothing but the variable of that round. A loop over a map gives its keys in alphabetical order. `par` is the preferred parallel form; `for parallel` remains accepted.

`break` and `continue` belong to the innermost loop around them in the same function; the body of a function value inside a loop is not part of that loop. Elsewhere they are E0001.

Multi-assignment evaluates every right-hand side before any left-hand store. A bare unknown identifier on the left introduces a local. At module scope, a multi-binding declares several bindings in one line; each name may carry its own `+` export (unprefixed names stay private), and optional `: T` annotations are allowed per target. Each value may end with an `or` of its own (§3.8). Postfix guards are allowed on `break`, `continue`, `return`, `fail`, assignment, and binding forms:

```super
+tasks, +next_id, owner = [], 1, "Ahmad"

port_of(name: str) : i64? => name == "http" ? 80 : none

free_seats(blocked: [bool]) : i64 {
    return 0 if len(blocked) == 0
    free = 0
    for blocked {
        continue if it
        free += 1
    }
    free
}

main() {
    a, b = 1, 2
    a, b = b, a
    print("{a} {b} {owner}")                            // 2 1 Ahmad
    web, other = port_of("http") or 0, port_of("gopher") or 70
    print("{web} {other}")                              // 80 70
    print(free_seats([true, false, false]))             // 2
}
```

### 3.5 `when`, conditionals, and matching

```ebnf
when-stmt       = "when", [ when-subject ], "{", { when-arm }, "}" ;
select-stmt     = "select", "{", { when-arm }, "}" ;
when-subject    = expression
                | "(", expression, ",", expression, { ",", expression }, ")" ;
when-arm        = ("else" | "_" | "after", expression
                | "(", when-pat, ",", when-pat, { ",", when-pat }, ")"
                | when-alts),
                  "=>", ( expression | exit-stmt ) ;
when-alts       = expression, { "|", expression } ;
exit-stmt       = "return", [ expression ] | "fail", expression | "break" | "continue"
                | "panic", [ expression ] ;
when-pat        = "_" | expression | variant-bind ;
when-expr       = when-stmt | select-stmt ;
if-expr         = "if", expression, block, [ "else", block ] ;
ternary-expr    = expression, "?", expression, ":", expression ;
```

Braces after `=>` or in another place for a value hold a block, unless they read as a map or a record: `{name: …}`, `{"key": …}`, `{[key]: …}`, `{a, b}`, `{a}` or `{}`. `{port: u16 = 8080 …` begins a block.

With a subject, `when subject` binds the subject to implicit `it` in arm expressions. Arms are considered in source order; `else` is the fallback, and `_` is another way to write it. What stands before `=>` is read like this:

- `Shape.Square` takes every value of that case, and `Shape.Square { side }` also names its parts. `Shape.Square(4)` is a value: it takes only those that are equal to it, so it does not count as covering the case.
- A name, a literal, and an expression whose type is not `bool` are values that the subject is compared with. A variable of type `bool` is one too: `when a { b => … }` runs if both are the same.
- The name of a struct or sum, `Circle`, takes the values of that type, and the name of a trait those of every type that declares it. That is for subjects whose type is a trait or `_`. The language's own traits, such as `Ord`, and types with a condition cannot be asked for in this way.
- A range, `10..20`, takes the numbers in it, without the last one.
- Anything else of type `bool`, such as `it > 3` or `ready()`, is a condition.
- `|` separates alternatives, of which one is enough: `0 | 1 => …`, `Shape.Empty | Shape.Dot => …`, `(Up, Down) | (Down, Up) => …`. Each may name parts of the subject if all name the same ones with the same types: `Shape.Circle { r } | Shape.Ball { r } => r`. In parentheses of its own, `(a | b) => …`, it is the operator on numbers.

The parts of `(P1, P2)` follow the same rules, `(_, n > 5)` included. Several subjects have no `it`: an outer one keeps its meaning. The names that one part introduces can be used in the next: `(Shape.Square { side }, side == n)`.

 An arm may also leave: `0 => return`, `1 => continue`, `else => fail "unknown"`. Channel / structured-concurrency multiplexing uses **`select { … }`** (A3) and may contain channel/receive expressions and timeout arms: `after 5.ms`, or `after n` with `n` in milliseconds, where a value below zero counts as zero. A receive arm also runs once the channel is closed and empty; what it receives is then absent, so `text or ""` tells the two apart. Subject-less `when { … }` remains accepted as a legacy alias for `select` and lowers to the same AST.

Multi-subject `when (e1, e2, …)` (arity ≥ 2) pairs with tuple arms `(P1, P2, …) => expr`:

- Where a subject is typed `_` or as a trait, an `else` arm is required (`E0201`).
- Where all subjects are sums, the arms have to cover every combination of their cases unless there is an `else` (`E0202`, which names those that are missing). Among subjects of other types, only `_` covers all values.
- The first arm that fits runs. Two arms of types, traits and cases that both take some values, while neither is the narrower one, are `E0205`, as `(Circle, _)` and `(_, Square)` are, unless an arm above them takes `(Circle, Square)`. Values and conditions are simply tried in order.

```super
medal(score: i64) : str {
    when score {
        it >= 1000 => "gold"
        it >= 100 => "silver"
        else => "bronze"
    }
}

main() {
    print(medal(250))                       // silver

    events = chan[str](2)
    events.send("click")
    events.close()
    loop {
        select {
            e = events.recv() => { print(e or break) }      // click
            after 16.ms => print("nothing yet")
        }
    }
}
```

Named variants use `Sum.Variant` (unit) or `Sum.Variant(args…)` (payload). Construction, equality, and `when` tag matching are fully supported at compile time and run time. Payload destructuring binders are allowed: `when s { Status.Paid { amount } => … }` / `{ amount: a }`, also for several values: `when (a, b) { (Status.Paid { amount }, Status.Pending) => … }`. Methods may be declared in the sum body after variants (same UFCS rules as structs); a `when` or `select` is an expression with the value of the arm that runs (`size = when n { … }`), so as a method’s last expression it gives the result. A `when` on a sum subject that omits variants and has no `else` is an error. Unit variants are tiny tagged values and coerce to their declaration-order `i64` discriminant when passed to integer parameters or compared with integers (HTTP `Mw` / route `Handler` ids). Stdlib middleware is the `Mw` sum (`Mw.Logger`, `Mw.Bearer(token)`, …) with default `before` / `after` methods; apps override by `App.replace` / `App.remove` (slot replace, no callbacks).

### 3.6 Expressions and collections

```ebnf
expression      = assignment-expr ;
assignment-expr = conditional-expr,
                  [ assign-op, assignment-expr ] ;
assign-op       = "=" | "+=" | "-=" | "*=" | "/=" | "%="
                | "&=" | "|=" | "^=" | "<<=" | ">>=" | ">>>=" ;

conditional-expr = logical-expr,
                   [ "?", expression, ":", conditional-expr ] ;
logical-expr    = range-expr, { ("&&" | "||"), range-expr } ;
range-expr      = binary-expr, [ "..", binary-expr ] ;
binary-expr     = unary-expr, { binary-op, unary-expr } ;
binary-op       = "+" | "-" | "*" | "/" | "%"
                | "==" | "!=" | "<" | "<=" | ">" | ">="
                | "&" | "|" | "^" | "<<" | ">>" | ">>>" ;

unary-expr      = [ "-" | "!" | "~" | "@" | "await" | "spawn" | "shared" ],
                  postfix-expr ;
postfix-expr    = primary-expr,
                  { call-suffix | field-suffix | index-suffix | slice-suffix } ;
call-suffix     = "(", [ argument-list ], ")" ;
field-suffix    = ".", identifier ;
index-suffix    = "[", expression, "]" ;
slice-suffix    = "[", expression, "..", expression, "]" ;

primary-expr    = identifier | integer | float | boolean | string | "none"
                | array | map-or-record | struct-literal | inferred-struct
                | if-expr | when-expr | lambda | channel-expr | embed-expr
                | quote-expr | splice-expr | comptime-expr
                | "(", expression, ")" | block ;

array           = "[", [ expression,
                  ( ";", expression | { ",", expression } ) ], "]" ;
map-or-record   = "{", [ brace-entry, { ",", brace-entry } ], "}" ;
brace-entry     = identifier, [ ":", expression ]
                | string, ":", expression
                | "[", expression, "]", ":", expression ;
struct-literal  = module-path, [ "." ], "{",
                  [ record-field, { ",", record-field } ], "}" ;
inferred-struct = ".", "{", [ record-field, { ",", record-field } ], "}" ;
record-field    = identifier, [ ":", expression ] ;

lambda          = ( "||" | "|", [ parameter-list ], "|" ),
                  ( block | "=>", expression ) ;

channel-expr    = "chan", "[", type-expr, "]",
                  [ "(", expression, ")" ] ;
embed-expr      = "embed", string ;
```

`[value; n]` is an array of `n` times `value`; `n` may be any integer expression. Arrays are contiguous and indexed from zero. A brace with quoted or dynamic keys is a map. A brace with identifier fields is an anonymous record. Punning `{host, port}` means `{host: host, port: port}`.

Named `Type{…}` and `Type.{…}` forms construct that type. `.{…}` requires an expected struct type from a return type, parameter, typed binding, or other context.

### 3.7 Collections and pipelines

Arrays and maps have methods that need no import:

| | Methods |
|---|---|
| Arrays | `is_empty first last contains index_of binary_search find position count min_by max_by join take skip take_while skip_while partition sorted sorted_by reversed unique zip chunks windows flat flat_map`, and with `@`: `push pop extend insert remove truncate clear swap reverse sort sort_by` |
| Maps | `keys values has is_empty`, and `@m.remove(key)` |

`index_of` gives `-1` for a value that is not there; so do `position` and `binary_search` (for sorted arrays). `first`, `last`, `find`, `min_by`, `max_by` and `pop` give an optional. `partition` gives `{yes, no}`. The methods other than the ones with `@` leave the array alone, and they work on ranges too. `find`, `position`, `count`, `min_by`, `max_by`, `take_while`, `skip_while`, `partition` and `flat_map` take a function of one element. `sort_by` takes a function that answers whether its first argument comes before the second. A function of the program with the same name comes first.

Where a function with one parameter is expected, an expression that names `it` stands for that function: `xs.count(it > 3)` is `xs.count(|it| => it > 3)`. This holds for the methods above and for every parameter declared `Fn[A, B]`, also of your own functions. In a loop, where `it` has a value already, a plain value such as `it`, `it.test` or `pick(it)` is passed to a function of your own as it is.

Pipelines work on arrays, ranges, and types that declare `Iter`: `map`, `keep`, `reduce`, `sum`, `product`, `min`, `max`, `mean`, `any`, `all`, `group_by`. The argument is an expression over `it` (and `index`), or a function: an argument that does not name `it` or `index` and whose value is a function is called with the element, as in `xs.map(double)`, `xs.map(adder(5))` and `xs.keep(rule.test)`.

```super
main() {
    values, weights = [3, -1, 2], [1, 1, 10]
    print(values.sum())                                         // 4
    print(values.keep(it > 0).map(it * it).sum())               // 13
    print((0..3).map(weights[it] * values[it]).sum())           // 22

    words = ["tea", "sugar"]
    print(words.reduce(0, len(it) > acc ? len(it) : acc))       // 5
    print(words.map("{index}: {it}"))                           // ["0: tea", "1: sugar"]
}
```

The steps before a reduction run in the order in which they are written, one element at a time, and create no arrays in between. `any` and `all` stop at the first element that decides. `index` counts the elements that reach its own step. `xs.reduce(start, expression)` folds with `acc` for the value so far. `keep(it != none)` gives values that are no longer optional.

The sum of no numbers is 0, and their product 1. Values of a type of your own are added with its `add` and multiplied with its `mul` (§3.2). There is no zero of such a type, so the result is a `T?`, and `none` for an empty list:

```super
Money: Add = {
    cents: i64
    add(self, other: Money) : Money => .{cents: self.cents + other.cents}
}

main() {
    prices = [Money{cents: 250}, Money{cents: 199}]
    total = prices.sum() or Money{cents: 0}
    print(total.cents)                      // 449
    print(prices.keep(it.cents > 300).sum())    // none
}
```

`par_sum`, `par_product`, `par_min`, `par_max` and `par_mean` are the reductions of the same names, which native code may split over threads when the steps only compute. For floats, the order of additions then differs. `std.core.reduce` has reducers with a type of their own, which `reduce_with(xs, seed)` runs. Functions of one number (`exp`, `sqrt`, …) are in `std.math.core`, and `median` and `quantile` in `std.math.stats`.

### 3.8 Optionals and value errors

```ebnf
or-expr         = expression, "or",
                  ( expression | exit | "err", block ) ;
exit            = "return", [ expression ] | "fail", expression
                | "panic", [ expression ] | "break" | "continue" ;
optional-type   = type-expr, "?" ;
error-type      = type-expr, "!" ;
```

`T?` contains either a `T` or `none`. `T!` contains either `T` or an error value. Both must be discharged with `or`, propagated through a compatible return, or otherwise handled by a recognized control-flow form. In `left or fallback`, fallback is evaluated only if `left` has no value. The fallback may also leave: `user = find_user(id) or return none`, `line = lines.next() or break`. In `left or err { … }`, implicit `err` is bound to the error payload inside the block. Only an error leads there: `or err` after a `T?` is an error (E0202), since its block could never run. After a `T?!` it handles the error, and the result is a `T?`.

```super
use std.core.str.{to_i64}

User = {
    id: i64
    name: str
}

find_user(id: i64) : User? => id == 1 ? User{id, name: "Amina"} : none

read_port(text: str) : i64! {
    port = to_i64(text) or err { fail "not a port: {text}" }
    ensure port > 0 else { fail "out of range: {port}" }
    port
}

main() {
    user = find_user(2) or .{id: 0, name: "Guest"}
    print(user.name)                        // Guest
    print(read_port("8080") or 3000)        // 8080
    port = read_port("http") or err {
        print(err)                          // not a port: http
        3000
    }
    print(port)                             // 3000
}
```

### 3.9 Keywords, macros, and compile-time metaprogramming

Keywords are the only bare syntax in Super. Every compile-time, user-extensible construct is a `#`-prefixed macro. Everything else is a function or a method. The compiler contains no identifier-name special cases; any construct not in the keyword list is resolved through ordinary name resolution: macro, function, or method.

A `#name` in source is therefore always one of: a pattern macro defined in
Super source, a compiler intrinsic in the `#` namespace, an item attribute, or
a compile-time binding (`#Name = expression`). None of these names is reserved
as a bare identifier, so a value named `routes`, `assert`, or `len` is an
ordinary binding.

#### 3.9.1 Pattern macros

```ebnf
macro-def     = [ "+" ], "#", identifier, "{", { macro-rule }, "}" ;
macro-rule    = "(", pattern, ")", "=>", "{", template, "}" ;
pattern       = { token | fragment | repetition } ;
fragment      = "$", identifier, ":", fragment-kind ;
fragment-kind = "ident" | "path" | "str" | "lit" | "operand" | "term"
              | "expr" | "block" | "closure" | "tt" | "type" ;
repetition    = "$(", pattern, ")", [ separator ], ( "*" | "+" | "?" ) ;
macro-call    = "#", identifier, ( "(", tokens, ")" | "{", tokens, "}" | ε ) ;
```

A module defines a macro with `#name { … }` and exports it with `+#name { … }`.
Exported macros travel with `use`, exactly like exported functions. The macros
in `std.core.macros` are in scope in every module without `use`.

A call `#name(…)`, `#name { … }`, or bare `#name` captures its input as
tokens. Rules are tried in order; the first rule whose pattern consumes the
entire input is expanded. Matching is greedy and does not backtrack. A call
that matches no rule is a compile error listing the accepted forms. Expansion
is recursive up to a depth of 64.

| Fragment | Matches |
|----------|---------|
| `ident` | one identifier |
| `path` | `a.b.c` |
| `str` | one string literal |
| `lit` | one literal (number, string, `true`, `false`, `none`) |
| `operand` | a path or a literal other than `none` |
| `term` | a unary/postfix expression without binary operators |
| `expr` | a full expression |
| `block` | `{ … }` |
| `closure` | `{ … }` or a `\|params\| body` lambda |
| `tt` | one token or one balanced `(…)`, `[…]`, `{…}` group |
| `type` | a type expression |

In a template, `$x` substitutes the captured fragment. A multi-token `expr` or
`term` is substituted as one parenthesized unit, so operator precedence of the
call site is preserved. `$( … ) sep* ` repeats once per captured iteration.
Any `$name` that the pattern does not bind is a hygienic local: each expansion
gets a fresh name that cannot collide with caller names or with another
expansion. Every other name means what it means in the file of the macro: a
template uses the functions, types, constants and macros of its own file and of
that file's imports, whatever the file of the call imports or defines. What the
call passes in means what it means there. A name that the file which writes it
does not import is E0102, in templates and macro input as everywhere else.
A name in a template that its file does not know may be a variable of the place
of the call, and the template can read and change it. If its file does know the
name, the template means that definition, also where the caller has a variable
of the same name. A template that assigns to a `state` of its file changes that
state. A variable that a template introduces by a name the caller gave it
(`$name:ident`) is an ordinary variable of the caller.
Tokens copied from the call keep their source spans, and each use of a
fragment has types of its own: `$x` may be a float in one place and a whole
number in another. Tokens written
by the template carry the call-site span, so diagnostics in expanded code point
at the call. An expansion in statement position is spliced into the enclosing
block; in expression position it is a block expression whose value is its last
expression.

#### 3.9.2 Intrinsics

The compiler provides token intrinsics usable in templates and directly in
source: `#stringify(tokens)` (source text of the tokens as a string),
`#concat(lit, …)`, `#location` (`"line:column"` of the outermost call),
`#upper(token)`, `#lower(token)`, `#error([anchor,] message)` (compile error,
expands to nothing), and `#ensure_distinct(message, (key…) …)` (compile error on
the first repeated key group). `#goal_type` reflects the expected type.

#### 3.9.3 Core and library macros

| Macro | Defined in | Expansion |
|-------|------------|-----------|
| `#assert(cond)` / `#assert(cond, msg)` | `std.core.macros` | evaluates `cond` once; on failure prints the call site, the source of `cond`, and operand values, and ends the program or the test |
| `#assert_err(value)` / `#assert_err(value, text)` | `std.core.macros` | checks that `value` is a value error (with exact text) |
| `#todo`, `#unimplemented`, `#unreachable` | `std.core.macros` | `panic` with the standard message or a given one |
| `#dbg(expr)` | `std.core.macros` | prints `expr`, then yields it |
| `#routes { verb "/path" handler … }` | `std.net.http` | `App.new()` followed by one typed `App.<verb>` call per entry |

#### 3.9.4 Attributes and compile-time bindings

```ebnf
meta-attribute  = "#", meta-name, [ "(", meta-args, ")" ]
                | meta-comment ;
meta-name       = "any" | "assert_size" | "cfg" | "delete" | "get" | "head"
                | "ensures" | "inline" | "inspect" | "law" | "memory" | "never_panics"
                | "options" | "patch" | "post" | "proof" | "put" | "requires" | "route"
                | "simd" | "symmetric" | "unroll" | "uses" ;
meta-args       = { identifier | integer | string | "," } ;
meta-comment    = "//#", meta-text | "/*#", meta-text, "#*/" ;

comptime-expr   = "#", identifier
                | comptime-block | comptime-if | comptime-for
                | comptime-call ;
comptime-block  = "#{", { statement }, "}" ;
comptime-if     = "#if", expression, block, [ "else", block ] ;
comptime-for    = "#for", identifier, "in", expression, block ;
comptime-call   = "#", identifier, "(", [ argument-list ], ")" ;
quote-expr      = "'{", { statement }, "}" ;
splice-expr     = "${", expression, "}" ;
```

An attribute is a `#name` from this list written on the line before an item or
loop. One that is unknown, or stands where it has no meaning, is E0001.

`#NAME = expression` is computed while the program is compiled, and `#NAME` reads it. Such constants may stand in any order, use one another, and use module bindings that are plain values. Durations are computed too: `#LIMIT = WAIT * 3`. The file of `#PAGE = embed "page.html"` is read when the program is built, so `PAGE` can be used in the program, and computing another constant from it is E0501. `+#NAME` exports one, which a macro Pod does for its importers.

Compile-time code is ordinary Super: functions, loops, structs, sums, maps, ranges, text and errors behave as they do at run time, and so do the operators, `==`, order, text and loops that a type declares for itself (§3.2). `#name(args)` calls a function while compiling, and `#{ … }` computes a block. Library functions work there too, if they are written in Super alone or need the host only for numbers, text, lists and maps. What depends on the running program is E0501: `state`, tasks, printing, and the other host functions, such as those for files, time, hashes and JSON. So is code that takes more than 20 million steps or 1000 nested calls, or that needs more stack than there is, as deep brackets in a recursive function do. Making or copying a large value takes steps by its size. All `#for` rounds and quotes of a program together may make about a million expressions, and quoted code may lead to other quoted code 200 times.

A value has the type there that the checker gives it in the running program, once `#if`, `#for`, `${…}` and `value.(#name)` in the function are replaced: a whole number in the place of a `f64` becomes one, a condition (§3.2) is tested on every way into a value, and a call means the same one of several functions with a name. Three things that a running program can do are E0501 as well, because the result would depend on more than the code: making a value of a type with a `drop` in a function, the text or hash of a function, and comparing two closures.

```super
fib(n: i64) : i64 {
    if n < 2 { return n }
    fib(n - 1) + fib(n - 2)
}

#FIB = fib(20)

Point = {
    x: f64
    y: f64
}

describe(p: Point) : str {
    out = ""
    #for f in Point.fields { out += "{#f}={p.(#f)};" }
    out
}

main() {
    print(#FIB)                             // 6765
    print(describe(Point{x: 1.0, y: 2.5}))  // x=1;y=2.5;
}
```

- `#for x in list { … }` as a statement writes its body once for each element; as an expression it gives an array. `#if` keeps one branch, and the other one only has to parse. Names made in the blocks of a top-level `#if` end with it; `limit = #if DEBUG { 5 } else { 50 }` gives the module a value.
- A type answers questions about itself: `T.name`, `T.fields`, `T.field_types`, `T.variants`, and `T.size` and `T.align` for its C layout. `value.(#name)` is the field with that name.
- `'{ … }` quotes code, one expression or several statements, and `${code}` puts it into the program. Variables of quoted code are its own and never clash with those around it. A name that it does not know is an error. A function that takes and returns quoted code is a compile-time function without further marks:

```super
power(base: _, n: i64) {
    if n == 0 { return '{ 1 } }
    rest = power(base, n - 1)
    '{ ${base} * ${rest} }
}

cube(x: i64) : i64 => #power('{ x }, 3)     // x * x * x * 1

main() {
    print(cube(3))                          // 27
}
```

- `#goal_type` is the declared type of the place where it stands, as text.
- A parameter `#n: T` has to be known at compile time. Inside the function, `#n` hides a constant of that name.
- `#unroll(N)` before a loop repeats its body `N` times per round, with the same results. `#simd` demands that the rounds of a loop can run side by side; if they cannot, it is E0501.
- `#assert_size(T, n)` at the top level, of an imported file too, fails the compilation if `T` has another size, and `#inspect(name)` prints the layout of a type or the value of a constant.

`#law("description") name(params) { … }` declares a human-locked behavioral invariant. `#proof(law_ident) name(params) { … }` attaches an AI-authored lemma or witness. Prefer Bend-style file separation: `*.law.sr` for locked laws and `*.proof.sr` for proofs (auto-discovered beside modules and under `laws/` / `src/`). A module may have more than one: `ledger.law.sr` and `ledger.topic.law.sr` both guard `ledger.sr`. Neither form adds reserved keywords; both are `meta-name` attributes. They are never compiled into a program — zero bytes in C23 AOT, JIT, and `.superb` release bytecode (same erasure class as `test` blocks under `release`/`size`/`fast`).

Compile-time evaluation is deterministic with respect to declared source inputs. `embed "path"` records and embeds file bytes; C23 output may represent sufficiently large assets using the C23 `#embed` facility. A path that names no file, or a directory, is E0102.

### 3.10 Tests, routes, state, and structured concurrency

Tests have full access to file-private declarations, private fields and private methods in their defining module, and so have laws and proofs (§3.9):

```super
+User = {
    id: i64
    -balance: f64 = 0.0

    discount(@self, percent: f64) : f64 {
        self.balance -= self.balance * (percent / 100.0)
        self.balance
    }
}

test "a discount changes the balance" {
    user = User{id: 1, balance: 200.0}
    assert_eq(@user.discount(25.0), 150.0)
    assert_eq(user.balance, 150.0)
}
```

`super test PATH` runs the tests of a file or of every file under a directory, reports
each test that fails with its name and place, and ends with status 1 if there was one.
Options choose among the tests: `--filter TEXT` (`-f`) runs those whose name contains the
text, `--failed` those that failed the last time under this path, and `--list` prints the
names and runs none. `--slowest N` shows the N tests that took the longest. `--native`
compiles the tests with the C backend first; there a failure ends the tests of its file.
Asking for a test that does not exist is an error.

A file whose tests all passed is not run again until it, a file that it imports, the
compiler or a `SUPER_…` variable changes; `super test` says `Unchanged` and counts them.
This only goes for tests that use none of the services in §7.2 and start no tasks, as
nothing but their text decides what they do. `--all` runs these as well.

A test with parameters holds for all values of them:

```super
test "a list joined to another is as long as both" (xs: [i64], ys: [i64]) {
    assert_eq(len(xs + ys), len(xs) + len(ys))
}
```

It runs for a hundred values, from simple to large, and `SUPER_CASES=10000` sets another
number. When one fails, `super test` looks for the smallest that still does and prints it.
The values are the same in each run. Parameters may have the types of numbers, `str`,
`bool`, `duration`, lists, maps, optionals, structs, sums and types with a condition.
`return` leaves out values that the test has no use for. A type whose fields have to fit
together says how to make one: `any(@by: Choices) : Span`, a static function that takes
its parts from `by` (`std.diag.cases`).

`#replace(function, |args| …)` at the top of a test puts a closure in the place of a
function or method until the test ends, also for calls from other functions:

```super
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

The closure has the types of the function. Only builds that run tests have any of this,
and every test begins with the functions as they are written.

A type passed as an argument stands for its decoder: `req.json(CreateOrder)` and
`json_decode(CreateOrder, text)` build the value from data, or give an error that
names the place, such as `items[2].price: expected f64, found str`. Fields may be
numbers, `bool`, `str`, structs, sums, `T?`, and lists and maps of all these, also in
types with parameters. Whole numbers are tested against the range of their type, and
values against the condition of theirs (§3.2). A
field without a value takes its default, or `none` if its type is `T?`. Private
fields never come from data.

Routes are declarations, not function calls:

```super
use std.net.http

CreateOrder = {
    user_id: i64
    items: [i64] = []
}

#post("/orders")
handle_orders(req: http.Request) : http.Response! {
    body = req.json(CreateOrder) or err {
        return http.bad_request({error: "{err}"})
    }
    http.ok({accepted: true, user_id: body.user_id})
}

test "orders" {
    res = http.simulate_post("/orders", {user_id: 1, items: [10, 20]})
    assert_eq(res.status, 200)
    assert_eq(http.simulate_post("/orders", {items: []}).status, 400)
}
```

The `#routes` macro exported by `std.net.http` is an optional route-table
builder:

```super
use std.net.http.{App, ok, TestClient, #routes}

build_app() : App {
    #routes {
        get "/health" { ok("up") }
        post "/echo" |req| { ok(req.body) }
    }
}

test "routes" {
    client = TestClient.new(build_app())
    assert_eq(@client.get("/health").status, 200)
    assert_eq(@client.post("/echo", "hello").body, "hello")
}
```

It expands to `App.new()` followed by the corresponding typed `App.get`,
`App.post`, `App.put`, `App.patch`, `App.delete`, `App.head`, `App.options`, or
`App.any` calls; the expansion is the same code as writing those calls by hand.
Duplicate method/path pairs, unknown methods, and handlers that are neither a
block nor a lambda are compile errors raised by the macro. The route table and
handler checks are known at compile time; diagnostics retain the source route
span. A handler has type `Fn[Request, Response]`. Wrong arity, unit, strings,
integers, and every other non-`Response` return are compile errors; values are
never silently discarded.

`#assert(expression)` is a source-capturing macro from `std.core.macros`. It
evaluates each captured operand exactly once and, on failure, reports the
source expression, location, and captured operand values, and ends the program
with status 1. In `super test` it ends that test; the others still run. With
`--native` it ends the tests of that file.
Assertions remain active in tests and release programs. `assert_eq(a, b)` is
reserved for meaningful two-value comparisons. `#assert_err(expression)` checks
that a value error occurred; an optional second string requires the exact error
text.

`scope { … }` is a structured-concurrency region. Every `spawn` created in the region shall complete before scope exit. `spawn expression` returns `Task[T]`; `await` obtains its result. `chan[T](capacity)` creates a bounded channel; omitted capacity defaults to 64. The receiver gets a value of its own. `ch.recv()` is a `T?`: after `ch.close()`, once the values already sent are taken, it gives `none`, at once and every time, in a `select` arm too. `ch.try_send(value)` and `ch.try_recv()` do not wait: the first answers whether there was room, the second gives `none` when nothing is there. Two channels are equal when they are the same channel. `shared value` creates a cell that tasks and function values reach together. A mutable `@` capture may not be used by two sibling spawns.

A task has its own copy of the module's `state`, as it was when the task began. Changing a `state` in a task would therefore be lost, and is E0302: in the body of `spawn`, and in every function that it calls. Send the value through a channel, return it from the task, or keep it in a `shared` cell.

### 3.11 Conditional compilation

`#cfg(predicate)` is an item attribute. The compiler evaluates it before import
resolution, macro expansion, semantic analysis, and code generation. A false
predicate removes the complete annotated item; code in that item cannot create
name-resolution, type, lifetime, or backend diagnostics. Multiple `#cfg`
attributes on one item are combined with logical AND.

```super
#cfg(target_os = "linux")
use std.sys.io_uring.{uring_available}

#cfg(target_os = "linux")
+backend() : str => uring_available() ? "io_uring" : "epoll"

#cfg(not(target_os = "linux"))
+backend() : str => "poll"

#cfg(all(unix, feature = "tls"))
+scheme() => "https"

#cfg(not(all(unix, feature = "tls")))
+scheme() => "http"
```

```ebnf
cfg-attribute = "#", "cfg", "(", cfg-predicate, ")" ;
cfg-predicate = cfg-atom
              | "all", "(", cfg-predicate, { ",", cfg-predicate }, ")"
              | "any", "(", cfg-predicate, { ",", cfg-predicate }, ")"
              | "not", "(", cfg-predicate, ")" ;
cfg-atom      = "unix" | "windows" | "debug_assertions" | "test"
              | cfg-key, "=", string ;
cfg-key       = "target_os" | "target_arch" | "target_env"
              | "target_family" | "feature" ;
```

Canonical `target_os` values include `linux`, `macos`, `freebsd`, `windows`,
and `wasi`; `target_arch` follows target-triple architecture spelling.
`target_env` includes `gnu`, `musl`, and `msvc`. Unknown keys, unknown bare
predicates, malformed combinators, and unbalanced delimiters are compile
errors. `all` and `any` require at least one operand; `not` requires exactly
one. Feature values are exact, case-sensitive names from `Pod.toml`.

Conditional stripping applies independently to primary modules, imported
modules, and `.law.sr` / `.proof.sr` companions. It occurs before macro
expansion, so a removed item cannot execute compile-time code or introduce a
macro-generated item. Laws and proofs may be gated, but an enabled proof still
follows the ordinary law-target and verification rules.

## 4. Static semantics

### 4.1 Name resolution and visibility

Resolution proceeds from the innermost lexical scope outward, then through module declarations and imports. What a block, a loop or a `when` arm declares ends with it: a variable that has the name of a function, type, module or constant hides that one until the end of its block, and not after it: with `for User in list`, `User.show()` calls the method of the element. Assigning to a variable of an enclosing block changes that variable. An unknown name is E0101. An unresolved or invalid import/scope is E0102. An unknown field is E0103. Use of a private field, method, function, constant or type outside its module is E0104. In code that runs while compiling (§3.9) it is E0501. A value whose type is known only at run time (`_`) gives access to no private method of another file either; its private fields are not protected in this way.

The `+` prefix exports a top-level binding, function, struct, sum, or trait. Unprefixed top-level declarations are module-private. Selective imports bind only requested exported names. Importing a module also binds its namespace (`http`, `ecs`, and so on).

`module.name` means what the module itself exports. If it exports no such name, that is E0101, and if the name is private there, E0104. A module passes on the exports of another one with `+use other`: then `module.name` finds them too. A file that exports nothing of its own passes on everything that it imports.

A name is defined once in its place: a second type, module value, field, variant, parameter, or entry of a literal with the same name is E0206. Functions may share a name when their parameters differ (§3.3).

Module values get their value from top to bottom when the program starts. One whose value calls a function that reads a later one is E0101: move the later one before it.

Every module has names of its own. Two modules may use one private name for different things, and so may two modules that export the same name. A name is looked up in this order:

1. locals and parameters;
2. the file's own top-level declarations;
3. names bound by `use m.{a as b}`;
4. what the imported modules export, then what the modules they import export, one level at a time. An import with braces brings the names in the braces and nothing else; `{total as model}` brings `model` and no `total`.

A name that only a module exports which this file does not import in one of these ways is E0102, and the message shows the `use` line that is missing. Macros are found by the same rules, `#name` in the braces being the macro and `name` the function or type; `#LIMIT` in the braces is also a compile-time constant. If a module exports a function and a macro of one name and only the function is imported, `#name` is E0102 too.

Imports and the names that they give (`use m.{a as b}`) are for the file that has them. A `.law.sr` or `.proof.sr` file belongs to the file that it is about: it sees what that file sees, its private names and macros included, and what it imports itself. That file does not see the imports of its laws.

In `value.name(…)` the methods of the value come first (§3.3). Only if it has none is a function `name` called, and that one has to be imported. A type that declares a trait knows the types which the trait asks for, such as `Item`, by their names; constants of the trait are read as `self.LIMIT` or `Type.LIMIT`.

If two modules of one level export the name, the bare name is E0102 and the module has to be named: `left.area(x)`, `left.LIMIT`, `left.Shape{side: 2.0}`, `left.Mode.Slow`. With `use left as l` the module is called `l`. A variable hides the definition that its own name would mean and no other: next to a variable `area`, `left.area(x)` and an `area` imported under another name are still the functions. Types of the same name from two modules are different types; each prints as the source spells it. `state` belongs to the file that declares it, so two files can each have a `state calls`.

### 4.2 Types and inference

Super uses static types with local inference. Every expression has a type before the program runs, and two known types that cannot meet are a compile-time error. Where the source leaves a type open, it is the *dynamic* type `_`, which fits everything in both directions.

**Where types come from.** Integer literals are `i64` and float literals `f64`. A binding takes the type of its value, or the type written after its name. An `if`, `when`, `?:` or block has the type of its branches. A call has the declared result type of the function. These are `_`: a parameter without a type, the result of a function that declares none, the result of a `host.…` call, a value read from a map without a declared type, and an element of an array that mixes types or starts empty without one. `scores: [i64] = []` and `ages: {str: i64} = {}` say what their elements are: storing another type is E0201, and reading gives `i64`, or `i64?` from the map.

The analyzer registers type names, computes struct/sum layouts, declares callable signatures, checks bindings/routes/tests, and then checks function bodies. This order permits forward function references and recursively visible type names.

Expected types flow into an expression from explicit binding annotations, function and route result types, parameter types at calls, struct fields, and the inner type of an optional or fallible place. They give `.{…}` its struct, a lambda its parameter types, and an integer its conversion to a float.

**Assignability.** A value of type `T` may be bound, passed, stored or returned where `U` is declared if one of these holds; otherwise it is E0201:

| Declared `U` | Accepts |
|---|---|
| `_` | everything; and a value of type `_` is accepted by every `U` |
| any integer type | every integer type whose number fits, `bool` never; also a sum with a case without payload, as its position |
| `f32`, `f64` | both, and integers, which are converted at that point |
| `T?` | `T`, `none`, and `T?` |
| `T!` | `T`, `T!`, and an error made by `fail` |
| a struct or sum | the same named type; `.{…}` builds it, `{…}` does not |
| a trait | a type that declares it. A value known only by its trait is accepted by the types that declare the trait, and tested when it arrives |
| `[T]`, `{str: T}` | a list or map whose elements fit `T`; one of unknown elements is tested when it arrives |
| `Name[A]` | the same type with the same arguments |
| a type with a condition | what its plain type accepts, checked at that point (§3.2) |
| `Fn[P…, R]` | a function with as many parameters, whose types and result fit |

- A float is never converted to an integer by itself: write `x.to_int()`. Arithmetic is 64-bit; a place of fewer bits takes only numbers that fit (§4.2).
- The name of a type is not a value: `x = User` is E0201. A call takes it as an argument for a `t: type` parameter or a decoder (`req.json(User)`).
- `T?` or `T!` where `T` is needed is E0202. Take the value with `or`, or test it: after `if x != none`, `ensure x != none else { … }`, `if x == none { return }`, and to the right of `x != none &&`, the local `x` has type `T` until it is assigned again. The block after `else` has to leave (`return`, `fail`, `break`, …) for that. A loop whose body assigns `x`, and a call that takes `@x`, end this too.
- An anonymous record `{a: 1}` has the fields it was written with. Reading or setting another one is E0103; use a map, `m["key"] = v`, for keys that come later. A record fits where a map is expected and the other way round.
- `name = value` on an existing local stores into it, and the value must fit the type the local has. A local that starts as an integer without a written type and later receives a float is a float from the start. A local that starts as `none` is `_`. To store values of several types, write `name: _ = …`.

**From `_` to a declared type.** Where a value of type `_` reaches a binding, argument, field or result declared as an integer, a float, `bool`, `str`, a struct, a sum, a list or map of these, or the `T?` or `T!` of one of them, the program tests the value there. An integer is converted where a float is declared; a value of another type stops the program with ``expected `i64`, found `str` ``. A list or map of unknown elements is tested element by element where it reaches a place declared `[T]` or `{str: T}`: ``expected `[i64]`, but it holds `str` ``. Function types and arguments of a function called through a value are not tested. A generic function that takes a value of unknown type for its `T` cannot give a function with `T` in its type (E0201), since what a function gives shows only when it is called.

A message of unknown type in a `chan[T]` is tested where it is received.

If the type of `x` in `x.method(a, @b)` is not known, the program finds the method when it runs, and then tests `a` for what this method declares. After the call it tests whether `b` still has its own type.

A function that is used as a value, as `half` in `apply(half, x)` or `xs.map(half)`, tests its arguments in the same way, because the code that calls it may know nothing about it. A call by its name tests only what the compiler could not check.

Reading `x.name` where `x` is `_` and its value has no such field gives `none`, as a missing entry of a map does. A misspelled name is found only where the type is known (E0103).

**Lists of a variable without a written type.** `names = ["a"]` is a `[str]`. If the program somewhere puts a list of unknown elements into `names`, or lends it to a function that may store anything, then `names` is a `[_]` from the start, and nothing is tested. The same goes for maps and records, and for a `state`. A list of numbers is tested instead, and so is every variable whose type is written, and every field and element.

**Lending with `@`.** A function may only change a value to something that its place accepts. `absent(@a: i64?)` does not take an `i64` variable (E0201). Where the parameter says less than the place, as `@a: _` or a trait does, what comes back is tested after the call. `@x.f()` lends `x` in the same way as `f(@x)`. A variable that starts as a whole number and has no written type holds floats if it is lent to an `f64`. The fields of a struct that is lent as `_` or as a trait are not: the function that changes them has to know the type.

**Joining lists.** `[1.5] + [2]` and `floats += [2]` give a list of floats: whole numbers are converted. Lists of different elements join to a `[_]`.

**Fields of a sum.** `s.amount` reads a field of the variant that `s` holds. When every variant has a field of that name and type, the result has that type; otherwise it is `T?`, and `none` for the variants without it.

**Struct literals.** Unknown fields are E0103. A field without a default must be given, unless its type is `T?` or `_`, where it is `none`; a missing one is E0201. A default is worked out each time a struct is made without the field, and knows the names of the file that declares the type, not the variables where the struct is made.

**Branches.** When the value of an `if`, `when` or `?:` is used, its branches must have one type, after conversion of integers to floats and of `T` to `T?`; otherwise it is E0201 on the branch that differs. A place declared `_` accepts any mix. `if` without `else` gives `T?`. A branch that leaves (`return`, `fail`, `panic`, `break`, `continue`) does not count. `a or b` takes the value inside `a`; when `b` is of another kind, the result is `_`. Comparing a value that can never be absent with `none` is E0201.

**Results.** A function that declares a result must give one on every path. A path ends with a value, `return value`, `fail`, `panic`, or a loop without `break` whose condition is `true`. In a function that returns `T?`, a bare `return` means `none`. `fail` needs a result `T!`. A function without a declared result, or with `_`, may end without a value.

**Operators.** Arithmetic needs numbers of any mix, or a type that declares the operator's trait (§3.2); a struct without the operator is E0201. The operator is a call of the method: the right side is checked against its parameter, and of several overloads (`v * 2.0`, `v * w`) the right side selects one, as for any call (§3.3). `place += value` is `place = place + value`, with the place worked out once. `+` also joins two strings or two arrays; it does not turn a number into text, so write `"{n}"`. `&&`, `||`, `!`, and the conditions of `if`, `while`, `ensure` and `?:` need `bool`: there is no truth value of numbers or strings. An index is an integer; so are the bounds of a slice. A value of type `_` is tested there: `xs[key]` with a text stops the program with `an index is an integer, not str`.

**Durations.** `a + b` and `a - b` of two durations, `-a`, `a * n`, `n * a` and `a / n` with an integer `n` are durations, and so are the rest `a % b` and `a.abs()`. `a / b` is the integer that says how often `b` fits into `a`. Other operators between a duration and a number are E0201. `n * 1.ms` makes a duration of a number.

**Calls.** The number of arguments must match (E0201). `[1, "a"]` goes to a function that takes any list before one that takes `[i64]`, and `x: T` with `T: Shape` counts like `x: Shape`: closer than `_`, and only for what declares the trait. Among several functions of one name, the argument types select one; if the types do not decide, the call is E0205. A method runs only on its own type: `x.push(1)` where the type of `x` is known and has no `push` is E0101. When `x` is `_`, the value decides at run time, and the program stops with ``no method `push` on array`` if no type matches. A call through a function value is counted when it runs: `this function takes 1 argument, not 2`.

`<`, `<=`, `>` and `>=` order numbers of any type, `str` and `bytes` by their UTF-8 bytes, durations, enum cases without a payload by their position, and arrays element by element. A type may define its own order with `Ord`. Every comparison with NaN is false. Values without an order between them, such as `none` and a number, or text and a number, stop the program with `cannot compare none < i64`.

`==` compares what values hold: arrays element by element, maps, structs and enum cases field by field, `shared` cells by their content. A type may define it with `Eq`. A channel or a task equals only itself. Two function values are equal when they are the same function with equal captured values. Comparing, ordering and releasing values works at any depth. Printing one shows 32 levels and `...` for what is deeper.

A range is the list of its integers. It is indexed, sliced, joined with `+`, compared with lists and other ranges, and measured with `len` like one: `(2..6)[1]` is 3 and `(0..3) == [0, 1, 2]` is true. All empty ranges are equal. Changing a range, with `push`, `r[i] = n` or `for @r`, makes it an ordinary list.

After signatures are known, each struct header of the form `Name: Trait, …` is checked against the trait items visible in the module, including traits brought in by `use`. A missing method or a signature that disagrees in arity, `@`, parameter type, or return type is E0203. The check does not build a vtable. A later call still resolves to the method written on that struct.

Callable parameters use `Fn[P1, …, Return]`. Expected parameter and return
types flow into lambdas before their bodies are checked. HTTP registration
requires `Fn[Request, Response]`; route diagnostics name the method/path,
expected and actual return types, and point at the offending closure body.

### 4.3 Monomorphization

An untyped parameter or `_` parameter is an inference parameter. Calls are specialized by the tuple of argument types and compile-time arguments. Specialization produces a concrete callable for VM/C23/JIT lowering. `#` parameters are compile-time values and participate in specialization identity. A conforming implementation may share machine code where representations and behavior are equivalent.

Where the types are not known before the program runs, the function works on values of type `_` (§4.2), which carry their kind with them.

A type or function with type parameters (§3.2, §3.3) is a pattern. Every set of arguments gives a type of its own, with its own layout and methods, and the compiler checks the pattern itself once with arguments of which only the bounds are known. An error in it is reported once, at the pattern, also when nobody uses it.

### 4.4 Implicit identifiers

`it` and `index` are introduced only by a construct that defines them:

- `for` and `par`: current value and zero-based index;
- subject `when`: `it` is the subject while evaluating arms;
- pipeline/closure-like stdlib operations: `it` is the current element where that operation’s contract establishes it.

`err` exists only in an `or err { … }` handler, which may assign to it. A named loop binder coexists with `it`; both denote the current element. Implementations should diagnose accidental use outside these regions as E0101.

### 4.5 Mutation and aliasing

A local may be assigned again. A function or method that is to change a value of its caller takes it with `@`, and the call says so too:

```super
Entity = {
    health: i64 = 100
    damage(@self, n: i64) { self.health -= n }
}

move(@position: f64, velocity: f64) { position += velocity }

main() {
    position = 1.0
    move(@position, 0.5)
    entity = Entity{}
    @entity.damage(10)
    scores = [1, 2]
    for @scores { it += 5 }
    print("{position} {entity.health} {scores}")    // 1.5 90 [6, 7]
}
```

An assignment needs no `@`, but may carry one: `@a.n = 1` means `a.n = 1`. On a `shared` cell, `@cell += n` and `@cell -= n` are atomic and give the new number; the other combined stores are E0201 there.

`for @x in xs { … }` stores each `x` back into its element, also for `for @it.things` inside another loop. What follows `@` must be a place: a variable, field or element. `for @make()` is E0301. Setting a field or element of a value that has none, such as a number, stops the program.

A parameter that the function may change is written `@name: Type`. Passing a value without `@` there is E0301. An `@` argument is the place itself: the call reads it after all other arguments are worked out. So `@xs.push(@xs.pop() or 0)` pushes onto the list that `pop` left behind. The `@` ends with the call and cannot be kept. Concurrent sibling spawns may not capture the same mutable root; this is E0302. A function that gives an `@` parameter a new value as a whole, `p = P{x: 0}` or `self = …`, gives it to the caller's variable.

The loop `for @xs` goes over the elements that `xs` has at its start and stores them back at its end. Changing `xs` itself in the body, as `@xs.push(1)` and `xs = []` do, would be undone by that and is E0306.

### 4.6 Usage diagnostics

Unused names are reported unless deliberately prefixed with `_`:

- E0303: unused local variable;
- E0304: unused parameter;
- E0305: unused import or imported binding.

They are warnings while you work. `super build --release` takes E0303 and E0304 for errors; an unused import changes nothing and stays a warning. With the environment variable `SUPER_DENY_UNUSED=1` all three are errors, in every command.

These codes are distinct from mutation errors: E0301 is missing `@`; E0302 is a mutable capture by two tasks, or a task that changes a `state`. The distinction is stable and tooling may key quick fixes to it.

### 4.7 Lifetimes

Values need no lifetimes: each holder owns what it holds (§5.1), and that includes slices, rows of nested arrays, and what a function value captured. They may be returned, stored in `state`, sent through a channel, or handed to a task.

Only `@` refers to a place instead of a value. It cannot outlive its call. `return @total` for a `state total` is E0401; return `total`, which is a value.

## 5. Runtime and memory model

### 5.1 Values and layout

Scalars are passed in registers where practical. Named structs use deterministic C-ABI-compatible offsets, alignment, and size. An embedding host passes numbers, bools, texts (`const char *`), structs and sums by value in that form (`include/super.h`); `super bindgen` writes the C declarations. Lists, maps and functions have no C form. A sum consists of a 32-bit tag plus inline payload storage sufficient for its largest variant. Text, arrays and maps are blocks that their holders own; literals and embedded files are constant data of the program.

There is no garbage collector and no manual memory management. The compiler decides where every value is released:

- Every variable, field, element, map entry, `state` and captured value owns what it holds.
- The last use of a local moves the value. Overwriting a place or leaving a scope releases what was there, immediately.
- Where the source creates a second holder, the block is counted. A write through one holder first copies the block if there are others, so no holder ever sees another's change.
- Values cannot contain themselves, because only the sole holder of a block can write to it. Counting therefore releases everything. Putting a `shared` cell into itself stops the program. The one exception is a channel with a message in its queue that holds the channel: it stays until the message is received.

A type may say in `drop` what else happens at that point; §3.2 lists when exactly. The VM and native code follow the same rules. [`docs/MEMORY_MODEL.md`](docs/MEMORY_MODEL.md) describes them in detail.

### 5.2 Request and connection arenas

Work that ends as a whole, such as a request, may put what it allocates into an arena, which is emptied at once at the end.

Native servers (`App.serve`) use two, one per request and one per connection. What outlives them is copied to the heap: values stored in `state`, in the application, or in anything else that was there before the connection. Programs do not see the difference. The native hello server performs no heap allocation per request once a connection is open; `scripts/alloc_probe.sh` measures this, `crates/super-cli/tests/alloc_probe.rs` pins it, and `http_native_requests.rs` checks the copies over thousands of requests.

An arena is emptied without looking at what is in it, so a program that uses types with `Drop` is compiled without arenas.

Arrays of a small fixed size live in the C stack frame. The VM has no arenas: each value is released where the compiler decided.

### 5.3 Arrays

Arrays of integers or of floats are stored densely, without a tag per element; arrays of anything else hold one value per slot. Storing something else into a dense array turns it into the other kind. Every index is checked, unless the compiler can show that it is in range.

A slice `xs[lo..hi]` is an array of its own; later changes of `xs` do not reach it.

### 5.4 `@` in native code

While a call runs, the function that got a place with `@` is the only one that changes it. The C23 backend therefore passes eligible arrays as `T * restrict`, which lets the C compiler use vector instructions. The JIT makes no use of it.

## 6. Execution and lowering

### 6.1 Evaluation

Expressions are evaluated left to right; an `@` argument is read after the other arguments of its call (§4.5). Short-circuit operators evaluate their right operand only when required, and `or` evaluates its fallback only on `none`/error. Multi-assignment evaluates all right sides before stores. `ensure condition else { … }` runs the else block only when false; well-structured use exits or otherwise establishes the condition afterward.

Integer arithmetic uses the implementation’s signed 64-bit runtime representation for `i64`. Floating arithmetic follows IEEE-754 `f32`/`f64` behavior. Division/modulo by zero is a runtime error unless removed from a statically unreachable branch.

The VM and the native backend print the same text and end the same way; the VM is the reference. `crates/super-cli/tests/backends_agree.rs` compares the two on a corpus and on generated programs. In particular:

- Arrays, maps, and structs are values. A holder never sees a change made through another one; storage is shared until then.
- An index or slice of a text counts characters (code points), also above U+FFFF; `len` counts bytes (§9). A slice bound outside the text or array is moved to the nearest end. U+0000 is an ordinary character.
- An index out of range or that is no integer, a division by zero, and arithmetic on a value that is not a number stop the program. An integer stored where a float is declared, or in a `[0.0; n]` array, becomes a float.
- A panic, an unhandled runtime error, or an error that `main` fails with flushes standard output, prints its message to standard error, and exits with status 1. The result of `main` is the exit status (low 8 bits) only when `main` declares `: i64`; otherwise a normal end is 0.
- Recursion without end stops with a "stack overflow" message.

### 6.2 C23 AOT backend

C23 is the default source-to-native AOT language standard (`--std c23`; `--c23` is an alias for C compilation with C23). Generated units include `<stdbit.h>` and use C23 features where they improve representation or optimization:

- `static constexpr` for compile-time integer/byte tables;
- C23 `#embed` as an available representation for large embedded files;
- `<stdbit.h>` primitives for bit operations where selected;
- `[[unsequenced]]` on pure runtime constructors/helpers;
- typed C structs for source structs and compact tag/payload layouts for sums;
- `restrict` on proven exclusive `@` array/component pointers;
- rounds of `par` loops, and of pure loops that are long enough, shared among threads that the program brings itself, with `+` reductions. No library is needed for them.

The emitter first builds typed bytecode/IR, emits self-contained C, then invokes the configured host compiler at the requested optimization level. Unsupported optimization patterns retain correct scalar lowering. Sharing a loop among threads does not change what a program means, with one exception: an explicit `par` loop that adds up `f64` values may add them in another order each time, so the last bits of such a sum can differ from run to run.

Every Super name that becomes a C identifier is checked against the ISO C23 §6.4.1 keyword list, including the obsolescent underscore spellings and the interchange-float keywords. A match is emitted with a trailing `_`, so a field named `short` is the C member `short_`. A character that C does not allow in a name becomes `__` and its number in hexadecimal: `content-type` is `content__2dtype`. Field lookup still uses the source spelling.

The C of a program depends on its source, the options and the version of the compiler alone: building it again gives the same text, byte for byte.

#### Build profiles

`super build` (short form `super b`) and `super emit-c` select a named profile, then apply any explicit overrides. `super run` has the short form `super r`. With no source-file argument those commands walk up to `Pod.toml` and compile the Pod entry for its `kind`: `src/main.sr` (`bin`), `src/lib.sr` (`lib`), or `src/macros.sr` (`macro`). The default profile is `dev` unless `[build] profile` names another one. `super test` always selects `test`, then applies `[profile.test]`.

The default compilation backend is `c23` and the default mode is `aot`. `super build` therefore emits C23 and links a native artifact at `target/<profile>/<pod>` (`<pod>.exe` on Windows for bin Pods). Lib and macro Pods build without a process `main` (shared/`omit_main`). A file outside a Pod becomes `target/<file name>` in the current directory; `-o` chooses another place. `[build] backend` accepts `c23`, `jit`, or `vm`. `[build] mode` accepts `aot`, `jit`, or `bytecode`. A missing key uses those defaults, so an older manifest still builds. `--backend` and `--mode` override the file. `--mode bytecode` writes the portable `target/<profile>/<pod>.superb` module (`.superb-dev` when tests are kept) and does not link. `jit` is accepted in both places and also links a native executable through the C23 stack; the JIT of §6.3 belongs to the VM and is not an output of `super build`. The CLI prints each build step as it starts. The current step name is cyan-green. The closing line is `Finished` in cyan-green, `Failed` in cyan-red, or `Finished with warnings` in cyan-yellow.

| Profile | Selection | Host compile contract | `test` blocks |
|---|---|---|---|
| `dev` | default, `-d`, `--debug`, `--profile dev` | `-O0 -g`, no LTO, generic CPU | kept |
| `test` | `super test`, `--profile test` | `-O2 -g -march=native`, no LTO, no fast-math | kept |
| `release` | `-r`, `--release`, `--profile release` | `-O3 -flto -march=native -funroll-loops -fno-plt -fno-semantic-interposition -fomit-frame-pointer -s` | stripped |
| `size` | `--profile size` | `-Os -flto -ffunction-sections -fdata-sections -Wl,--gc-sections -s` | stripped |
| `fast` | `--profile fast` | `release` plus `-ffast-math` | stripped |

On Linux (x86-64 and ARM64) the last three profiles decide by what the program does where its C library is:

| The program | C library | Memory at the start |
|---|---|---|
| only computes and prints, without functions such as `sin`, `exp` and `pow` | none: it brings its own start code, heap and output, and asks the kernel | 0.15 MB |
| uses those functions, the clock, the environment or `par` loops | inside the program | 0.7 to 1.1 MB |
| uses files, processes, the network, windows or C libraries | the one of the system, loaded at the start | 2.5 MB and more |

The first two start faster, and the addresses of all of them differ in each run. Where the C compiler has no static library, the second kind is linked as the third. `--static` asks for a static program in any case.

`-r`/`--release` and `-d`/`--debug` cannot be combined. An explicit level replaces the profile's optimization level and does not change the rest of the profile: `-O0`, `-O1`, `-O2`, `-O3`, `-Os`, `-Oz`, `-Og`, `-Ofast` (also `--opt <LEVEL>`). Link controls are `--lto off|thin|fat` (`--lto` alone means thin), `-s`/`--strip`, `--no-strip`, `-g`/`--debug-info`, `--static`, `--shared`, `--target <TRIPLE>`, `--target-cpu native|generic|<cpu>`, `--fast-math` / `--no-fast-math`, and repeated `--link-arg`. Thin LTO is `-flto=auto` for GCC and `-flto=thin` for Clang. Fat LTO is `-flto` for GCC and `-flto=full` for Clang. The compiler must be GCC 13 or later, or Clang 18 or later (Xcode 16.3). Super asks it with `--version` which of the two it is, because `cc` is Clang on macOS and FreeBSD, and leaves out the options that it does not know; `-std=c2x` replaces `-std=c23` where the compiler only knows the older name. On macOS `-Wl,-dead_strip` and `-Wl,-x` stand for `-Wl,--gc-sections` and `-s`.

#### Compile targets

`[build] target`, `[build] targets = […]`, `[profile.<name>] target`, and `--target <TRIPLE>` select the destination architecture and OS. `super targets` prints the catalog. Accepted spellings are canonical triples (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-pc-windows-gnu`, …), short `arch-os-abi` (`x86_64-linux-musl`), and the aliases `native` / `host`. WebAssembly is first-class: `wasm32-wasi` (command-line programs) and `wasm32-unknown-unknown` (no operating system at all, below). Host builds keep `target/<profile>/<pod>`; every other triple nests as `target/<triple>/<profile>/<pod>` (`.wasm` for WebAssembly, `.exe` on Windows). Cross and wasm builds prefer `zig cc -target …` when `zig` is on `PATH`, else `clang --target=…`. `[target.<triple>]` may override `cc`, `std`, `target-cpu`, `static`, `shared`, `out`, and `link-arg` for one destination. Cross builds drop `-march=native`; wasm builds run `par` loops one after another and omit host-only POSIX headers while keeping stdio stubs.

**Without an operating system.** A module built for `wasm32-unknown-unknown` needs no WASI. It exports `memory` and `_start` and asks its host for at most three functions of the import module `super`, each only if the program uses it:

| Import | Meaning |
|---|---|
| `write(fd: i32, bytes: i32, len: i32)` | output: `fd` 1 is standard output, 2 is errors |
| `now(clock: i32) -> f64` | nanoseconds: clock 0 is the time of day, 1 only grows |
| `exit(code: i32)` | the program ends with this code; the host must not return |

There are no arguments, environment variables, files or sockets, and standard input is empty. Both WebAssembly targets lack the scheduler: `spawn` of a task that only computes from its arguments works; a program with channels, `shared` cells, or tasks that print or use the variables around them does not build, and the message says so. A program that calls a function of the runtime library, such as `sys_rand_bytes`, does not build for this target, and the message names the function.

**Processors without a system.** `super build --release --target riscv64gc-unknown-none-elf` makes a program (`.elf`) that starts by itself. It brings its start code, its own C library (heap, formatted output, and mathematics whose results are correctly rounded) and a memory map; nothing has to be installed but a C compiler, best `zig`.

| Triple | Machine that the start code knows | In QEMU |
|---|---|---|
| `x86_64-unknown-none` | a PC with a serial port, started by GRUB (Multiboot2) or QEMU (PVH) | `qemu-system-x86_64 -nographic -no-reboot -kernel p.elf` |
| `aarch64-unknown-none` | the `virt` board | `qemu-system-aarch64 -M virt -cpu cortex-a53 -nographic -semihosting -kernel p.elf` |
| `riscv64gc-unknown-none-elf`, `riscv32imac-unknown-none-elf` | the `virt` board | `qemu-system-riscv64 -M virt -bios none -nographic -kernel p.elf` |
| `thumbv7em-none-eabihf`, `thumbv7em-none-eabi`, `thumbv7m-none-eabi` | Arm MPS2 boards, Cortex-M7, M4 and M3 | `qemu-system-arm -M mps2-an500 -nographic -semihosting -kernel p.elf` |

- `print` and errors go to the first serial port, clocks and `sleep` work, and the result of `main` or an error ends the machine with a status where it can tell one (on a PC with `-device isa-debug-exit,iobase=0xf4`, as `2 * status + 1`).
- Below the stack lies memory that nothing may touch, so deep recursion ends with `panic: stack overflow`, as it does with a system. Memory that runs out is `panic: out of memory`, and any other fault of the processor `panic: processor fault N at …`, with status 134.
- `-Wl,--defsym=NAME=SIZE` as a `link-args` entry changes the memory map: `super_ram_size` (128 MiB; 4 MiB on Cortex-M) and `super_stack_size` (1 MiB; 64 KiB), and on Cortex-M also `super_ram_start`, `super_flash_start` and `super_flash_size`. `-Tboard.ld` replaces the map.
- Another board brings its own `super_bare_write(int fd, const void *bytes, size_t n)`, `double super_bare_now(int clock)`, `void super_bare_exit(int32_t status)` or `_start`: C functions in a file named in `link-args`. They take the place of the ones above.
- `target_os` and `target_family` are `"none"` in `#cfg`. `std.sys.mem` reads and writes the registers of devices, including those in the first page of memory, which is no address elsewhere.
- What needs a system is refused by the compiler and named: files, sockets, processes, the functions of the runtime library, channels, `shared` cells, and tasks that print or use the variables around them. Super has no interrupt handlers; one written in C can be linked.

These host flags apply to every native build. `super build` uses the C23 stack unless `mode` is `bytecode`. The profile still decides whether `test` blocks are stripped. Profile and link flags do not change the observable result of a conforming program, aside from test stripping and `-Ofast` / `-ffast-math`, which give up IEEE-754 floats. `-fwrapv` and `-ffp-contract=off` stay on so signed overflow and fused multiply-add match the bytecode VM. `release` is the fastest profile with exact results: fat LTO, `-O3`, the host CPU, unrolling, and direct calls, with IEEE-754 floats that match the VM. `fast` adds `-ffast-math`: the C compiler may reorder float arithmetic and assume that no value is NaN or infinite, so `x != x` and compensated sums stop working. Use it only for code that does not depend on either.

`Pod.toml` may patch a preset. `[profile.<name>]` wins over `[build]` for the same key, and an explicit CLI flag wins over both. Unset CLI booleans stay unset, so a value in the file still applies. `super build`, `super run`, `super check`, `super test`, and `super verify` resolve and fetch the manifest's dependencies before compiling.

A native program has one of three forms, which the compiler chooses from what the program uses; `super build` names the second and third in its last line.

- *C alone.* The generated C needs nothing but the C library.
- *C with the runtime library.* Host functions for files, databases, TLS, the HTTP server and the like are linked from `libsuper_rt.a` (§9.3), only as far as they are used. Where the library is missing for a target, the build says which functions need it; HTTP servers can also be built without it, for plain HTTP and one connection at a time.
- *Program image.* Channels, `shared` values, `select`, and tasks that wait for I/O need the scheduler of the VM. Such a program is linked as bytecode with the runtime library, and runs like under `super run`, JIT included.

`super verify` (short form `super v`) checks `#law` / `#proof` items (§7.1) and never emits them into C23, JIT, or bytecode. The same erasure guarantee applies whenever a release/`size`/`fast` profile strips tests: verify-only items produce **0 bytes / 0 lines** in `super emit-c --profile release`, native code of the JIT, and `.superb` release modules. Optional `[verify] require-on-release = true` gates `super build --release` and `super install` on a successful verify (typically with `--locked-laws`).

#### Installing, querying, and cleaning

`super install` (short form `super i`) builds the current **bin** Pod at the maximum release profile and copies the native binary onto `PATH`. The build is C23 AOT with the release contract forced, whatever `[build] profile` says: `-O3`, fat LTO, `-march=native`, unroll, direct calls, and strip. Test blocks are stripped. The executable name is `[pod].name` (`name.exe` on Windows). Lib and macro Pods are skipped.

The destination is chosen in this order:

1. `--bin-dir <DIR>`
2. `SUPER_INSTALL_DIR`
3. the first of `~/.local/bin`, `~/bin`, and `~/.cargo/bin` that is already on `PATH` (the same three directories under the user profile on Windows)
4. `~/.local/bin`, which Super creates

When step 4 is not already on `PATH`, Super adds it to the user environment so a new terminal can run the program: the shell startup file on Unix (`~/.zshenv`, `~/.bashrc` and `~/.profile`, `~/.config/fish/config.fish`, `~/.config/nushell/env.nu`, or `~/.profile`) and the user `Path` on Windows. An explicit `--bin-dir` or `SUPER_INSTALL_DIR` is used as given and is not written into the shell startup file.

The command walks upward to `Pod.toml`. A workspace is either a manifest with `[workspace] members = ["app", "tool"]` or a directory of child Pods. Every **bin** member with `src/main.sr` is installed. Lib and macro Pods are skipped. Re-running replaces a binary this command installed. `--force` replaces an executable it did not install. Two members with the same Pod name are an error.

`super uninstall` (`super u`) removes one recorded binary. With no name it uninstalls the single bin Pod around the current directory. It does not delete a file Super did not install, and it leaves the `PATH` entry in place. `super list` (`super installed`) prints name, version, path, and Pod root. `super which [name]` prints only the executable path.

Receipts are `installed.toml` under `SUPER_DATA_DIR`, else `$XDG_DATA_HOME/super`, else `~/.local/share/super`. On Windows the fallback is `%LOCALAPPDATA%\super`.

`super clean` removes binary artifacts under the Pod `target/` directory. `-d` / `--debug` removes `target/dev` and `target/debug`. `-r` / `--release` removes `target/release`. `-a` / `--all` removes the whole `target/` directory. With no flag, `-a` is used. The three flags cannot be combined. A workspace cleans every member. `super help` and `super help <command>` print the same usage text as `--help`.

### 6.3 VM and native JIT

The portable execution path is a bytecode VM. `super run`, `super test` and embedded engines use it, and it compiles hot code while it runs. It counts the calls of a function and the rounds of a loop; after 100 calls or 200 rounds, a compiler with a single pass over the bytecode turns that function, or that loop and what follows it, into machine code for the kinds of values that the locals hold at that moment. The VM enters the code whenever it comes to that place with values of the same kinds, also in the middle of a running loop. Calls between compiled functions are native calls, recursion included.

Native code covers integers, floats, `bool`, and dense arrays of integers or floats: arithmetic, comparisons, control flow, `for` over ranges and arrays, reading and writing elements with bounds checks, `len`, `assert`s that hold, the math functions of `host`, and calls. Everything else stays in the VM, or native code hands over to the VM where it comes to it: text, structs, maps, arrays of anything else, function values, printing, globals that change, tasks, and every kind of error. The VM then goes on at the same operation with the same values. So results, messages, source traces and the limit on recursion are those of the VM. The generated code uses no vector instructions.

The JIT works on x86-64 and AArch64 with Linux, macOS and FreeBSD, and on x86-64 Windows. On other systems the VM interprets everything. It is off while laws are checked. `SUPER_JIT=off` turns it off, and `SUPER_JIT_THRESHOLD=n` compiles after `n` calls or rounds (`0`: at the first). Embedders use `Vm::set_jit`; a program that an `Engine` has loaded keeps its native code between calls. `super disasm --jit FILE` prints the machine code of each function, or the operation that keeps it in the VM. Memory for code is never writable and executable at the same time.

`super run --jit FILE` is something else: it compiles the whole program with the C23 backend, keeps the executable in a cache, and runs that.

### 6.4 Parallelism and I/O

`par` states that the iterations do not depend on each other. Native code divides them among threads when three things hold: the types of all values in the function are known at compile time, so that the function uses plain machine values; the compiler can show that no two iterations touch the same memory; and there are enough iterations to be worth it. In every other case, and always in the VM, the iterations run one after another. The result is the same. When several iterations would stop the program, any one of their messages may be the one that is printed. What an iteration allocates is released at its end. The compiler makes a loop parallel by itself only when its body allocates nothing. Reductions with `+` add up one part per thread and join the parts after the loop.

The Linux system layer exposes non-blocking sockets and epoll readiness through `std.sys.epoll`/host bindings. `epoll_create`, control, wait, and close operations own descriptors in runtime state. Higher-level HTTP, WebSocket, TCP, UDP, SSE, retry, and DNS modules build on the system contracts. Other platforms may implement equivalent readiness APIs without exposing epoll itself.

### 6.5 Hot reload

The VM can take in new code while a program runs. `super run --watch FILE` does it whenever a source file of the program changes; an embedding host calls `Engine::reload_module` or `super_reload_module`. Native binaries, `--jit` and bytecode images cannot be reloaded.

**When new code runs.** The next call of a function runs its new version. A function that is already running finishes with the code it began with, `main` included; the code around an endless loop therefore stays as it is, and what the loop calls is replaced. Tasks move on in the same way, each at its own next call. A program that has ended runs `main` again after a change. A program that waits inside one host call, such as a server without requests, moves on when that call returns and something is called. Native code of the JIT (§6.3) calls the versions it was compiled with: new code is taken in when it next hands over to the VM, which a loop that only computes does not do before it ends.

**What stays.** Each `state` keeps its value, found by its module and name. Every other module binding is computed again, `shared` ones included. The initializer of a kept `state` does not run, unless a value for a new field is needed from it.

A kept value is fitted to the types as they are now:

- A struct loses the fields that are gone. A new field takes the value it has in the initializer of the `state`; for structs inside arrays, maps, sums and cells, and where the initializer has none, it takes the default that the struct declares. Fields of type `T?` or `_` start as `none`.
- An integer becomes a float where the type did. A sum value keeps its case by name.
- A field that cannot fit takes the value of a new field. A `state` that cannot fit starts from its initializer. Both are reported, with the reason.
- A value whose type has a condition (§3.2) has to meet it as the new version states it, also when only a function changed that the condition calls. Otherwise it does not fit. In the copy of a `state` that another task has, it takes the value that the first task has now.
- `shared` cells and channels stay the same objects; the content of a cell is fitted at once, and a value in a channel when it is received.

**Function values** keep their meaning. A value that refers to a named function calls the new version of it. A lambda that was edited, and a function that is gone or takes other parameters, goes on with the code the value was made from, and the reload names each `state` that holds one.

**Errors.** Source with errors changes nothing: its diagnostics are reported and the program goes on. The same holds when a module binding of the new code cannot be computed.

**HTTP.** An `App` that includes the routes declared with `#get("/path")` serves the declared routes of the new code from the next request on. Routes that a running function added with calls such as `app.get(…)` stay as they were added; their named handlers are replaced like any function, and their lambdas when that function runs again.

`super run --watch` looks at the files every 20 ms and compiles beside the running program. Measured on a busy desktop machine with a release build (24 December 2026, median of nine edits; load average about 30 for the loop and 50 to 90 for the examples):

| Program | Analysis | Compilation | Swap | From the write to the first output of the new code |
|---|---|---|---|---|
| a loop of ten lines | 3 ms | 1 ms | 0.01 ms | 29 ms |
| `examples/01_space_shooter` | 40 ms | 17 ms | 0.16 ms | 108 ms (five edits) |
| `examples/02_task_api` | 180 ms | 69 ms | 0.34 ms | 299 ms |

The program stands still only for the swap, which includes computing the module bindings. It takes longer when these do more work, or when types changed and large values have to be fitted. The whole program, with the library modules it uses, is analyzed at every change.

## 7. Metaprogram execution model

Compile-time values are separate from runtime values even when their scalar representation matches. The meta engine expands `#` constructs before ordinary semantic analysis/lowering of the generated program. Expansion is hygienic: quoted local names do not capture unrelated caller locals, and explicit splice points are the route by which generated code enters its context.

Recognized attributes include:

- `#inline`: prefer inline lowering;
- `#simd`: the loop has to be one whose rounds can run side by side, or it is E0501; it does not change the code;
- `#unroll(N)`: request fixed-factor unrolling;
- `#inspect(Name)`: print the fields and size of a type, or the value of a `#` constant, while checking;
- `#get`, `#post`, `#put`, `#patch`, `#delete`, `#head`, `#options`, `#any`, `#route`: declare an HTTP route (§3.10);
- `#assert_size(T, N)`: assert a computed layout size;
- `#law("…")`: human-locked behavioral invariant (verify-only; see §7.1);
- `#proof(law)`: AI-authored discharge / lemma for a `#law` (verify-only);
- `#invariant(cond)`, `#decreases(n)`: statements in the body of a loop that say what holds in every round (verify-only; see §7.1);
- `#requires(cond)`, `#ensures(cond)`: the contract of a function (§7.1);
- `#never_panics`: `super verify` has to show that no call of the function ends in a panic (§7.1);
- `#uses(files, net)`: what the function may touch outside of the program (§7.2);
- `#memory(limit)`: how many bytes a call may have in use at once (§7.3).

#### 7.1 Law & Proof verification (`super verify`)

`super verify` (short form `super v`) checks every `#law` of the entry file and its companions. A law is a function whose parameters are universally quantified: `ensure P else { return }` states a precondition, as does a parameter type with a condition (§3.2), and every `#assert` reached must hold. Laws are compiled by the ordinary compiler and optimizer, so they mean what the same code means in a program.

**Outcomes.** Each law ends in exactly one outcome, shown in the text output, in `--json` (`outcome`) and in the summary line:

| Outcome | What was established | Passes |
|---|---|---|
| `proved` | The law holds for all inputs. | yes |
| `checked` | The law has no parameters. It was executed once, and every assertion it reached held. If it calls something that can give another result the next time, such as the clock or random bytes, or starts tasks, it is `tested`. | yes |
| `bounded` | It holds for all inputs up to a size that is printed: either the solver decided it for arrays and ASCII texts of at most N elements or characters, N being 2 to 4, or the law was run on each input of a small domain. Everything else was only sampled; the message says so if no sample met the preconditions. | yes, unless `--require-proved` |
| `tested` | It held on N generated inputs that met the preconditions, out of M generated. This is evidence, not a proof. | yes, unless `--require-proved` |
| `falsified` | A concrete run violates it (**E0502**). The counterexample is shrunk and printed. | no |
| `unproved` | None of the above (**E0503**). The report names the open goal, what is known at that point, and the reason. | no |

Code that cannot be run, a law that reaches no assertion, a law that does not finish in time or whose values take more than 1 GB of memory, and preconditions that no generated input satisfies are all `unproved`. They never count as success.

**How a law is decided** (`--solver` restricts the steps; `auto` uses all of them):

1. *Symbolic execution* (`smt`, `comptime`). The law's bytecode is executed with unknown inputs. Integers are 64-bit vectors with the VM's semantics: `+`, `-` and `*` wrap, `/` and `%` truncate, `i64::MIN / -1` is `i64::MIN`, and shift counts are taken modulo 64. Structs, sums, maps and arrays of known length are tracked by their parts. Calls are inlined, and loops are unrolled while another iteration is possible; a loop with an `#invariant` is taken for any number of rounds first (see *Loops* below). `&&` and `||` evaluate the right side only when the left side does not decide. A division by zero, an array index outside `0..len` and an explicit `panic` are goals of their own: the law must exclude them. Each goal is simplified (`comptime` stops here). Then it is decided word by word: for every word the prover keeps an interval, the bits that are known, a remainder and, where there are few, all possible values, and passes what it learns up and down the terms until nothing changes. A contradiction refutes the goal, an input that fits is evaluated and is an answer only if the goal really holds for it, and a few cases may be told apart. This settles most goals without a solver. Equations among the conditions are used up next: a variable or a product that one of them determines is replaced everywhere, modulo 2^64. A product, quotient or remainder of two unknown numbers is first taken as an unknown for which only the basic facts hold, such as that a remainder is less than its divisor; if that refutes the goal, no circuit for it is needed. What is left is bit-blasted to CNF and refuted by a SAT solver written in safe Rust. Conditions that share no input are decided apart from each other. If every goal is refuted, the law is `proved`. A satisfying assignment is only a candidate; it is reported after the VM has reproduced the failure.
2. *Execution* (`fuzz`). The law runs on the VM with the real host functions. A law without parameters runs once. Otherwise inputs of the declared types are generated from a fixed seed: `i64` and narrower integers, `bool`, `f64` (with NaN, infinities and `-0.0`), `str` (empty, ASCII, multi-byte, long), lists `[T]`, maps `{str: T}`, sums, and structs field by field, also those that contain themselves, such as trees. A parameter typed `_` is sampled as an array of `i64`. The goal is 256 inputs that meet the preconditions, from at most 8192.
3. *Every input of a small domain* (`auto` only). A law that would be `tested` is run on each input of a domain that grows while there is time: integers from -n to n, floats in quarters from -n to n with `-0.0`, the infinities and NaN, both values of `bool`, texts of up to k of a few characters (those that the law mentions come first), lists and maps of up to k elements, and everything made of these. With at least 256 inputs that meet the preconditions it is `bounded`, and the report names the domain and counts the inputs. A `u64` counts as the `i64` with the same bits here. If the domain is the whole type, as for two values of `u8`, the law is `proved`. A law that starts tasks or calls a host function that may give something else the next time stays `tested`. Bytes that the law itself writes to a buffer in memory and reads back are always the same. Each run starts with the `state` as the module sets it up, shared cells and channels included. In the JSON report the tier of these results is `exhaustive`. Like `checked`, it says what the code does when it runs, host functions included.

Floats are exact: `+`, `-`, `*`, `/`, comparisons, conversions, `floor`, `ceil`, `trunc`, `round`, `to_int` and `abs` of any float are encoded with the bits that IEEE 754 gives, NaN, infinities and `-0.0` included. Raw bytes are encoded one by one, and what joins, cuts, searches, masks or compares them, CRC-32 and hexadecimal text are worked out as the host functions do it. Square roots, `sin`, `exp`, `pow`, digests and other host functions of an unknown input have no encoding. Such a result stands for any value of its type, so a law is `proved` only if it holds whatever they give; the same goes for random bytes and for `sys_has`, which another host may answer differently. A multiplication or division of two unknown 64-bit numbers is encoded, but often takes longer than the time allows. A range counts as the list of its numbers, up to 4,096 of them. Laws whose parameters may hold a value with a `Drop` method are never `proved`: they run on the VM, where `drop` runs as in the program. Arrays and texts are encoded for a fixed length only. A law about them is executed symbolically for every combination of lengths from 0 to N, with ASCII characters, and is `bounded` when all of these hold.

**Loops.** `#invariant(cond)` and `#decreases(n)` are statements in the body of a `for`, `while` or `loop`; elsewhere they are E0001. `cond` is a condition and `n` an `i64`, both see the variables of that place, `it` and `index` included. A claim only looks at values: one that stores to or lends (`@`) a variable, field or element, leaves with `return`, `break`, `continue` or `fail`, or has another claim in it is E0001. This holds for its own variables and loops too: a claim that needs them calls a function. The body of a function value inside of it may return. An assertion in a claim, or in a function that it calls, says nothing for the law: a law whose only assertions are there is `unproved`.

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
```

- `#invariant(cond)` says that `cond` holds whenever a round gets there. Several that stand together count as one.
- `super verify` shows it by induction. When the claims are reached for the first time they have to hold. Then every variable, field, element and `state` that a round changes is replaced by an unknown value, about which nothing is known but the claims, the condition of the loop, and the limits of a range that a `for` goes over. From there one round is executed: if it comes back to the claims they have to hold again, and whatever leaves the loop, by its condition, `break` or `return`, goes on to the rest of the law. So a law is decided for any number of rounds. What a round changes is found by comparing the values, not by reading the code, and a loop that changes the length of a list or a text is not taken this way.
- A loop has to end. A `for` over a range, or over numbers up to a limit that stays the same, does. For any other loop `#decreases(n)` names a number that is at least 0 and becomes less from each round to the next.
- If this is not enough for a proof, the law is decided as if the loop were unrolled, and the reason in the report says what is missing. On the VM of `super verify` an `#invariant` is tested in each round, and a false one ends the run with a panic, so a wrong one is `falsified`. A wrong `#decreases` only leaves the loop without a proof that it ends. A claim is never assumed without having been shown: it cannot make a false law pass.
- A function that a claim calls may do more than to look, which nothing in the claim shows. If it changes a `state`, a shared cell, a channel or something else that outlives the call, the program without the claim would go another way. Then the law is `falsified` or, if it was not run, `unproved`, and the report says so.
- No program contains the claims: `super run`, `test` and `build` check their types and drop them, without evaluating them. The words are taken: a macro cannot be called `invariant` or `decreases`.

**Contracts.** `#requires(cond)` and `#ensures(cond)` before a function or method say what it expects and what it promises. Several of each may be given.

```super
+Account = {
    id: i64
    balance: i64 = 0

    #requires(amount > 0 && amount <= self.balance)
    #ensures(self.balance == old_self.balance - amount)
    withdraw(@self, amount: i64) : i64 {
        self.balance -= amount
        self.balance
    }
}

#requires(low <= high)
#ensures(result >= low && result <= high)
+limit(x: i64, low: i64, high: i64) : i64 {
    if x < low { return low }
    if x > high { return high }
    x
}
```

- `#requires` is checked at the start of every call, in every engine and profile. When it is false the call panics with the function and the condition.
- `#ensures` is not computed when the program runs. It becomes the law `limit.contract`, or `Account.withdraw.contract` for a method: for all arguments that meet the requirements, the call ends without a panic and the conditions hold. `super verify` reports it like any other law, with the same outcomes, flags and `laws.lock`.
- In `#ensures`, `result` is the returned value, a parameter is its value, and for an `@` parameter `x` the name `x` is the value after the call and `old_x` the one before it. A function cannot have `#ensures` when it has a compile-time parameter, or a parameter whose name would mean two things: `result`, the name of the function, or `old_x` beside an `@x`. A parameter without a type stands for an array of `i64`, as in every law.
- A contract only looks at values too, under the rules for the claims of a loop: a condition that stores, lends or jumps is an error, also through a macro, and one that changes something through a function that it calls proves nothing.
- Both stand directly before a function or a method with a body. Before a signature in a trait they are an error. A method that a trait supplies with its body may have `#requires`, but no `#ensures`: state a law about a type that has the trait.
- In generic code the contract of `T` is decided for `i64`. A bound that `i64` does not have makes `#ensures` an error; write a law about a type that has it.
- Calls are inlined when a law is decided, so a law about a caller that can break a requirement is `falsified`.
- `#never_panics` is a contract of its own: for all arguments that meet the requirements, a call returns. Division by zero, an index outside of a list, `panic`, a failed `#assert` and a recursion that need not end all count against it. Its law has to be `proved`, `checked` or `bounded`; samples alone (`tested`) fail it, with or without `--require-proved`.

**Proofs.** `#proof(law) name(params) { … }` supplies lemmas. Every `#assert` in it must itself be established for all values of the proof's parameters, and a parameter that shares its name with one of the law's must have the same type. Proved lemmas are then assumed when the law is decided, with parameters of the same name identified. The law's own statement must still be discharged, so a proof can never make a false law pass. A proof is not needed when the law can be decided without it. These are **E0503**: a lemma that does not hold or is only tested, `#todo` in a proof, and a proof of a law that does not exist.

**Flags.** `--require-proved` also fails laws that are `bounded` or `tested`. `--locked-laws` fails if a law differs from `laws.lock`; the hash covers the words of the law and of every helper it reaches in its own `.law.sr` file, but no white space or comments. For the law of a contract it covers what stands before the body of the function. `--timeout <ms>` is the budget per law (default 10000). `--jobs <n>` is how many laws are decided at the same time (default: half of the processors, at most 8); the report has the same order with any number. Laws that use the console, the screen, the environment or other programs (§7.2) are decided after the others, one at a time. `--json` prints one report on stdout. In `Pod.toml`, `[verify]` may set `require-on-release` and `solver`. With `require-on-release = true`, `super build --release` and `super install` require a passing `super verify`.

**Trusted base.** A `proved` law relies on:

- the bytecode compiler and optimizer, and the VM as the definition of what bytecode does;
- the symbolic executor, the term simplifier, the word-level decisions, the bit-blaster and the SAT solver. The executor is compared with the VM on generated programs, and the word-level decisions and the solver with brute force on narrow widths, but none of them is verified;
- the range of narrow integers: a parameter or field declared `u8` stands for 0 to 255, `i8` for -128 to 127, and so on. A number that does not fit stops the program where it is stored (§4.2), so there is no `u8` that holds 300. `u64` and `i128` stand for the numbers of `i64`;
- the initial module state: a law is decided for the state the module has after its top-level code has run.

A `checked`, `bounded` or `tested` law also relies on the host functions it calls. No outcome says anything about the C compiler, or about floating-point results under `-ffast-math`, which only the `fast` profile enables: a law about floats that is `proved` holds in every other profile. A law constrains the functions it calls and nothing else: `scripts/lint_vacuous_laws.py` rejects stdlib laws that never reach the module they guard, and `scripts/mutate.py` measures how many injected bugs the laws notice.

**LAW-BENCH-001** (structural — see `benchmarks/laws/LAW-BENCH-001.md`): every gated Super source under `benchmarks/` (except `benchmarks/tests/**`) must never `use host` or call `host.` / host FFI. Unlike behavioral `#law` bodies (e.g. transfer conservation, `pl_limit` fusion), this invariant cannot be an `#assert` over program state — the verify engine establishes it via `prove_law_bench_001` (tier `structural`, reported as `checked`, code **E0504**): suite source scan + Gate B evidence check in `runner.sr` and `harness/`. Complementary: per-file E0504 from `super check`, and Gate B in `verify_super` before timing. A `#assert(true)` stub is not a valid law or proof.

#### 7.2 What code touches: `#uses` and `super uses`

Nine *services* stand for all that a program can reach outside of itself:

| Service | Stands for |
|---|---|
| `files` | files, directories and SQLite databases |
| `net` | sockets, name lookups, servers and database servers |
| `env` | arguments, environment variables and the working directory |
| `process` | other programs, signals and the end of this one |
| `clock` | the time, and waiting for it |
| `random` | random numbers of the system, new keys and salts |
| `console` | standard input and output, `print` and the terminal |
| `screen` | windows, their input, and sound |
| `native` | C libraries, raw memory and `host.…` calls outside of the standard library |

```super
use std.sys.fs.{fs_read_str}

#uses(files)
load(path: str) : str! => fs_read_str(path)

#uses()
double(x: i64) : i64 => x * 2
```

- The compiler works out what each function uses, through all that it calls, function values and methods of traits included. Nothing has to be declared for that: `super uses [PATH]` prints it for the functions of a file or Pod.
- `#uses(…)` before a function is a limit. If the function uses anything else, that is E0601, and the message shows the calls that lead there. `#uses()` allows nothing.
- A dependency in `Pod.toml` may use nothing unless its entry says so: `geo = { path = "../geo", uses = ["files"] }`. An update of a package that begins to open sockets does not compile. `super add` writes the list for a new dependency and prints it.
- What is found is the most that a function can do, not what each call does: `print` under a condition counts.

#### 7.3 Memory limits: `#memory`

```super
#memory(16 * len(xs) + 256)
doubled(xs: [i64]) : [i64] => xs.map(it * 2)
```

A call may have at most so many bytes in use at once, above what was there when it began. One that takes more ends the program with a panic that names the function, the limit and the bytes. The limit is an `i64` and may use the parameters; before `main` it covers the program. Native code compares the bytes themselves. In the VM values take more room, so it stops a call at 128 times the limit. `super verify` does not prove limits. `docs/MEMORY_MODEL.md` has the size of every kind of value, and the tests of the compiler fail when a value or a program takes over 10 % more than it says there.

Builtin diagnostic macros (always in scope, no `use`; documented in `std.core.macros`):

- `#todo` / `#todo("…")`: expand to `panic` with a not-yet-implemented message;
- `#unimplemented` / `#unimplemented("…")`: expand to `panic` for a deliberate unfinished path;
- `#unreachable` / `#unreachable("…")`: expand to `panic` for a branch that must never run;
- `#assert(cond)` / `#assert(cond, "…")`: panic when `cond` is false;
- `#dbg(expr)`: print `expr` then yield it.

`panic` / `panic <msg>` is an unrecoverable abort. It is distinct from `fail`, which produces a recoverable `T!` error for `or` / `or err`.

An invalid compile-time operation is E0501. Since the requested stable reference range in this release is E01xx–E04xx, E0501 is documented as an extension code and does not alter those ranges.

## 8. Pods and reproducibility

A **Pod** is a Super project unit. The canonical manifest is `Pod.toml` with a `[pod]` table. `Pod.toml` with `[pod]` is the only supported manifest. `kind` selects the project type:

| `kind` | Entry | Role |
|---|---|---|
| `bin` (default) | `src/main.sr` | Executable. `super install` ships it. |
| `lib` | `src/lib.sr` | Reusable library. Build emits without a process `main`. |
| `macro` | `src/macros.sr` (or `src/lib.sr`) | Distributable comptime macros and `+#` exports. |

```toml
[pod]
name = "orders"
version = "0.1.0"
kind = "bin"

[build]
profile = "dev"
backend = "c23"
mode = "aot"
# codegen-units = "incremental"   # default: per-TU .c + shared super_rt; use "single" for one giant .c
# keep-c = false                  # default: delete intermediate .c/.o after a successful link
# target = "native"
# targets = ["native", "wasm32-wasi", "aarch64-unknown-linux-gnu"]

# [registry]
# path = "~/.super/registry"      # local filesystem registry for `super publish` / version deps

[profile.test]
opt = "2"
lto = "off"
debug-info = true
fast-math = false

[profile.release]
opt = "3"
lto = "fat"
strip = true
fast-math = false
target-cpu = "native"

[target.wasm32-wasi]
cc = "zig"

[features]
default = ["tls"]
tls = []
full-io = ["tls"]

[dependencies]
geo = { path = "../geo" }
router = { git = "https://github.com/acme/router.git", tag = "v1.4.0" }
codec = { git = "https://gitlab.com/acme/codec.git", rev = "abc123" }
```

`super new` / `super init` write `Pod.toml` with `dev`, `test`, `release`, `size`, and `fast` tables. Flags `--bin` (default), `--lib`, and `--macro` set `kind` and scaffold the matching entry file. Commands that compile a Pod (`build`, `run`, `check`, `test`, `fetch`, `install`) walk upward for `Pod.toml`, apply it, and fetch every dependency it lists. A CLI flag overrides the matching key. `super install` forces the §6.2 release contract and copies only **bin** Pods onto `PATH`.

`[features]` maps each feature to the features it enables. `default` is the set
enabled when no feature-selection flag is present. `super build --features
tls,full-io` enables named features and their transitive entries;
`--all-features` enables every declared non-`default` feature; and
`--no-default-features` suppresses only the default set. Unknown feature names
are errors. Feature selection feeds `#cfg(feature = "name")` before imports and
macros are processed.

A workspace manifest names members and may omit `[pod]`:

```toml
[workspace]
members = ["app", "tool"]
```

`super install` and `super clean` from that directory act on every member. A directory of child Pods with no root manifest is the same kind of workspace. From inside one member, the nearest manifest wins.

Dependencies are path or Git dependencies. Git entries may select exactly one operational reference through `tag`, `branch`, or `rev`, which cannot begin with `-`; the resolver also accepts `github:owner/repo@tag` and `gitlab:owner/repo@tag` shorthand. Sources are cached under `~/.super/cache/git`.

`uses` in the entry of a dependency lists the services (§7.2) that it may use, itself and through what it depends on: `geo = { path = "../geo", uses = ["files", "net"] }`. Without it the dependency may use none (E0601).

Resolution is transitive and rejects dependency cycles. `Pod.lock` format version 1 records every Pod source and the resolved Git commit. Normal resolution honors locked commits; update fetches and repins. `super vendor` copies resolved Pods into `vendor/` without `.git` directories. Pod source is loaded from `src/` when present, otherwise from the dependency root. Macro Pods export comptime bindings with `+#NAME` and specialization functions such as `+add_n(#n: i64, x: i64)`; importers resolve them through ordinary `use`.

## 9. Standard library contracts

The Super standard library is **only** `stdlib/**/*.sr`. Runtime host builtins (`sys_*`, crypto, and IO kernels that `.sr` reaches via `host`) live in `crates/super-host` — there is no Rust crate named `super-std`. Embedding FFI stays in `crates/super-ffi`.

The 0.1.0 toolchain ships **341** .sr files under `stdlib/` (160 implementation modules, `stdlib/mod.sr`, plus law/proof sidecars). Vendor SaaS clients are **first-party Pods** under `pods/` (`kind = "lib"`), not stdlib modules. Individual implementation details may grow compatibly, but the following domain contracts are stable:

- `len(value)` and `value.len()` are the length of a value, in constant time.
  Arrays and collection values report element count; UTF-8 strings report byte
  count. `char_count(text)` reports Unicode scalar count. Public
  Type-prefixed or container-specific length aliases do not exist.
- HTTP's common path is typed route registration followed by
  `@app.serve(address)`. `ServeConfig` is a plain value that sets timeout,
  header/body, connection, buffer, and keep-alive limits, TLS files, and the
  number of workers. `App.serve` owns listener setup, SIGINT/SIGTERM (Windows:
  console event) notification, serving, cleanup, and graceful stop. Direct
  `Server`/`Notify` wiring remains the advanced path.
- One event loop owns all connections of a server, frames requests, and enforces
  deadlines and limits, under `super run` and in native binaries alike. Handlers
  run one after another and never wait for an idle or slow client. A handler
  returns `takeover(|conn| { … })` to own its connection (SSE, chunked streaming,
  WebSocket) beside the others; a panic there ends that connection only. A panic in
  any other handler ends the server. HTTPS
  needs a certificate and a key in `ServeConfig`, and no proxy.
- `req_client_ip(req)` is the address of the connection's other end. Only when that is
  an address or network given to `App.trust_proxies` does `X-Forwarded-For` count, up
  to the first address from the right that is no trusted proxy. The rate limiter counts
  by it, with a clock that cannot be set.
- The middleware of a group applies to a request when its path is in the group as
  written, after decoding `%` escapes, or after removing `.` and `..`.
- CORS credentials are allowed only for origins that the list names, never through
  `"*"`. The head of a request holds at most 64 KiB and 128 fields by default (431). A form (`application/x-www-form-urlencoded`) holds at most 10,000 fields (413).
- `ServeConfig.workers(n)` runs `n` copies of the program on one address (0 = one
  per CPU). Workers are processes: they share no memory.
- Before a server ends because a handler panicked, the client of that request gets 500
  and the clients whose requests wait get 503 with `Retry-After`. A worker is replaced.
  A server without workers is, too, when `ServeConfig.restart_on_crash()` says so;
  clients that connect in between wait for the new one.
- A request that has waited for a handler longer than `ServeConfig.queue_timeout`
  (10 seconds by default) gets 503 with `Retry-After` and is not handled.
- The HTTP client and `std.net.tls` always verify certificates. The client never
  follows a redirect from `https` to `http` and never sends `Authorization` or
  cookies set by the caller to another origin.

- `std.core`: strings, bytes, collections, regular expressions (alternatives, counted repetition, named and numbered groups that `captures` and `captures_all` read, replacement by a function (`replace_with`) or a template (`replace_template`); a search takes linear time, and what the engine cannot do is refused by `compile`), UUID, Unicode (UTF-8/graphemes/`wcwidth`), fixed-point `Decimal`, bitsets/Bloom filters, integers of 64 and 128 bits (`std.core.wide`), language traits (`Iterable` / `ParIterable` / `AssociativeReducer`), `std.core.reduce` witnesses, bounded caches, prefix maps and routing tables, fuzzy search and edit distances, graph algorithms, and estimates over streams (`std.core.sketch`); operations preserve explicit ownership and return optionals for searches that may fail.
- `std.core.tasks`: groups of tasks. `all`, `race`, `race_ok`, `within` (a time limit) and `limited` (at most `n` at once) take functions and give their results or the first error. A running task cannot be stopped from outside: what a group no longer needs runs on until it ends, or until it looks at the `Stop` of the group.
- `std.fmt`: JSON, CSV, TOML, YAML 1.2 (without anchors, tags, and complex keys), MessagePack, XML, binary encoding, compression/checksums, MIME, CBOR (RFC 8949, with the deterministic encoding), Snappy, CommonMark with tables and task lists to a tree or safe HTML, line and word differences with unified patches and three-way merges, and semantic versions with requirements; JSON decoding supports validation and path extraction without requiring a heap object tree.
- `std.sys`: path, CLI argv tokenizer, environment, raw filesystem/descriptors, processes (run to the end, or started beside the program with pipes, limits of time and signals), time, sync, signals, **epoll**, **io_uring**, calls of C libraries (`std.sys.ffi`: `dlopen`, functions with a declared signature, structs by layout, callbacks), raw memory by address and registers of devices (`std.sys.mem`), and files or shared memory mapped into the program (`std.sys.mmap`). Resource-owning operations expose explicit close/lifetime behavior.
- `std.io`: unified readiness (`std.io.poll`), ring buffers, buffered file readers/writers, stdio/console, sockets, tar/zip archives (paths that leave the archive are refused), directory walks with path patterns and `.gitignore` rules (`std.io.walk`), and changes of a tree (`std.io.watch`, by comparing it again and again). Prefer `std.io.poll` over raw epoll/uring.
- `std.net`: HTTP request/response/router/middleware, WebSocket framing, URL/IP, TCP/UDP, DNS, SSE, retry/circuit breaking, TLS 1.3 framing/ALPN/SNI, SMTP+STARTTLS, gRPC/HTTP2+Protobuf, QUIC framing, OAuth2/OIDC PKCE, rate limits (`std.net.ratelimit`), and JSON-RPC 2.0 without a transport (`std.net.jsonrpc`). Game-oriented UDP netcode lives in `std.game.netcode` (not `std.net`).
- `std.db`: database clients. `Sqlite` opens a file or memory; `Pg` and `Mysql` (which also speaks MariaDB) are connection pools; all three share `run`, `exec`, `query`, `query_one`, `value`, and `tx`, and take values as parameters. A connection returns to its pool without the settings, locks, variables and temporary tables of its last user: always after `session` and `tx`, and after a single statement whose text or result shows such a change (what a function of your own changes inside a plain `SELECT` needs a `session`). `Pg` adds COPY, LISTEN/NOTIFY, and serializable retries. `Redis` is a pool with pipelines, MULTI, and pub/sub; `ClickHouse` speaks HTTP with typed parameters. `std.db.migrate` runs each migration of a SQLite or PostgreSQL database in a transaction, records its checksum in `_super_migrations`, and refuses an applied migration that was edited. `std.db.sql` only writes SQL text. They work under `super run`, `super test` and in native binaries, which link the runtime library for them (§6.2). Vendor extras (Supabase, Neon, CockroachDB, MariaDB, Meilisearch) are Pods under `pods/`.
- `std.sec`: cryptographic helpers, encodings, JWT with HMAC or public keys, signatures with ECDSA, RSA and Ed25519 keys from PEM files, certificates and JSON Web Keys (`std.sec.sign`), pure-Super SHA-2, broader hashes, post-quantum/hybrid primitives, X.509/ASN.1, HOTP/TOTP, sign-in with passkeys (`std.sec.passkey`), Argon2id PHC strings, and the hash trees of RFC 6962 with inclusion and consistency proofs (`std.sec.merkle`). Contracts distinguish encoding from cryptographic authentication.
- `std.sec.secret` vs `std.sec.vault`: **secret** is process-local `Secret[T]` (Display/Debug redaction, zeroization, constant-time compare) plus an optional local AEAD **FileKeyring** for named Secrets (`open` reads the file or fails, `put` replaces it as a whole, only its owner can read it) — not a remote vault. **vault** is a vault inside of the program, in memory: versions, tokens and policies as a HashiCorp Vault server has them (`put_secret` / `get_secret`). **vault_client** talks to such a server. Public export names must not overlap (CI: `scripts/assert_secret_vault_names.py`).
- `std.datetime`: civil date/time, IANA TZ offsets, ISO 8601, calendar arithmetic (distinct from `std.sys.time` instants); `std.datetime.cron` for schedules in a time zone: five fields with lists, ranges, steps and names; when both day fields are restricted, a day that fits either counts; a malformed schedule is an error. `std.datetime.local` has the time zone of the system (`system_zone`), the zone files of the IANA database (`zone_load`) and rules such as `CET-1CEST,M3.5.0,M10.5.0/3`, worked out up to 2099.
- `std.html`: XSS-aware HTML builders (`std.html.core`), tolerant parse (`std.html.parse`), and **`std.html.template`** — Html/Text string templates with comptime diagnostics **T001–T004** and destination `TplWriter`.
- `std.math`: scalar math, algebraic traits, special functions, forward/reverse AD, optimization, ODE/quadrature, interpolation/polynomials, structured/sparse linear algebra (`when (a,b)` / `#symmetric`), random generators, noise, complex numbers, quaternions, statistics, geometry, FFT, whole numbers of any size (`std.math.bigint`), exact fractions (`std.math.rational`), and colors with their CSS texts, contrast and mixing (`std.math.color`).
- `std.data`: typed null-aware columns, Frame/LazyFrame analytics (filter, join, group_by, sort), expression/plan layers, and CSV/xlsx I/O via `std.fmt.xlsx`.
- `std.game`: sparse-set ECS, 2D physics, AI/pathfinding, app loop/input, assets, tilemaps, procedural audio, and UDP netcode. `std.game.fx` adds `Sprite` (a `Widget`), `Clip`, `Cue`, and `Mixer`. A sprite's `paint` is a `sprite x y w h name frame` display-list line. A cue's `play` is a `sound name gain` line. Neither opens a device.
- `std.ai`: generic OpenAI-compatible HTTP/SSE client (`std.ai.client`), local tensors (`std.ai.tensor`), and embedding/search helpers (`std.ai.embed`). Named vendor SDKs (OpenAI, Claude, Gemini, OpenRouter, DeepSeek, ElevenLabs, Seedance) are Pods under `pods/`.
- `std.diag`: test assertions, structured/redacted logging, counters/gauges/histograms, a micro-benchmark harness (`std.diag.bench`), files, clocks and randomness that a test controls (`std.diag.sim`), a check of every state that a design can reach (`std.diag.model`), and distributed tracing with W3C trace context and OTLP (`std.diag.trace`).
- `std.cli.cmd` (also `std.cli`, `std.clap`): structured commands, subcommands, help, and typed options. **Application code imports only this module** — it re-exports `cli_args`, `cli_parse`, and `CliArgs`. Parsing helpers use `std.core.str`, `std.core.collections`, and `std.sys.env`. The argv tokenizer implementation lives at `std.sys.cli` (alias `std.cli.args`) and is not an application import. Commands also cover count flags, subcommand aliases, conflict and requirement checks, help groups, author and after-help text, closest-name suggestions, and a bash completion word list.
- `std.tui`: a cell screen, layout, and widgets (block, paragraph, list, gauge, tabs, sparkline, table, word wrap, aligned text, scrollbar, bar chart). `Style` and `theme` name ink and paper. `layout_grid`, `tier`, and `reflow` place cells, including a stack when the terminal is narrow. Widgets are cut at the edges of their area, and control characters show as spaces. `mouse_parse` reads SGR mouse events (`down`, `up`, `drag`, `move`, `wheel`). Cells are dense integer planes from `std.core.collections`; text measurement uses `std.core.str` / `std.core.unicode`; gauges use `std.math.core`. The host diffs the previous frame into ANSI and owns the terminal.
- `std.gui`: a retained widget tree (column, row, panel, grid, scroll, label, text, button, input, check, list, slider, progress, tabs, and the controls in `std.gui.widgets`: toggle, checkbox, radio, dialog, field, toast, flash, shape, titlebar, chrome, badge). `custom` mounts a display list from `Widget.paint`. Each node carries color, type size, weight, alignment, tracking, padding, gap, grid span, and opacity. `theme` applies a palette. `tier` is compact below 480 pixels and wide at 960; a row stacks and a grid becomes one column on a compact window. `note` / `take` are the event queue. A click is a press and a release on the same control; closed dialogs and nodes of opacity 0 take neither clicks nor focus. Space and enter press the focused control, arrows move a list, tab strip or slider. Escape closes dialogs. Choosing a radio clears the other buttons in its group. `animate` / `frame` ease `x`, `y`, `w`, and `opacity`. `measure_text` is the calligraphy width. Layout stays in Super. Hits use `std.math.geom`. `paint` is the display list used by tests and by the canvas. `describe` is the widget document a desktop provider turns into real controls: GTK 4 on Linux (Wayland, then X11), Win32 on Windows, and Cocoa on macOS. `SUPER_GUI` may name `gtk`, `wayland`, `x11`, `win32`, `cocoa`, or `macos`; the host tries the remaining providers when the named one cannot open. `mirror` draws the same tree through `std.tui`. `run` paces frames with `std.sys.time` and polls `std.gui.window`. `SUPER_GUI=0`, `headless`, or `quiet` keeps tests off-screen. `SUPER_GUI=ppm` writes a PPM. `SUPER_GUI=1` or `native` opens the platform provider.
- `std.gui.widgets`: the `Widget` trait (`paint(self) : str`, `hit(self, x: i64, y: i64) : bool`, `measure(self, max_w: i64) : i64`) and the controls that declare it inline. `widget_hit` and `widget_measure` are the shared rectangle helpers. A program may declare `+Name: Widget` and pass `name.paint()` to `Gui.custom`.
- `std.gui.window`: native window open/poll host bindings (moved out of `std.sys` so `sys/` stays headless).

Short aliases such as `std.http`, `std.ecs`, `std.json`, `std.metrics`, and `std.linalg` resolve to their layered modules. Standard-library functions are ordinary Super declarations over host primitives, so they are visible to type checking, UFCS completion, tests, and C/JIT lowering.

### 9.1 First-party vendor Pods

The workspace root `pods/` directory holds distributable `lib` Pods that wrap hosted APIs while depending on `std.*`:

| Pod | Depends on (representative) |
| --- | --- |
| `openai`, `claude`, `gemini`, `openrouter`, `deepseek`, `elevenlabs`, `seedance` | `std.ai.client`, `std.net.http` |
| `supabase`, `neon` | `std.db.postgres`, `std.net.http`, `std.fmt.json` |
| `cockroachdb` | `std.db.postgres`, `std.db.migrate` |
| `mariadb` | `std.db.mysql` |
| `meilisearch` | `std.net.http`, `std.fmt.json` |

Each Pod has `Pod.toml` with `kind = "lib"`, entry `src/lib.sr`, and inline `test` blocks. A workspace `pods/Pod.toml` lists all members under `[workspace] members`.

### 9.2 Embedded MCP knowledge server

The toolchain ships an embedded Model Context Protocol server for coding agents:

```bash
super mcp
# shim: super-mcp  →  exec super mcp
```

Transport is **stdio**, newline-delimited JSON-RPC 2.0 (MCP protocol version `2024-11-05`). Content-Length framed requests are also accepted. The server advertises tools, resources, and prompts that describe the **current** Super version:

| Surface | Purpose |
| --- | --- |
| Tools | `super_overview`, `super_search`, `super_list_features` / `super_get_feature`, `super_list_algorithms` / `super_get_algorithm`, `super_list_examples` / `super_get_example`, `super_list_stdlib` / `super_get_stdlib`, `super_cheatsheet`, `super_cli_help`, `super_verify` |
| Resources | `super://overview`, `super://laws`, `super://feature/{id}`, `super://algorithm/{id}`, `super://example/{id}`, `super://stdlib/{path}` |
| Prompts | `learn-super`, `write-super`, `explore-stdlib` (law-guarded workflow: edit `*.proof.sr`, never `*.law.sr`; call `super_verify`) |

`super_get_stdlib` reads live `.sr` source and export lists when `SUPER_STDLIB` / `SUPER_STD` (or the installed `$SUPER_HOME/lib/stdlib`, default `~/.super/lib/stdlib`) resolves. This server is the authoritative in-tree synopsis of language features, example projects, algorithm sketches, and stdlib coverage for the installed toolchain. Implementation: `crates/super-mcp`.

### 9.3 Toolchain install layout

The public one-liner (`install.sh` on the GitHub Pages site / repository root) and `scripts/install.sh` / `make install` place the **language toolchain** outside `~/.cargo`. `install.sh` takes the bundle of the latest release; with `SUPER_REF=<branch or tag>` it builds that state from source:

| Path | Contents |
| --- | --- |
| `$SUPER_HOME/bin/super` | CLI (`super-lsp` / `super-mcp` are shims) |
| `$SUPER_HOME/lib/<target>/libsuper_rt.a` | Runtime library that `super build` links into programs which use host kernels, channels or tasks with I/O |
| `$SUPER_HOME/lib/stdlib/` | Standard library tree (`use std.*`) |
| `$SUPER_HOME/registry/` | Local Pod registry (`super publish`) |
| `$SUPER_HOME/cache/` | Git dependency cache |

`SUPER_HOME` defaults to `~/.super`. With `SUPER_USE_XDG=1`, it uses `$XDG_DATA_HOME/super`. Stdlib resolution order: `SUPER_STDLIB` / `SUPER_STD` → project `./stdlib` → `$SUPER_HOME/lib/stdlib` when `SUPER_HOME` is set → the library beside the compiler (`<bin>/../lib/stdlib`) → the copy embedded in the compiler. A library that another installation left in `~/.super` is not picked up, since it may belong to another version. Separately, `super install` for **application** bin Pods still prefers a user PATH directory (`~/.local/bin`, `~/bin`, or `~/.cargo/bin` when already on `PATH`).

### 9.4 Language server

`super lsp` speaks the Language Server Protocol over standard input and output. Positions count UTF-16 units. It offers:

| Request | Answer |
| --- | --- |
| Diagnostics | The errors and warnings of `super check` and `super lint` with their codes. An error in an imported file appears at the `use` that brings it in, with a link to the place. Texts of open files count before the files on disk |
| Hover, signature help, inlay hints | Types with sizes and offsets, documentation comments, parameters |
| Definition | Of variables, functions, types, type parameters, methods, fields and variants: in the file, in imported files and in the standard library |
| References, rename | Variables, functions, constants, states, types, type parameters and traits in all files of the Pod, inside text holes and in `.law.sr` / `.proof.sr` files too. A rename is analyzed before it is offered; one that would add an error is refused with the reason. Fields, methods, variants, types and constants of a type, and names of the standard library are refused |
| Completion, document symbols, semantic tokens | Names in scope, members of the receiver's type, exports, mutability |
| Formatting | The output of `super fmt` |
| Code lens | *Verify law* above each `#law` of the file (command `super.verifyLaw`) |

## 10. Diagnostics reference

Diagnostics are rendered in rustc-like form with a stable code, primary span, labels, and notes. The stable E01xx–E04xx reference is:

| Code | Class | Meaning and required correction |
|---|---|---|
| E0101 | Name | Undefined name or type, or a method that the receiver’s type does not have. Declare it, import it, or use the intended spelling. |
| E0102 | Name/module | Invalid import, unresolved module, lexical-scope violation, or a bare name that two imports export. |
| E0103 | Member | Unknown field of the receiver’s type, or a literal that names one. |
| E0104 | Visibility | Private field, function, constant or type used outside its module. |
| E0201 | Type | Two known types that cannot meet (§4.2); a wrong number of arguments; a missing field; a path without the declared result; a constant that breaks the condition of its type. |
| E0202 | Type/control | Optional or value error used without `or`, propagation, or handling. |
| E0203 | Type | A type header names an unknown trait, or a method is missing or does not match the trait signature (arity, `@`, parameter type, or return type); a type argument does not declare the trait that a type parameter asks for; a generic type with the wrong number of arguments, or without them; a call of a generic function that does not show for which type. |
| E0204 | Type | A method matches a language trait (`Display`, `Eq`, `Add`, …) but the type does not declare it, or a language-trait definition drifts from `std.core.traits`. |
| E0205 | Type | Ambiguous multiple dispatch: two or more `FuncFamily` / multi-`when` candidates remain and none dominates. |
| E0206 | Name/type | Defined twice: functions with the same parameter types and `@` marks, types, module values, fields, variants, parameters, or entries of a literal. |
| E0301 | Mutation | In-place mutation requires an `@` mutable borrow, and a constant is never changed. |
| E0302 | Concurrency | Two tasks capture the same variable with `@`, or a task changes a `state`, also through a function that it calls: it works on a copy (§3.10). |
| E0303 | Usage | Unused local variable; consume it or prefix an intentional placeholder with `_`. |
| E0304 | Usage | Unused parameter; use it or prefix it with `_`. |
| E0305 | Usage | Unused import/imported binding; remove or use it. |
| E0306 | Mutation | A change that would be lost: a function value or task changes its copy of a captured local, or the body of `for @xs` changes `xs` itself. |
| E0307 | Type | Warning: a call that may fail (`T!`) stands on a line of its own, so its error would go unnoticed. Handle it with `or`, or write `_ = …`. |
| E0308 | Type | Warning: a list of small numbers (`[u8]`, `[f32]`) is lent to a parameter without a type, `@xs`. That may take any number, so the whole list is converted before the call and back after it. Declare the parameter: `@xs: [u8]`. |
| E0309 | Type | `or` after a value that is never missing, as in `a == 1 or b == 2`: the right side would never be used. `\|\|` joins two conditions. |
| E0401 | Lifetime | The place of a `state` or another module binding (`@total`) is returned or stored; use its value. |

For completeness, E0001 denotes lexer/parser syntax errors and E0501 denotes compile-time/meta failures. Extension codes for law verification:

| Code | Class | Meaning |
|---|---|---|
| E0502 | Verify | `#law` falsified by a concrete run; the diagnostic includes the counterexample. |
| E0503 | Verify | Nothing was established: the law could not be run or reached no assertion, its preconditions were never met, a `#proof` lemma does not hold, a `#proof` names no law, or `--locked-laws` found drift. |
| E0504 | Verify | **LAW-BENCH-001**: `use host` / `host.` / host FFI found in a gated `benchmarks/**/*.sr` source. |
| E0601 | Services | A function uses more than its `#uses(…)` allows, or a dependency more than `uses` in `Pod.toml` (§7.2). |

`std.html.template` stable codes (never renumber once released):

| Code | Class | Meaning |
|---|---|---|
| T001 | Template | Template syntax error (unclosed tag, bad `#if`/`#for`, unknown filter, …). |
| T002 | Template | Unknown interpolation name or partial (when a known-name list is provided). |
| T003 | Template | Value is not renderable (needs `Display`, `Escaped`, `Raw`, `Js`, or `Css`). |
| T004 | Template | A place where escaping for Html is not enough: script or event attributes without `js`, styles without `css`, an attribute without quotes, inside a tag or its name, the scheme of an address, or a partial that is not placed between tags. `raw(x)` is taken everywhere. |

They sit outside the requested E01xx–E04xx semantic range.

## 11. Stage-1 verified standings (Protocol 2.1.0)

The suite under `benchmarks/` has twenty algorithms, each in Super and ten other languages. **LAW-BENCH-001** holds for it: the Super programs neither `use host` nor call host functions. Protocol **2.1.0** runs each program twice without counting it, then 30 times, alternating between the languages, and takes the median. The score is made of speed 40 %, memory 25 %, reliability 15 %, compile and run once 10 %, and lines of code 10 %.

**Verified standings (2026-12-31):**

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

Every program of every language passes (reliability 100). SuperJit is `super run --jit`: a cached C23 build, not the JIT of §6.3. In 13 of the twenty programs, SuperAot and Zig are within noise of each other on this busy machine; Super's median is the higher one in 19. The absolute times are in `docs/stage1_speed_walls.md`, everything else in **`docs/REPORT.md`** and **`docs/results.json`**, from which the website is generated.

## Appendix A. Representative program

```super
use std.net.http
use std.diag.metrics

+User = {
    id: i64
    name: str
    balance: f64 = 0.0

    discount(@self, percent: f64) : f64 {
        cut = self.balance * percent / 100.0
        self.balance -= cut
        self.balance
    }
}

#DEFAULT_PORT = 0x1f90
state requests = shared 0

+total_active(users) : f64 {
    total = 0.0
    for user in users { total += user.balance if user.balance > 0.0 }
    total
}

#post("/discount")
discount(req: http.Request) : http.Response! {
    body = req.json(User) or err {
        return http.bad_request(.{error: "{err}"})
    }
    remaining = @body.discount(10.0)
    @requests += 1
    http.ok(.{id: body.id, balance: remaining})
}

test "discount is in-place" {
    user = User{id: 7, name: "Amina", balance: 200.0}
    assert_eq(@user.discount(25.0), 150.0)
    assert_eq(user.balance, 150.0)
    assert_eq(#DEFAULT_PORT, 8080)
}
```

## Appendix B. Conformance checklist

A conformance suite should cover every radix and separator form; comments and doc comments; exports/private fields; structs, sums, inferred literals, and layouts; inline trait declarations and `E0203` for a missing method, a wrong arity, a wrong `@`, a wrong parameter type, and a wrong return type; `E0204` for an undeclared language-trait method and for a drifted core trait; `E0205`/`E0206` for ambiguous / duplicate `FuncFamily` overloads; `#symmetric` mirror synthesis; multi-subject `when (e1, e2, …)` dispatch over types, traits and sums; equivalent display, equality, and ordering of arrays, maps, and structs on the VM and the C23 backend; expression and block functions; UFCS and call punning; every loop and reduction spelling; `when` subject and multiplex forms; `ensure`; optionals/errors; tests/routes/state; compile-time bindings/loops/quotes/splices; Pod lock pinning (`Pod.toml` / `Pod.lock` (legacy `Super.toml` removed)); all stable diagnostic codes; scoped-stack rewind; `@` non-escape and cross-spawn rejection; equivalent checksums through VM, JIT, and C23 AOT; and scalar fallback equivalence for every optimization with SIMD or threads.

Stdlib conformance additionally requires:

- `find stdlib -name '*.sr' | wc -l` equals **341** (160 implementation modules + `mod.sr` + law/proof sidecars), with `stdlib/mod.sr` listing every importable module. `scripts/count_stdlib.py` must agree with this paragraph and the live tree (CI fails on mismatch).
- Raw OS polling resolves under `std.sys.epoll` / `std.sys.io_uring`; `std.io.poll` is the app-facing readiness loop.
- Windowing resolves under `std.gui.window`; game UDP netcode under `std.game.netcode`.
- Vendor AI/DB modules are absent from `stdlib/` and present as `pods/*/Pod.toml` lib Pods that `super check` / `super test` / `super build --release`.
- New open-standard modules (`std.net.tls`, `std.core.decimal`, `std.ai.tensor`, `std.fmt.yaml`, …) pass the same three backends without E01xx–E05xx diagnostics.
- `super mcp` (and the `super-mcp` shim) answers MCP `initialize` / `tools/list` / `tools/call` for overview, search, features, algorithms, examples, stdlib coverage, and `super_verify` / `super://laws` without leaving the installed toolchain.
- `#law` / `#proof` parse as meta-name attributes; `super verify` discharges them; E0502 fires on a falsified law and E0503 on anything that was not established; release `emit-c` / JIT / `.superb` contain **zero** law/proof symbols or bodies.
- Stdlib ships foundational `*.law.sr` / `*.proof.sr` for core reducer and JSON round-trip invariants.

## Module tiers (A2)

| Tier | Meaning | Examples |
|------|---------|----------|
| **kernel** | Required to build and run 0.1.0 programs | language + `std.core` / `std.fmt` / `std.io` / `std.net` (HTTP/TCP/UDP/URL) |
| **stable** | Supported stdlib with tests on VM+JIT+C23 | `std.sys`, `std.data`, `std.math` (non-crypto), `std.datetime`, `std.html`, `std.sec.csprng`, `std.fmt.protobuf` |
| **experimental** | Shipped in-tree; API may change; not required for 0.1.0 | `std.db`, self-rolled QUIC packet codec, `std.sec.pq`, Argon2id, WebAuthn helpers, SMT/law-proof **checker**, five-provider GUI, game engine |
| **out-of-tree** | First-party Pods under `pods/`, not stdlib | vendor SaaS clients |

Self-rolled cryptography is **never** labeled stable. Prefer OS CSPRNG (`std.sec.csprng`). TLS in `std.net.tls` and `std.net.http` is not self-rolled: it is the host's vetted library, available under `super run`, `super test` and in native binaries built with the runtime library (see `docs/reports/C6-tls-verification.md`).

## SIMD baseline (A6)

Vector instructions come from the C compiler behind the C23 backend, for the processor it is told to build for. The JIT (§6.3) emits scalar code only; on x86-64 it needs nothing beyond SSE2.

## Platform scope (B5)

Applications should prefer the portable `std.io.poll` façade. Its 0.1.0
platform layer selects Linux epoll with optional io_uring acceleration,
macOS/FreeBSD kqueue, or the documented Windows WSAPoll fallback.
`std.sys.epoll` and `std.sys.io_uring` remain Linux-specific modules and are
selected with `#cfg(target_os = "linux")`.

On Windows, the HTTP server waits on IOCP and `std.io.poll` on WSAPoll. CI runs
the tests of the host functions, the HTTP server (HTTPS, workers, restarts, stop
signals), the JIT, the language, the standard library, the examples and the pods on
Linux ARM64, macOS (x86-64 and ARM64) and Windows Server 2025; on FreeBSD the tests
of the server kernel and the JIT. The compiler written in Super
(`examples/43_super_in_super`; its `check`, `build`, `run`, `test`, `fmt`, `lint`, `doc`, `uses`, `bindgen`, `install`, `mcp`, `lsp` and the commands for Pods do what those of `super` do) is
tested on all of them. Which systems have the JIT is stated in §6.3.

Closing a listener, a socket or a UDP socket ends the calls that wait in it in other
tasks, on every system.

**Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.** Native binaries that
use the runtime library need `libsuper_rt.a` built for Windows.

## Laws and tests policy (B8)

Laws/proofs and tests are complementary. Every module that ships a `.law.sr` file must also keep at least one example `test` block exercising the same property on the real artifact (VM, JIT, and C23). CI fails when a law module lacks a paired example test. The proof **checker** remains experimental (A2); law/proof **files** stay in-tree.

## Law/proof coverage (B6)

All 160 modules of the standard library have laws. `docs/LAWS_STATUS.md` lists for every law file how many laws are proved for all inputs, executed (laws without parameters), proved up to a length (bounded), run on every input of a small range, or tested on samples, and which functions they call. More than half are proved, executed or bounded, and fewer than one in twenty is only tested. A law is proved when the solver can express its inputs, which holds for integers, floats, `bool` and structs of them; for lists and texts it holds up to a length, and those laws are `bounded`. `docs/law-mutation-report.md` measures how many deliberate faults in the library the laws notice.

## UFCS coherence (A9)

When a receiver type defines a method `m`, UFCS `recv.m(...)` binds that method even if a free function `m` is in scope. A library that later adds a method can change the meaning of existing call sites — the hazard example is `points.len` resolving to a new `Vec.len` method instead of a free `len`. Free functions remain reachable via qualified or bare calls without a receiver. Tooling may warn when a newly added method shadows a previously selected free UFCS target.

## Context-sensitive features (A10)

| Feature | Rationale |
|---------|-----------|
| Implicit `it` / `index` | Keeps `for` / `when` / pipeline bodies one expression; always rebound per construct |
| Implicit `err` in `or err` | Names the failed payload without a temporary |
| UFCS | Method discovery without importing every free function |
| Multiple dispatch ranks | Lets stdlib overload on sum tags / traits without open recursion |
| `sum` is an ordinary method | `rows.sum()` is a pipeline method; there is no `sum` keyword |
| Call punning with `.{}` | Inferred struct literals cut boilerplate when the type is known |
| Newline before `+`, `-`, `(` or `[` ends expressions | Keeps statement boundaries readable; continuation requires the operator at end of line |

## Pod source distribution and `.pod` format (D1–D5)

Pods are distributed as **source**, not binaries: monomorphization, comptime, and statically resolved traits require compiler-visible source (D1).

A `.pod` file is a **tar + zstd** archive (no custom magic; Zstandard magic `0xFD2FB528` identifies compression). The first tar entry must be `pod.manifest` (format version, name, version, Super version requirements). Archives are deterministic (sorted entries, normalized mtimes/owners), reject `..`, absolute paths, names with `\` or `:`, and links, and are refused when they have a file over 64 MiB, more than 100,000 files, or more than 512 MiB unpacked; no more than that is ever unpacked (D2). CLI: `super pod pack` / `super pod extract` / `super pod verify`.

`Pod.lock` records `content_hash = "sha256:…"` for packed archives; `super pod pack` writes it and `super pod verify` checks it (D3). `super pod pack` builds the archive, extracts into a clean tree, compiles, and runs the tests in the VM without the JIT, again with every function compiled at its first call, and checks the emitted C23 with `cc -fsyntax-only` before succeeding unless `--skip-gate` (D4). Naming is consistently `.pod` / `Pod.lock` (D5).
