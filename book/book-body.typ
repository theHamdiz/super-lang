
// Auto-generated from BOOK.md — helpers must live here (#include does not see outer #lets).
#let bolt-path = "assets/super-bolt.svg"
#let bolt(h: 8.5pt) = box(image(bolt-path, height: h), baseline: 0.18 * h)

#let prose(body) = block(width: 100%, above: 3pt, below: 8pt)[#body]

#let listing-gap() = v(3pt)


// Book tables — tuned column widths, tabular digits, tighter wrapping in numeric cells.
#let book-table(columns: (), stroke: none, fill: none, style: "default", ..cells) = block(
  breakable: true,
  width: 100%,
  above: 11pt,
  below: 18pt,
)[
  #set text(size: 8.55pt, hyphenate: true)
  #set par(justify: false, leading: 0.54em, spacing: 0.45em)
  #if style == "chapter" {
    show table.cell.where(x: 0): set text(size: 8.35pt, font: "JetBrains Mono")
    show table.cell.where(x: 1): set text(size: 8.45pt, weight: "medium")
    show table.cell.where(x: 2): set text(font: "JetBrains Mono", size: 6.65pt, hyphenate: false)
    show table.cell.where(x: 3): set text(size: 7.9pt, hyphenate: true)
  } else if style == "benchmark" {
    show table.cell.where(x: 0): set text(hyphenate: true, size: 8.35pt)
    show table.cell.where(x: 6): set text(
      font: "JetBrains Mono", size: 6.05pt, hyphenate: false, tracking: -0.35pt,
    )
    for col in range(1, 6) {
      show table.cell.where(x: col): set text(
        font: "JetBrains Mono", size: 7.45pt, hyphenate: false,
      )
    }
  } else {
    show table.cell.where(x: 0): set text(hyphenate: true, size: 8.45pt)
    for col in range(1, columns.len()) {
      show table.cell.where(x: col): set text(
        font: "JetBrains Mono", size: 7.55pt, hyphenate: false,
      )
    }
  }
  #table(
    columns: columns,
    stroke: stroke,
    inset: (x: 6pt, y: 4.5pt),
    fill: fill,
    ..cells,
  )
]

// Code / output panels. Only listings longer than one printed page are split at blank
// lines; each chunk is unbreakable. CONTINUED appears only on chunk 2+ of those splits.
#let panel(raws, lang: "code", lead: none, terminal: false) = {
  let n = raws.len()
  for (i, r) in raws.enumerate() {
    let first = i == 0
    let last = i == n - 1
    let cont = not first
    let edge = if terminal { 0.55pt + rgb("#cfd8e3") } else { 0.6pt + rgb("#243140") }
    let inner = block(
      breakable: false,
      width: 100%,
      fill: if terminal { rgb("#f4f6f8") } else { rgb("#0e151d") },
      radius: (top: if first { 4pt } else { 0pt }, bottom: if last { 4pt } else { 0pt }),
      inset: (x: 9pt, top: if first { 7pt } else if cont { 5pt } else { 4pt }, bottom: if last { 7pt } else { 4pt }),
      stroke: (
        left: edge, right: edge,
        top: if first { edge } else { none },
        bottom: if last { edge } else { none },
      ),
    )[
      #set par(justify: false)
      #if terminal {
        set text(font: "JetBrains Mono", size: 8.15pt, fill: rgb("#1a2330"), weight: "regular")
        set par(leading: 0.56em)
        if first {
          text(size: 6.6pt, fill: rgb("#5a6a7a"), weight: "bold", tracking: 1.1pt)[OUTPUT]
          v(2pt)
        } else {
          text(size: 6.35pt, fill: rgb("#8a97a6"), weight: "bold", tracking: 1pt)[OUTPUT · CONTINUED]
          v(2pt)
        }
        r
      } else {
        set text(font: "JetBrains Mono", size: 8.25pt, fill: rgb("#e8eef5"), weight: "regular")
        set par(leading: 0.58em)
        if first {
          text(size: 6.8pt, fill: rgb("#7f93a8"), weight: "bold", tracking: 1.1pt)[
            #if lang == "super" { bolt(h: 8pt); h(3pt) }#upper(lang)
          ]
          v(3pt)
        } else {
          text(size: 6.5pt, fill: rgb("#607080"), weight: "bold", tracking: 1pt)[
            #if lang == "super" { bolt(h: 7.5pt); h(3pt) }#upper(lang) · CONTINUED
          ]
          v(2pt)
        }
        r
      }
    ]
    let blk = block(
      breakable: false,
      width: 100%,
      above: if first { if terminal { 5pt } else { 7pt } } else { 0pt },
      below: if last { if terminal { 9pt } else { 11pt } } else { 0pt },
    )[#inner]
    if first and lead != none {
      block(breakable: false, width: 100%, above: 5pt, below: 3pt)[#lead #blk]
    } else { blk }
  }
}

#let listing(raws, lang: "code", lead: none) = panel(raws, lang: lang, lead: lead)
#let terminal(raws, lead: none) = panel(raws, lead: lead, terminal: true)

// Short recipe: lead-in sentence + code (+ output) kept on one page.
#let recipe(body) = block(breakable: false, width: 100%, above: 5pt, below: 12pt)[#body]

#let key-ideas = (
  ([Iteration is `for`], [One loop keyword covers ranges, lists, maps, text and anything with `next`.]),
  ([Mutation is `@`], [What a call may change is marked where it is declared and where it is called.]),
  ([Parallelism is `for parallel`], [Fan-out is written in the language; the runtime supplies the threads.]),
  ([No collector, no `free`], [The compiler knows who holds a value; it is freed when the last holder goes away.]),
  ([One semantics, three paths], [The VM, its JIT and the native binary give the same results, checked by one test suite.]),
  ([Immutable by default], [Bindings are local and fixed; `+` is the only way to export.]),
  ([`?` and `!`], [Optionals and value errors are types; `or` handles both inline.]),
  ([UFCS and `it`], [`x.f(y)` is `f(x, y)`; pipelines read left to right with an implicit `it`.]),
  ([Tests ship in the file], [`test` blocks see private items and vanish from release builds.]),
  ([Structs are flat], [Named records are C-ABI value layouts; sum types are compact tags.]),
)

#let ce-accent = rgb("#0d9488")
#let ce-muted = rgb("#5a6a7a")
#let ce-body = rgb("#3b4a5a")
#let ce-rule = rgb("#d7dee7")
#let ce-card = rgb("#f1f6f6")
#let ce-gloss = rgb("#f4f7f9")
#let ce-tease = rgb("#e8f7f5")
#let ce-tease-edge = rgb("#b8ddd8")
#let ce-motif-a = rgb("#f3f8f8")
#let ce-motif-b = rgb("#fafbfc")
#let ce-motif-edge = rgb("#d0ddd8")
#let ce-idea-bg = rgb("#ffffffaa")
#let ce-card-edge = rgb("#cfdcdc")

// One full-width row per term. Definitions are one sentence so they do not
// wrap into the neighboring entry.
#let gloss-terms = (
  ([\@], [In-place write on a parameter, a field, or a loop element.]),
  ([for], [One loop for a range, an array, or a pipeline. #raw("#for") runs at compile time.]),
  ([? !], [An optional and a value error. The caller handles both.]),
  ([or], [Recovers in line from a missing value or a failed call.]),
  ([+], [Exports the next declaration. There is no export list.]),
  ([stack], [A scope bumps a cursor, then rewinds that region in one store.]),
  ([#raw("#size")], [Compile-time check that a struct keeps its C layout.]),
  ([shared], [A counter or flag that parallel work updates without a lock.]),
  ([UFCS], [A method call is the same function with the value first.]),
  ([test], [A test sees private items and is omitted from a release build.]),
)

// Decorative closing band — height scales with leftover space (capped).
#let bolt-band(h: 36pt) = block(
  breakable: false,
  width: 100%,
  height: h,
  fill: rgb("#0e151d"),
  radius: 4pt,
  inset: (x: 12pt, y: calc.max(7pt, (h - 22pt) / 2)),
)[
  #grid(
    columns: (1fr, auto),
    column-gutter: 8pt,
    align: (left + horizon, right + horizon),
    [
      #set text(font: "JetBrains Mono", size: calc.min(9pt, 7pt + h * 0.08), fill: rgb("#2dd4bf"))
      Iteration is for · Mutation is \@ · Parallelism is par
      #v(if h > 40pt { 3pt } else { 1pt })
      #set text(size: calc.min(8pt, 6.8pt + h * 0.05), fill: rgb("#7f93a8"))
      Super 0.1.0 — no garbage collector · JIT · C23 AOT
    ],
    image(bolt-path, height: calc.min(20pt, h - 8pt)),
  )
]

// Closing band: natural height only — never a fixed box that can paint over prose.
#let part-end-cards(k, n-ideas, map-shown, sec-shown, sec-more, gloss-n) = block(
  breakable: false,
  width: 100%,
)[
  #block(width: 100%, fill: ce-card, radius: 4pt,
        stroke: (left: 2.4pt + ce-accent, rest: 0.5pt + ce-card-edge),
        inset: (x: 11pt, y: 7pt))[
    #set par(justify: false, leading: 0.5em)
    #text(size: 7.3pt, weight: "bold", fill: ce-accent, tracking: 1.3pt)[
      #bolt(h: 8pt)#h(4pt)KEY IDEAS TO CARRY FORWARD
    ]
    #v(2pt)
    #for i in range(n-ideas) {
      let idea = key-ideas.at(calc.rem(k * 2 + i, key-ideas.len()))
      block(above: if i == 0 { 1pt } else { 5pt })[
        #text(size: 8.6pt, weight: "semibold", fill: ce-accent)[#idea.at(0)]
        #v(1pt)
        #set par(justify: false, leading: 0.55em)
        #set text(hyphenate: false)
        #text(size: 8.2pt, fill: ce-body)[#idea.at(1)]
      ]
    }
  ]
  #if map-shown.len() > 0 or sec-shown.len() > 0 or gloss-n > 0 {
    v(5pt)
  }
  #if map-shown.len() > 0 {
    block(width: 100%, inset: (x: 2pt))[
      #text(size: 7.2pt, weight: "bold", fill: ce-muted, tracking: 1.2pt)[WHAT THIS BOOK COVERS]
      #v(2pt)
      #line(length: 100%, stroke: 0.45pt + ce-rule)
      #v(2pt)
      #set text(size: 8.05pt)
      #for p in map-shown [
        #link(p.location())[
          #grid(columns: (1fr, auto), column-gutter: 6pt,
            text(p.body), text(fill: ce-muted)[#counter(page).at(p.location()).first()])
        ]
        #v(2.5pt)
      ]
    ]
    v(4pt)
  } else if sec-shown.len() > 0 {
    block(width: 100%, inset: (x: 2pt))[
      #text(size: 7.2pt, weight: "bold", fill: ce-muted, tracking: 1.2pt)[IN THIS PART]
      #v(2pt)
      #line(length: 100%, stroke: 0.45pt + ce-rule)
      #v(2pt)
      #set text(size: 8.05pt)
      #grid(
        columns: (1fr, 1fr),
        column-gutter: 10pt,
        row-gutter: 4pt,
        ..sec-shown.map(sec => link(sec.location())[
          #box(width: 100%)[#sec.body #h(1fr) #text(fill: ce-muted)[#counter(page).at(sec.location()).first()]]
        ]),
      )
      #if sec-more > 0 [#v(1pt) #text(fill: ce-muted, size: 7.8pt)[… #sec-more more]]
    ]
    v(4pt)
  }
  #if gloss-n > 0 {
    block(width: 100%, fill: ce-gloss, radius: 3pt,
          stroke: 0.45pt + ce-rule, inset: (x: 10pt, y: 7pt))[
      #text(size: 7.1pt, weight: "bold", fill: ce-muted, tracking: 1.1pt)[QUICK GLOSSARY]
      #v(4pt)
      #for i in range(gloss-n) {
        let g = gloss-terms.at(calc.rem(k * 2 + i, gloss-terms.len()))
        block(
          width: 100%,
          inset: (y: 3.4pt),
          stroke: (top: if i == 0 { 0.45pt + ce-rule } else { none }, bottom: 0.4pt + ce-rule),
        )[
          #grid(
            columns: (46pt, 1fr),
            column-gutter: 10pt,
            align: (left + horizon, left + horizon),
            text(font: "JetBrains Mono", size: 8.3pt, weight: "semibold", fill: ce-accent, hyphenate: false)[#g.at(0)],
            {
              set par(justify: false, leading: 0.42em)
              set text(size: 8.25pt, fill: ce-body, hyphenate: false)
              g.at(1)
            },
          )
        ]
      }
    ]
  }
]

#let part-end-foot(has-teaser, next-part) = block(breakable: false, width: 100%)[
  #if has-teaser {
    block(width: 100%, fill: ce-tease, radius: 3pt,
          stroke: (left: 2pt + ce-accent, rest: 0.45pt + ce-tease-edge),
          inset: (x: 10pt, y: 5pt))[
      #text(size: 6.9pt, weight: "bold", fill: ce-accent, tracking: 1pt)[UP NEXT]
      #v(1pt)
      #link(next-part.location())[
        #text(size: 9pt, weight: "semibold")[#next-part.body]
        #h(1fr)
        #text(size: 7.8pt, fill: ce-muted)[p. #counter(page).at(next-part.location()).first()]
      ]
    ]
    v(5pt)
  }
  #bolt-band(h: 42pt)
]

#let part-end-estimate(n-ideas, map-n, sec-n, gloss-n, has-teaser) = {
  let ideas = 52pt + n-ideas * 34pt
  let map = if map-n > 0 { 36pt + map-n * 18pt } else { 0pt }
  let secs = if sec-n > 0 { 42pt + calc.ceil(sec-n / 2) * 20pt } else { 0pt }
  let gloss = if gloss-n > 0 { 28pt + gloss-n * 20pt } else { 0pt }
  let teaser = if has-teaser { 44pt } else { 0pt }
  ideas + map + secs + gloss + teaser + 58pt + 40pt
}

#let part-end-band(k) = context {
  let pos = locate(label("part-end-" + str(k))).position()
  if pos.y < 14mm { return }

  let parts-before = query(heading.where(level: 1).before(here()))
  let parts-after = query(heading.where(level: 1).after(here()))
  let cur = if parts-before.len() > 0 { parts-before.last() } else { none }
  let secs = if cur != none {
    query(heading.where(level: 2).after(cur.location()).before(here()))
  } else { () }

  let has-teaser = parts-after.len() > 0
  let next-part = if has-teaser { parts-after.first() } else { none }
  let map-shown = if k == 0 and parts-after.len() > 0 {
    parts-after.slice(0, calc.min(5, parts-after.len()))
  } else { () }

  let n-ideas-want = if k == 0 { 3 } else { 4 }
  let sec-cap = if map-shown.len() == 0 and secs.len() > 0 {
    calc.min(secs.len(), 6)
  } else { 0 }
  let sec-shown-want = if sec-cap > 0 { secs.slice(0, sec-cap) } else { () }
  let sec-more-want = if sec-cap > 0 { secs.len() - sec-cap } else { 0 }
  let gloss-want = if map-shown.len() == 0 and sec-shown-want.len() == 0 { 4 } else if sec-shown-want.len() == 0 { 2 } else { 0 }

  let rem0 = page.height - page.margin.bottom - pos.y - 20pt
  let compact = rem0 < part-end-estimate(n-ideas-want, 0, 0, 0, has-teaser)
  let trim = not compact and rem0 < part-end-estimate(n-ideas-want, map-shown.len(), sec-shown-want.len(), gloss-want, has-teaser)
  let n-ideas = if compact { calc.min(n-ideas-want, 3) } else { n-ideas-want }
  let map-final = if compact { () } else if trim and map-shown.len() > 3 { map-shown.slice(0, 3) } else { map-shown }
  let sec-shown = if compact { () } else if trim and sec-shown-want.len() > 4 { secs.slice(0, 4) } else { sec-shown-want }
  let sec-more = if compact { 0 } else if trim and sec-shown-want.len() > 4 { secs.len() - 4 } else { sec-more-want }
  let gloss-n = if compact { 0 } else if trim and gloss-want > 2 { 2 } else { gloss-want }

  let band-body = stack(
    spacing: 6pt,
    part-end-cards(k, n-ideas, map-final, sec-shown, sec-more, gloss-n),
    part-end-foot(has-teaser, next-part),
  )
  let band-h = measure(band-body).height
  let rem1 = page.height - page.margin.bottom - pos.y - 20pt
  if rem1 < band-h + 24pt {
    pagebreak(weak: false)
  }

  // Always flow after prose; pagebreak guarantees the unbreakable band fits without painting upward.
  block(breakable: false, width: 100%, above: 12pt, below: 4pt)[#band-body]
}

// Where the text before the band ends. The band cannot ask for its own place: a page break
// that depends on it would move it.
#let part-end(k) = {
  block(height: 0pt, above: 0pt, below: 0pt)[#metadata(k) #label("part-end-" + str(k))]
  part-end-band(k)
}

#prose[This book teaches Super 0.1.0 with complete programs: it shows them, runs them and explains what they do. Part I is about the ideas behind the language, above all who owns a value and how `@` changes one in place. Part II goes through the whole language, one topic per chapter. Part III is a cookbook for the standard library, Part IV reads ten benchmark programs and the C that comes out of them, Part V walks through ten larger projects, and Part VI is the reference.]

#prose[*Which document to read.* #link("https://github.com/theHamdiz/super-lang/blob/main/QUICKSTART.md")[`QUICKSTART.md`] is the short field guide. This book is the slow companion that explains the reasons. #link("https://github.com/theHamdiz/super-lang/blob/main/SPECIFICATION.md")[`SPECIFICATION.md`] has the exact rules.]

#prose[*About the listings.* A listing with a `main` is a complete program, and the output shown under it is what the program printed. Every other listing compiles as it stands: it declares or imports every name that it uses. A few programs have two files. Their first line is then a comment with the names, such as `// main.sr, next to models.sr`. Listings that show a mistake begin with a comment such as `// super check: error[E0101]: …`, and the compiler's message follows. Two things are left out of that output: the progress lines that `super` prints while it works, and the directory in front of the file name. Save a listing as `name.sr` and try it:]

#recipe[#listing(lang: "bash", (```bash
super check name.sr
super run name.sr
super test name.sr
```,))]

#prose[Standard-library modules are imported by their full path: `use std.core.str`, `use std.math.core`, `use std.sys.time`. Short aliases such as `use std.str` still work, but new code should use the full path. A few words are reserved and cannot be names of variables: `state`, `shared`, `scope`, `spawn` and the other keywords in the specification. That is why some listings say `stage` where you might expect `state`.]

#part-end(0)

= Part I — Why Super Exists and How It Treats Memory

== 1. Why Super exists

#prose[Super is a small language for programs that should be short to write, easy to review and fast to run: backends and APIs, command-line tools, games, and scripts inside a host program. There is no `fn`, no `let` and no semicolon, and you write a type only where the compiler cannot know it or where it helps the reader.]

#prose[What you can count on:]

- *Types are checked before the program runs.* Two known types that cannot meet are an error. Most types are inferred.
- *Memory needs no attention.* Every value has an owner, and the compiler decides where it is released. There is no garbage collector, and there is nothing to free. Chapter 2 explains this.
- *Changes are visible.* A function can change a variable of its caller only through `@`, and the call has to say `@` too. Chapter 3 is about that.
- *Absent values and errors are part of the type.* `T?` may be `none`, `T!` may be an error, and neither passes for a plain `T`.
- *One program, two ways to run it.* `super run` executes it in a virtual machine that compiles hot number code to machine code on the way. `super build` translates it to C23 and calls the C compiler of your system. Both are meant to print the same and to end the same way, and the test suite compares them.
- *The tools come with it.* Tests, a formatter, a linter, a language server, documentation, packages and a checker for laws (Part VI) are commands of the one `super` program.

#prose[If you come from another language, this is what Super does not have: no classes or inheritance, no exceptions, no lifetimes to write, and no `unsafe`.]

#prose[Here is a whole module with its test:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run hello.sr
Hello, Amina! from Super
```,))]

#prose[`+` exports `greet`; `suffix` is private to the module, but its tests may use it. `=>` gives a function whose body is one expression. `{name}` inside a text puts the value there. A `test` block is part of the language, so `super test hello.sr` finds it without a framework.]

#prose[And here is a program that works with many numbers:]

#recipe[#listing(lang: "super", (```super
+N = 1024

+square(x: i64) => x * x

+main() {
    xs = [0; N]
    par i in 0..N { xs[i] = square(i) }
    total = xs.sum()
    print("CHECKSUM={total}")
}
```,))
#terminal((```text
$ super run squares.sr
CHECKSUM=357389824
```,))]

#prose[`par` says that the rounds of the loop do not depend on each other, so a native build may spread them over the processor's cores. `xs.sum()` adds up the array. The benchmark programs in this book print a line such as `CHECKSUM=…`, so that a fast result can be compared with a correct one.]

#prose[These are the forms you will see most. Part II explains each of them.]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Form],
  [Meaning],
  [`x = 1`, `port: u16 = 8080`],
  [a binding, without and with a type],
  [`+name`],
  [exports a declaration of the module],
  [`for xs { … it … }`],
  [a loop; `it` is the element and `index` its position],
  [`for @xs { it += 1 }`],
  [a loop that changes the elements],
  [`par i in 0..n { … }`],
  [a loop whose rounds may run at the same time],
  [`xs.keep(it > 0).map(it * 2).sum()`],
  [a pipeline over the elements],
  [`value.f(a)`],
  [the method `f` of the value, or else the function call `f(value, a)`],
  [`@value.f(a)`],
  [the same, for a method that changes the value],
  [`find(id) or fallback`],
  [the value, or the fallback if there is none],
  [`ensure ok else { return }`],
  [leaves when the condition is false],
  [`when s { … }`],
  [picks the first arm that matches],
  [`.{id, name}`],
  [builds the struct that is expected at this place],
  [`{id, name: label} = user`],
  [takes fields out of a value: `id` and `label`],
  [`"{total}"`],
  [text with a value in it],
  [`Month = i64 where 1 <= it && it <= 12`],
  [a type with a condition on its values],
  [`#SIZE = 8 * 8`],
  [computed while the program is compiled],
  [`spawn f(x)`, `await task`],
  [starts work beside the rest, and waits for it],
)

== 2. Who owns a value

#prose[A program that makes texts, lists and maps needs memory for them, and that memory has to be given back when nobody needs it any more. Languages solve this in one of three ways. In some, the programmer gives memory back by hand, and a mistake crashes the program or corrupts its data. In others, a \*garbage collector\* searches from time to time for memory that nothing refers to. Super uses the third way: every value has an *owner*, and the compiler works out from the source where the owner is done.]

=== Variables hold values

#prose[A variable, a field of a struct, an element of an array, an entry of a map: each of them \*holds\* a value and owns it. Two variables never share one value in a way that you could notice:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run values.sr
a = ["ann", "bob"]
b = ["eve", "bob"]
a = ["ann", "bob"]
red.members = ["ann", "bob", "kim"]
```,))

#prose[`b = a` gives `b` the same list, and from then on the two lead separate lives. The same is true of a list inside a struct, of a slice `a[0..1]`, of what you send through a channel, and of what a function returns. You can hand any value to any part of the program without asking who else might change it.]

=== When something is copied

#prose[That sounds as if Super copied all the time. It does not. The compiler knows every use of a variable, and three cases follow from that:]

- *The last use moves the value.* If `a` is never used after `red = Team{…, members: a}`, the list goes from `a` to the field, and there is still only one holder.
- *A second holder shares the value.* If `a` is used again, both refer to one block of memory, and the block counts its holders.
- *Writing copies only while somebody else holds the value.* Before `b[0] = "eve"`, the list has two holders, so `b` first gets a list of its own. After that `b` is the only holder, and further writes change it in place.

#prose[So a loop that pushes a million elements onto a list does not copy the list in each round. This one does, because `snapshots` holds on to every earlier version:]

#recipe[#listing(lang: "super", (```super
+main() {
    log = []
    snapshots = []
    for 0..3 {
        @log.push(it)
        @snapshots.push(log)
    }
    print(snapshots)
}
```,))
#terminal((```text
$ super run snapshots.sr
[[0], [0, 1], [0, 1, 2]]
```,))]

#prose[That is what the program asks for, and it is the kind of place to look at when a loop is slower than you expect: is an older version of the value still held somewhere?]

=== When memory is given back

#prose[Memory is released when its last holder is done: when a variable gets a new value, when the block in which it lives ends, at the end of each round of a loop. Nothing collects garbage later, and the program never pauses for it.]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run window_sum.sr
total=195840
```,))

#prose[Each round makes an array of 256 numbers and lets go of it at the end of the round, so the program needs memory for one such array, however many rounds it runs. (`scope` is not needed for that; the braces of the loop are enough. Its real use is waiting for tasks, see Chapter 14.)]

#prose[Counting holders has a known weakness: two values that contain each other would keep each other alive for ever. In Super that cannot happen. Only the sole holder of a value may write to it, and a value that you are about to store into itself has a second holder, so the write goes to a copy:]

#recipe[#listing(lang: "super", (```super
+main() {
    m = {name: "root"}
    m["self"] = m
    print(m)
}
```,))
#terminal((```text
$ super run self.sr
{name: "root", self: {name: "root"}}
```,))]

#prose[The map holds its earlier version, not itself.]

=== Functions, `state`, and things that are not memory

#prose[A function \*borrows\* its arguments: the caller keeps them, and they stay alive while the function runs. A function returns a value that the caller then owns. There is nothing to annotate, and you may return everything you can make, also a slice of a local array.]

#prose[What should outlive all functions goes into `state`, a variable of the module that its functions may change:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run visits.sr
visits: 2
```,))]

#prose[A file, a socket or a database connection is more than memory. The module that opens it says how to close it, usually with a `close` method.]

=== Servers

#prose[A server does the same work again and again: a request comes in, texts and lists are made for it, and after the response none of them is needed. A native server uses that. It puts what a request makes into one region of memory, called an \*arena\*, and empties the whole region when the request ends. A second arena does the same for each connection. What has to live longer, such as an entry you add to a `state` map, is copied out first.]

#prose[You cannot see any of this from a program; the rules of this chapter hold unchanged. It only makes a native server cheaper: once a connection is open, answering a simple request takes no heap allocation at all, which a test of the repository checks. The virtual machine has no arenas and releases value by value.]

=== If you come from another language

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [You know],
  [In Super],
  [Python, JavaScript, Java, Go: names refer to objects, a collector cleans up],
  [`b = a` behaves like a copy. To change the caller's variable, use `@`.],
  [C: `malloc` and `free`, pointers],
  [No pointers and no `free`. A function returns arrays and structs by value.],
  [Rust: moves, borrows, lifetimes],
  [Using a value after it was given away is fine; it is then shared, and copied if one side writes. No lifetimes, and `@` is the only borrow that can change something.],
)

#prose[#link("https://github.com/theHamdiz/super-lang/blob/main/docs/MEMORY_MODEL.md")[`docs/MEMORY_MODEL.md`] describes how the compiler and the generated C carry this out.]

== 3. `@`: changing a value in place

#prose[If every variable has its own value, how can a function change something for its caller? It takes the \*place\* instead of the value. The parameter is marked with `@`, and so is the argument:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run rename.sr
inside: ["zoe", "bob"]
after rename: ["ann", "bob"]
after rename_in_place: ["zoe", "bob"]
```,))]

#prose[`rename` changes its own copy, and the caller never sees it. `rename_in_place` works on the caller's variable.]

#prose[Methods work the same way. `self` is the value, `@self` is the place it is stored in:]

#recipe[#terminal((```text
discount(@self, percent: f64)       declares: I change this account
remaining = @acct.discount(10.0)    says: acct changes here
```,))]

#prose[If the call leaves out the `@`, the program does not compile:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super check discount_broken.sr
error[E0301]: cannot mutate without `@`
  --> discount_broken.sr:14:17
   |
14 |     remaining = acct.discount(10.0)
   |                 ^^^^
   = help: prefix the in-place argument with `@`, e.g. `@u.discount(...)`
```,))

#prose[With the `@` it does:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run discount_fixed.sr
remaining=180 stored=180
```,))

#prose[Why write it twice? The second `@` is for the reader. Whoever sees `@acct.discount(10.0)` knows that `acct` may change in this line, and whoever sees a call without `@` knows that the call leaves its arguments alone.]

#prose[A few rules follow from "a place, for the length of one call":]

- *It must be a place*: a variable, a field or an element. `@team.members.push("kim")` and `@cells[i].grow(2)` are fine. The result of a call is not a place (E0301).
- *It cannot be kept.* A function cannot return `@total` of a `state`, or store it in a struct (E0401, Chapter 12).
- *It is read last.* In `@xs.push(@xs.pop() or 0)` the inner call runs first, and the outer one pushes onto the list that `pop` left behind.
- *It is not needed for assignments.* `acct.balance = 0.0`, `xs[2] = 7` and `n += 1` write to what the function itself holds.

=== Two arrays and one loop

#prose[`@` also tells the C compiler something. While a call runs, nobody else changes the array it got with `@`. So where the types are known, the native build passes such an array as `restrict`, and the C compiler may load, compute and store several numbers with one instruction. You write the plain loop and mark what changes:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run axpy.sr
total=5120
```,))

#prose[`#simd` is optional. It asks the compiler to refuse the loop (E0501) if it contains something that never runs side by side: an early exit, a loop inside, a task, or new text. It does not check whether one round reads what another one wrote; that stays your responsibility, and the result is computed in order either way. The vector instructions themselves come from the C compiler; the virtual machine computes one element at a time.]

#prose[When each cell is computed from its neighbours, read from one array and write to another, and then exchange the two. `a, b = b, a` works out both values before it stores either:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run diffuse.sr
1 2 3 2 1
mass=9
```,))

#prose[If you write `smooth(a, @a)` by mistake, the result is still what the source says: `src` is the value `a` had when the call began, so `dst` gets an array of its own to write to. Using one array twice costs a copy here, never a wrong number.]

== 4. One small program, start to finish

#prose[This program fills an array with a million numbers, multiplies them in a function, and prints the sum:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run task_super.sr
CHECKSUM=148500000
```,))]

#prose[What happens to the array? `main` makes it and owns it. `scale` gets the place `xs` for the length of the call and writes into it. `xs.sum()` is the last use, and after it the array is released.]

#prose[The same file as a native program:]

#recipe[#listing(lang: "bash", (```bash
super build --release task_super.sr -o task
./task
```,))]

#prose[It prints the same line. `super emit-c --release task_super.sr -o task.c` writes the C instead, where `scale` begins like this:]

#recipe[#listing(lang: "c", (```c
static void super_u_scale_2(int64_t *restrict l0_ai, int64_t l0_ai_n, int64_t l1_i) {
```,))]

#prose[The array has become a plain `int64_t` pointer with a length.]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Question],
  [Answer in this program],
  [Who frees the array?],
  [Nobody has to: `xs` owns it, and the compiler releases it after its last use.],
  [Where is it changed?],
  [Where `xs[i] = …` stands, and in the call with `@xs`.],
  [How are the million numbers stored?],
  [As 64-bit integers next to each other, without a tag per element.],
  [Is each access checked?],
  [Yes, unless the compiler can show that the index is in range.],
)

== 5. The 0.1.0 benchmark standings

#prose[The repository contains twenty programs, each written with the same algorithm in Super and in nine other languages (`benchmarks/`). All versions have to print the same checksum. The results were measured once, on one Linux machine with 32 threads, and are frozen since then; they describe that machine and the compiler of that day.]

#prose[*Protocol 2.0.0.* Two warm-up runs that do not count, then ten timed runs, alternating between the languages; the median is used. The score is made of speed 40 %, memory 25 %, reliability 15 %, cycle time (compile and run once) 10 %, and lines of code 10 %.]

#book-table(
  columns: (1fr, 1fr, 1fr, 1fr, 1fr, 1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Entry],
  [Score],
  [Speed],
  [Memory],
  [Reliability],
  [Cycle],
  [Lines],
  [Code lines],
  [Super, native (`super_aot`)],
  [*89.23*],
  [97.87],
  [*100*],
  [100],
  [0.78],
  [*100*],
  [2198],
  [Zig],
  [79.97],
  [*100*],
  [73.1],
  [100],
  [0.05],
  [66.87],
  [3287],
  [Rust],
  [67.24],
  [81.07],
  [52.75],
  [100],
  [0.33],
  [65.87],
  [3337],
  [Super, `super run --jit` (`super_jit`)],
  [65.65],
  [56.36],
  [32.45],
  [100],
  [*100*],
  [*100*],
  [2198],
  [C],
  [49.73],
  [60.63],
  [37.43],
  [100],
  [3.75],
  [7.39],
  [29758],
)

#prose[#link("https://github.com/theHamdiz/super-lang/blob/main/docs/REPORT.md")[`docs/REPORT.md`] has all ten languages and every single measurement.]

#prose[How to read it:]

- *Zig is the fastest; the native Super programs come second* at 97.87.
- *The row `super_jit` is not the compiler inside the virtual machine.* It measured `super run --jit`, which builds a native program with the C compiler, keeps it in a cache and starts that. This is also why its cycle time is so short: the protocol fills the cache first and counts no compile time for this row. The virtual machine and its just-in-time compiler were not part of this benchmark.
- *The number of lines says little about C.* The C versions were written out with many small helper functions and are longer than what a person would write by hand. And Bun, with 2200 lines, is only two lines behind Super.
- *The Super programs may not call host functions* for their work. A check (`LAW-BENCH-001`, E0504) enforces that.

#prose[One run on one machine is a data point, not a promise. For your own program, measure your own program.]

=== Measuring your own code

#prose[This harness throws away two warm-up runs, keeps the best of the next five, and prints the checksum with the time:]

#recipe[#listing(lang: "super", (```super
use std.sys.time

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
```,))]

#prose[The first line it prints is `CHECKSUM=92300000` on every machine; the second depends on yours. If you publish a number, write down the version of the source, the processor, the compiler and its flags, and how often you ran it.]

#part-end(1)

= Part II — The Language, Topic by Topic

== 6. Bindings & numeric literals

#prose[A binding is a name, an optional type, and a value. There is no `let`: a new name on the left of `=` introduces a local. The type is inferred from the right-hand side unless you write it after the name.]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run bindings.sr
127.0.0.1:8080 retries=2 low=20 high=10
0 7 65536
```,))]

#prose[A few things to notice:]

- A `+` in front of a declaration exports it from the module (`+MAX_CLIENTS`). It is not a plus sign.
- An integer without a type is an `i64`, a number with a decimal point an `f64`.
- `-=`, `+=`, `*=` and `/=` change an existing variable.
- `low, high = high, low` works out all values on the right before it stores any of them, so exchanging two variables needs no third one.
- `return 0 if x < 0` returns only when the condition holds.

#prose[Numbers accept `_` between digits, and integers can be written in four bases:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run literals.sr
flags=65290 perms=420 clients=65536
temp=21.5 scale=0.25 ratio=150
3 2 3.4 25.5
1 21 20 -18
1024 128 9223372036854775804
false true
```,))

#prose[Division of two integers cuts off the fraction (`17 / 5` is `3`, `-7 / 2` is `-3`). As soon as one side is a float, the result is a float (`17.0 / 5.0` is `3.4`). Dividing an integer by zero stops the program with a message. `>>` keeps the sign and `>>>` does not. `&&` and `||` look at the right side only if they need it.]

#prose[The types `i8` to `u64` and `f32` document what you intend and give a struct its layout for C. Arithmetic is always done with 64 bits, and storing a larger number in a `u8` variable does not cut it. Reduce it yourself where that matters: `n & 0xff`. Results that do not fit into 64 bits wrap around.]

#prose[From strongest to weakest, the operators bind in this order: calls, fields and indexes; `-x`, `!x`, `~x`, `@x`; `* / %`; `+ -`; shifts; comparisons; `& | ^`; `&&`; `||`; `..`; `?:`; assignment; `or`. Comparisons bind more tightly than `&`, so `flags & mask == mask` compares first. The type check catches that; write `(flags & mask) == mask`.]

#prose[A name starts with a letter or `_` and goes on with letters, digits and `_`, all ASCII. Types and variants are written `LikeThis`, values and functions `like_this`. A name that starts with `_` says that you do not use it on purpose (Chapter 12).]

== 7. Strings & interpolation

#prose[A text is written in double quotes and never changes; operations on it give a new text. `{…}` inside a text holds an expression, and its value is put there. That works for every value: an array shows as `[10, 20, 30]`, a map as `{http: 80, https: 443}` with its keys sorted, a struct as `User{id: 7, name: "Amina"}`. A type can choose its own text by declaring `Display` (Chapter 9).]

#prose[Write a literal brace as `\{` and `\}`. A text inside the braces needs its quotes escaped, as in `"{names.join(\", \")}"`; often it reads better to store the value in a variable first.]

#prose[A wrong escape is an error, so a typing mistake such as `"C:\temp\dir"` does not pass unnoticed:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Escape],
  [Meaning],
  [`\n` `\r` `\t`],
  [newline, carriage return, tab],
  [`\0`],
  [the character with code 0],
  [`\\`],
  [a backslash],
  [`\"` `\'`],
  [a double or single quote],
  [`\{` `\}`],
  [a brace],
  [`\xNN`],
  [an ASCII character by two hex digits, `00` to `7F`],
  [`\u{H…}`],
  [a Unicode character by 1 to 6 hex digits (`\u{e9}`, `\u{1F600}`)],
)

#prose[For Windows paths and regular expressions there are *raw strings*, `r"…"`. They have no escapes and no `{…}`, and may span lines. If the text contains quotes, add `#` marks on both sides: `r#"say "hi""#`.]

#recipe[#listing(lang: "super", (```super
use std.core.regex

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
```,))
#terminal((```text
$ super run raw.sr
C:\Users\admin\notes.txt
^\d+\.\d+$
say "hi" \d+
{not_interpolated}
true
```,))]

#prose[`print` and `println` do the same: they write the value and a line end. For output without a line end, or to standard error, use `std.io.stdio` (`stdout.write_str`, `eprint`, `eprintln`).]

#prose[`+` joins two texts. A text plus a number is an error (E0201); write `"{n}"`.]

#prose[`std.core.str` has the everyday tools: `trim`, `split`, `find`, `contains`, `starts_with`, `replace`, `to_upper`, `pad_left`, `repeat`, `to_i64` and more. Like every function, they can be called on the value: `line.trim()`.]

#listing(lang: "super", (```super
use std.core.str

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
```,))

#listing-gap()
#terminal((```text
$ super run strings.sr
GET /users/42
id=42 get=true post=-1
SUPER 007 a+b+c
next letter: H
ü rü characters=5 bytes=7
braces: {like this}
```,))

#listing-gap()
#terminal((```text
$ super test strings.sr
Finished  strings.sr: 2 assertion(s) passed
Finished  super test: 2 passed, 0 file(s) failed
```,))

- *Positions count characters.* `s[i]` is a text of one character, `s[a..b]` the characters from `a` up to but not including `b`, and `find` answers with such a position, or `-1`. If a bound lies outside the text, the slice simply ends there.
- *`len` and `byte_len` count bytes*, which is what files and protocols need. `char_count` counts characters. For ASCII text the numbers are equal.
- *`ord` and `chr`* turn a character into its code and back.
- *A conversion may fail.* `to_i64` gives a number or an error, and `or 0` supplies a value for the second case (Chapter 15).

#prose[A slice of a text is a value like any other. You may return it, store it, or send it to a task.]

== 8. Arrays, slices, records, maps

#prose[An array holds elements one after the other, counted from 0. `[v; n]` makes an array with `n` copies of `v`. Braces make two kinds of values:]

- `{host, port: 8080}` is a *record*, a small struct without a name. Its fields are the ones it is written with, `config.port` reads one, and a misspelled field is an error. A bare name stands for `name: name`.
- `{"ann": 31, [key]: value}` is a *map*. Its keys are texts or are computed, entries can be added and removed while the program runs, and `ages[key]` reads and writes one. `{}` is an empty map.

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run collections.sr
[10, 20, 35, 40] 6 [20, 35]
[40, 35, 20, 10, 5] last=50
true -1 40
27 0 ["ann", "bob"] true
bob is 27
localhost:8443 4
0: a
1: b
```,))

#prose[These methods need no import:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [On an array],
  [],
  [`len()`, `is_empty()`],
  [how many elements],
  [`first()`, `last()`, `find(f)`, `min_by(f)`, `max_by(f)`],
  [an element, or `none`],
  [`contains(x)`, `index_of(x)`, `position(f)`, `count(f)`],
  [the two indexes are `-1` if there is none],
  [`binary_search(x)`],
  [the index in a sorted array, found quickly],
  [`take(n)`, `skip(n)`, `take_while(f)`, `skip_while(f)`],
  [a part of it, as a new array],
  [`sorted()`, `sorted_by(f)`, `reversed()`, `unique()`],
  [a changed copy],
  [`partition(f)`],
  [two arrays, `{yes, no}`],
  [`chunks(n)`, `windows(n)`, `zip(ys)`],
  [an array of arrays],
  [`flat()`, `flat_map(f)`],
  [one array out of many],
  [`join(separator)`],
  [a text],
  [`@xs.push(x)`, `@xs.pop()`, `@xs.insert(i, x)`, `@xs.remove(i)`],
  [change one element],
  [`@xs.extend(ys)`, `@xs.truncate(n)`, `@xs.clear()`],
  [change many],
  [`@xs.swap(i, j)`, `@xs.reverse()`, `@xs.sort()`, `@xs.sort_by(f)`],
  [change the order],
)

#prose[`f` is a function of one element, and an expression with `it` is enough: `scores.count(it > 20)` means `scores.count(|it| => it > 20)`. The function for `sort_by` and `sorted_by` takes two elements and says whether the first comes before the second. Maps have `keys`, `values`, `has`, `is_empty`, `len` and `@m.remove(key)`. A loop over a map gives the keys, in sorted order.]

#prose[An index outside the array stops the program with a message that names the index and the length. A slice, in contrast, ends at the end of the array. A slice is a value: `middle` above does not change when `scores` does.]

#prose[Everything said in Chapter 2 holds here: `b = a` behaves like a copy, and an array inside a struct belongs to that struct.]

#prose[For a grid, an array of rows works (`cells = [[0; cols]; rows]`, then `cells[r][c] = 5`). One flat array with `cells[r * cols + c]` keeps all numbers next to each other in memory and is the better choice for large grids.]

== 9. Structs, methods, `@self`

#prose[A struct is a named record. Its fields have types and may have a default value (`balance: f64 = 0.0`), which is used when a construction leaves the field out. A default may be any expression with the names of its file, and is worked out each time. The fields lie in memory in the order in which you write them, laid out as a C compiler would do it.]

#prose[Fields and methods are public. A `-` in front makes one private to its module; the `test` blocks of the same file may still use it.]

#prose[Methods stand inside the braces. `self` is the value, `@self` the place of the caller, so the first line of a method says whether it changes the value. You build a struct with its name, `Account{…}`, or with `.{…}` where the type is known already: a return type, a parameter, a typed binding. A bare name takes the value of the variable with that name:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run account.sr
Amina#7 holds 1050 (left=1050)
rich=true active=true
```,))

#listing-gap()
#terminal((```text
$ super test account.sr
Finished  account.sr: 5 assertion(s) passed
Finished  super test: 5 passed, 0 file(s) failed
```,))

#prose[`@acct.deposit(1250.0)` has the `@` because `deposit` takes `@self`; `acct.summary()` does not need it.]

=== Private means private to the file

#prose[Here `vault.sr` keeps the token to itself, and a second file in the same directory tries to read it:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#listing(lang: "super", (```super
// leak_broken.sr, next to vault.sr
// super check: error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
use vault.{Account, open_account}

+main() {
    acct = open_account(7, "Amina")
    stolen = acct.token
    print("{stolen}")
}
```,))

#listing-gap()
#terminal((```text
$ super check leak_broken.sr
error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
 --> leak_broken.sr:7:14
  |
7 |     stolen = acct.token
  |              ^^^^^^^^^^
  = help: private fields are visible only in this module and `test` blocks; see the struct declaration
```,))

#prose[The second file has to use what the module offers instead:]

#recipe[#listing(lang: "super", (```super
// leak_fixed.sr, next to vault.sr
use vault.{Account, open_account}

+main() {
    acct = open_account(7, "Amina")
    print(acct.badge())
    print("{acct.owner}")
}
```,))
#terminal((```text
$ super run leak_fixed.sr
Amina#7:t-7
Amina
```,))]

=== Traits, declared on the type

#prose[A trait is a list of methods. A type that has them says so after its name, and writes the methods in its body:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run widgets.sr
drawing [new]
drawing [a]
drawing <4>
```,))

#prose[A parameter with a trait as its type accepts every type that declares it. A trait that the module does not know, a missing method, or a method with other parameters than the trait asks for is E0203. A sum type (Chapter 10) can declare traits in the same way.]

#prose[A trait can also bring methods along. One that has a body is there for every type that declares the trait and does not write its own:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run shapes.sr
covers 4
a dot
```,))

#prose[And a trait can have types as parameters, like the functions and types of Chapter 11: `Container[T] = trait { first(self) : T? }` is declared by `Stack[T]: Container[T] = { … }`.]

=== Types and constants of a type

#prose[A container of texts gives texts, a container of numbers gives numbers. A trait can leave that open and ask every type to say it. `Item: type` asks for a type, `LIMIT: i64` for a constant:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run containers.sr
Omar, room for 98
4, room for 6 of 8
Amina
```,))

- Inside the trait and the type, the name alone is enough: `at(self, i: i64) : Item`. Elsewhere the type stands before it: `Names.Item`, `Stack[i64].LIMIT`. In a function with type parameters (Chapter 11) that is the parameter: `C.Item`, `C.LIMIT`.
- `LIMIT: i64 = 100` is a default, as a method with a body is. `Names` says nothing and has 100. `Item: type = i64` works in the same way, and `Item: type + Ord` accepts only types that can be ordered.
- They belong to the type, not to its values. Nothing of them is stored, and `print(names)` does not show them.
- A constant stays what it is: `Stack[i64].LIMIT = 9` is an error (E0301). Copy it into a variable if you want to count down from it.
- Names must differ. A type with a field `limit` and a constant `limit` is refused (E0203).
- A type can have both without a trait: with `TICKS = 60` in `Clock`, `Clock.TICKS` is 60.
- A parameter that takes any container has to say of what: `show(c: Container[str])`. In `f[C: Container[str]](c: C)`, `C.Item` is then `str`.

=== A trait for a type that exists already

#prose[Often the type is in one file, or in a library, and the trait in another. `extend` brings them together:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run loud.sr
Amina! Amina!
```,))]

#prose[The extension may stand in any file. It has no `+`: once its file is a part of the program, every `User` has the trait, everywhere. It adds methods, types and constants, but no fields, and it works for structs and sum types, not for `i64` or `str`. If two files give `User` the same trait, that is E0203.]

=== Traits of the language

#prose[Some traits belong to the language. Declare one of them, and your type works with the operator or function that goes with it. They need no import:]

#book-table(
  columns: (1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Trait],
  [Method],
  [What uses it],
  [`Display`],
  [`display(self) : str`],
  [`"{x}"`, `print(x)`],
  [`Debug`],
  [`debug(self) : str`],
  [the text of `x` inside a list or a struct],
  [`Eq`],
  [`eq(self, other) : bool`],
  [`==`, `!=`, `contains`, `index_of`],
  [`Ord`],
  [`cmp(self, other) : i64`],
  [`<`, `<=`, `>`, `>=`, `sort`, `min`, `max`],
  [`Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not`],
  [`add`, `sub`, …],
  [the operators; `sum` and `product`],
  [`Index`],
  [`index(self, key)`],
  [`x[key]`],
  [`Iter`],
  [`next(@self)`],
  [`for n in x`, pipelines (Chapter 13)],
  [`Error`],
  [`message(self) : str`],
  [`fail x`],
  [`Hash`],
  [`hash(self) : i64`],
  [keys of `HashMap` and `Set`],
  [`Drop`],
  [`drop(@self)`],
  [the end of a value],
)

#prose[What a type declares holds wherever its values are, also inside lists and structs:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run users.sr
true true
[#1 Al, #2 Bo]
{newest: #2 Bo}
```,))]

#prose[An operator is a call of its method. A type may have several of one name, and the value on the right selects one. `+=` and its relatives use the same methods:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run moving.sr
Vec2{x: 6, y: 9}
25
```,))]

#prose[Without `Eq`, two structs are equal when all their fields are. If a type has a method that looks like one of these but does not declare the trait, the compiler asks you to declare it (E0204).]

#prose[`Drop` is about the end of a value. Super has no garbage collector and no `free`: a value goes away when its last holder does, at a moment you can read off the program. A type that declares `Drop` says what else happens then:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
inside
back closed
front closed
outside
```,))]

#prose[Each value is dropped exactly once, however many variables, lists or function values shared it. The variables of a block go in reverse order, also when `return`, `break` or an error leaves the block early.]

#prose[The standard library uses this for everything that has to be closed. Files, sockets, database connections and the terminal close themselves, and a `Secret` is overwritten. `close()` is there for closing earlier. A bare file descriptor that you copied out of such a value (`conn.fd`) keeps nothing open.]

== 10. Sum types & `when`

#prose[A sum type lists the shapes a value can have. Each one, called a \*variant\*, may carry data of its own:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run status.sr
pending
paid 49.95
failed: card expired
[Status.Pending, Status.Paid{amount: 49.95}, Status.Failed{reason: "card expired"}]
true
```,))

#prose[You build a variant with `Status.Paid(49.95)`. `when` looks at the variant and runs the matching arm; `{ amount }` takes the data out, and `{ amount: a }` takes it out under another name. The value of the arm is the value of the `when`, so `label = when s { … }` works too. Methods go into the braces after the variants.]

#prose[A `when` on a sum has to name every variant, or have an `else`. So if you add a variant next month, the compiler shows you each place that has to deal with it:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super check fee_broken.sr
error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
 --> fee_broken.sr:9:5
  |
9 |     when s {
  |     ^^^^^^^^
  = help: cover every variant, or add an `else => …` arm
```,))]

#prose[A sum is the right type for something that goes through stages. An amount exists only once an order is paid, and a reason only if it failed; no field has to stay empty in between. `advance` allows one step, from `Pending` to another variant, and refuses everything else:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run order_flow.sr
Order{id: 1, status: Status.Paid{amount: 250}}
Order{id: 2, status: Status.Failed{reason: "nothing paid"}}
refused: order 1 is settled already
```,))

#listing-gap()
#terminal((```text
$ super test order_flow.sr
Finished  order_flow.sr: 2 assertion(s) passed
Finished  super test: 2 passed, 0 file(s) failed
```,))

#prose[`when` also works with conditions. The value is called `it`, the arms are tried from top to bottom, and `else` takes the rest; `_` means the same. An arm may leave the function or the loop: `0 => return`, `it < 0 => fail "negative"`, `1 => continue`.]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run grade.sr
perfect
passed
failed
```,))]

#prose[A variant without data also stands for its number, counted from 0, where an integer is expected. The HTTP library uses that to number routes.]

== 11. Functions, methods and function values

#prose[A function needs no keyword. `=>` gives one whose body is a single expression. With braces it has statements, and the last expression is the result; `return` leaves earlier.]

#prose[A parameter without a type, or with the type `_`, accepts every value. The compiler checks and compiles the function for the types it is called with, so `pair_sum(2, 3)` and `pair_sum(1.5, 2.0)` below become two functions in a native program. When a signature has to say that two places have the same type, give the type a name: that is the section \*Types as parameters\* below.]

#prose[A parameter written `#n` has to be known while the program is compiled. And if every argument is a variable with the name of its parameter, a single `.` stands for all of them:]

#listing(lang: "super", (```super
use std.math.core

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
```,))

#listing-gap()
#terminal((```text
$ super run functions.sr
9 5 6765
5 3.5 ab
15
30
```,))

#listing-gap()
#terminal((```text
$ super test functions.sr
Finished  functions.sr: 2 assertion(s) passed
Finished  super test: 2 passed, 0 file(s) failed
```,))

=== Types as parameters

#prose[`largest[T: Ord](items: [T]) : T?` below takes a list of anything that has an order, and gives one of its items. `T` stands for the type of the items. Each call finds it from its arguments, so the result of `largest([3, 9, 4])` is an `i64?`, not a value of unknown type. `[T]` is the type of a list, `{str: T}` that of a map from text.]

#prose[A type can have such parameters too. `Stack[str]` and `Stack[i64]` are two types made from one text:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run generic.sr
9 plum
Omar, 1 left
3 nodes
```,))

- After the colon stand the traits that the type has to declare, joined with `+`: `T: Ord + Display`. The body may do with a `T` only what they allow. Without `Ord`, `it > best` is an error, whether or not somebody uses the function; and `largest` of a type that does not declare `Ord` is an error at the call (E0203). `==` and `"{x}"` work with every type.
- `insert(tree, 5)` finds its `T` as well, because `tree` is a `Tree[i64]`. Where no argument shows the type, write it at the call: for a function `empty[T]() : Stack[T]`, that is `empty[i64]()`.
- Where the type is known, a case needs no arguments: `tree: Tree[i64] = Tree.Empty`. In `tree == Tree.Empty` the other side says it.
- Such a function is a value like any other: `xs.map(twice)`. With `xs.map(twice[i64])` the compiler knows what comes out.
- Nothing of this is left when the program runs. The compiler makes a function or type for every type that is used, as if you had written them by hand.

=== `f(x)` and `x.f()` are the same call

#prose[What belongs to a value is best written as its method. A function without such an owner can still be called with a dot: `x.f(a)` means `f(x, a)`. That works for numbers, texts, arrays and structs, and it lets a chain of steps be read from left to right:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run ufcs.sr
14 14
account 1
net=180 gross=205.2 stored=180
```,))

#prose[If a struct has a method with that name, the method is taken. Otherwise a function is taken whose first parameter accepts the value. (Some books call this \*uniform function call syntax\*, UFCS.)]

=== Function values

#prose[`|x| => x * 2` is a function without a name; `|x| { … }` has statements, and `|| { … }` has no parameters. The name of a function is a value, too. You can store such values, pass them on and return them:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run values_of_functions.sr
8 12
15
["bo", "al", "amina"]
```,))]

#prose[A function value takes a copy of the local variables it mentions, at the moment it is made. That is why `add_ten` still knows its `n` after `adder` has returned. It is also why it cannot change a local variable around it; Chapter 12 shows the error (E0306) and what to do instead. The braces of `for`, `if` and `when` are not function values. They work on the variables themselves.]

=== Several functions with one name

#prose[Functions may share a name if they differ in the number or the types of their parameters. The call decides. A parameter with a type of its own wins over one with a trait, and that one wins over `_`:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run families.sr
the number 4
the text four
something else: [4]
1.5 1.5
```,))]

#prose[`#symmetric` adds the function with its two parameters exchanged. If two functions fit a call equally well, that is E0205; two functions with the same parameters are E0206.]

#prose[To decide by two sums at once, `when` takes several values:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run pairs.sr
the same, the other way round
something with dots, or two rectangles
```,))

#prose[Each place in the brackets may also be `_`, a value or a condition. `Shape.Circle` takes every circle, `Shape.Circle(1.0)` only one that is equal to it:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run sizes.sr
the unit circle
a circle of 3
too close to see all of it
```,))

#prose[Where all values are sums, the arms have to cover every combination of their cases, or there is an `else`. If one is forgotten, E0202 names it: ``non-exhaustive `when`; missing `(Rect, Dot)` ``.]

#prose[If the type of a value is only known when the program runs, the arms can be types and traits:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run things.sr
50 cents
it is called Rex
no idea
```,))

== 12. Changes, tasks and names: E0301 to E0401

#prose[This chapter goes through the messages that have to do with changing values and with names nobody uses. Each has a number that stays the same, points at a place, and says what to do. Appendix B lists all of them.]

#prose[*E0301: a change without `@`.* Chapter 3 showed this for a function. A method that takes `@self` is no different:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super check method_broken.sr
error[E0301]: cannot mutate without `@`
  --> method_broken.sr:13:9
   |
13 |     n = counter.bump()
   |         ^^^^^^^
   = help: prefix the in-place argument with `@`, e.g. `@u.discount(...)`
```,))

#prose[The repair is what the message says, `n = @counter.bump()`. You get the same number if what follows `@` is not a place, as in `for @make_list() { … }`.]

#prose[*E0302: two tasks change the same variable.* A task (Chapter 14) runs beside the others. If two of them could change `counts` at the same time, the result would depend on luck:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super check spawn_broken.sr
error[E0302]: cannot capture `@counts` mutably in multiple spawned tasks in the same scope
  --> spawn_broken.sr:11:13
   |
11 |         b = spawn bump(@counts, 1)
   |             ^^^^^^^^^^^^^^^^^^^^^^
   = help: wrap `@counts` with `shared(...)` for cross-task mutation, or pass it immutably
```,))

#prose[Usually the best answer is to give each task its own part of the work and to put the results together at the end:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run spawn_fixed.sr
total=4950
```,))]

#prose[If tasks really have to change one thing together, use a `shared` cell or send the changes through a channel. That goes for a `state` of the module too: each task has a copy of its own, and changing it there is also E0302.]

#prose[*E0306: a change that would be lost.* A function value and a task have copies of the local variables they mention. A change to such a copy would reach nobody:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0306]: this changes a copy of `total`, and the change is lost
+main() {
    total = 0
    add = |n| { total += n }
    add(2)
    add(3)
    print(total)
}
```,))
#terminal((```text
$ super check lost_broken.sr
error[E0306]: this changes a copy of `total`, and the change is lost
 --> lost_broken.sr:4:17
  |
4 |     add = |n| { total += n }
  |                 ^^^^^
  = help: function values and tasks capture copies; return the new value, loop with `for`, or keep `total` in a `shared` cell
```,))]

#prose[There are three repairs. A `for` loop works on the variables themselves, so most such functions are better written as a loop. A function can return the new value, and the caller stores it. And a `shared` cell is reached, not copied:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run lost_fixed.sr
5
5
```,))]

#prose[*E0401: a place cannot be kept.* `@` means a place for the length of one call. So a function may not hand out the place of a `state`, which would let any other file change it without a trace:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super check escape_broken.sr
error[E0401]: the place `@world` cannot be returned or stored
 --> escape_broken.sr:6:9
  |
6 |         return @world
  |         ^^^^^^^^^^^^^
  = help: use its value: `world` without the `@`
```,))]

#prose[Offer a function that makes the change, and give out values. `world` without the `@` is a value, also for a whole array or map; the caller then has its own:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run escape_fixed.sr
[99, 1, 0, 1] [0, 1, 0, 1]
```,))]

#prose[This is the only rule of its kind. Slices, rows of nested arrays, struct values and what a function value holds may go anywhere.]

#prose[*E0303 and E0304: a name that nobody uses.* An unused variable or parameter is a warning in `super check` and `super build`, and the program still runs. `super build --release` treats it as an error:]

#listing(lang: "super", (```super
// super check warns: warning[E0303]: unused variable 'ratio'
+area(width: f64, height: f64, scale: f64) : f64 {
    ratio = 0.5
    width * height
}

+main() {
    print("{area(2.0, 3.0, 1.0)}")
}
```,))

#listing-gap()
#terminal((```text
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
```,))

#prose[Often such a name is a change that was only half made. If it is there on purpose, start it with `_`.]

== 13. Loops, pipelines and `par`

#prose[`for` goes through an array, a range, a map, a channel, or a value whose type declares `Iter`. In its body, `it` is the element and `index` its position. In nested loops it is clearer to name the element, `for row in 0..h`. `for @xs` changes the elements in place. `while` repeats as long as a condition holds, `loop` until something leaves it. `break` and `continue` may carry a condition at the end of the line:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run loops.sr
0: 10
1: 20
2: 30
3: 40
after: 15 45
cells: 0 2 10 12
squares: 16
n=16 w=243 spins=4
```,))

#prose[A range does not include its end: `0..5` gives 0 to 4. Everywhere else it behaves like the list of its integers: `(2..6)[1]` is 3, `(0..3) == [0, 1, 2]` is true, and a range that you change, for example with `push`, is an ordinary list from then on.]

#prose[`for @cells` puts the elements back when it ends. So the body may change `it`, but not `cells` itself; `@cells.push(1)` in there is E0306. An inner loop has its own `it`, so name the outer element if you need it inside.]

=== Pipelines

#prose[A pipeline says what happens to each element, and what to make of all of them:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run pipelines.sr
9 -9 6
[30, 40, 50, 20, 60]
173
true false
720
25
["Bo", "Amina"]
{2: ["Bo", "Al"], 5: ["Amina"]}
```,))

#listing-gap()
#terminal((```text
$ super test pipelines.sr
Finished  pipelines.sr: 1 assertion(s) passed
Finished  super test: 1 passed, 0 file(s) failed
```,))

#prose[The steps are `map` and `keep`; the endings are `sum`, `product`, `min`, `max`, `mean`, `any`, `all`, `group_by` and `reduce`. Without an ending you get an array. In a step, `it` is the element and `index` its position; a function works as well, `values.map(double)`. In `reduce(start, …)`, `acc` is the result so far.]

#prose[One element goes through all steps before the next one starts, so no arrays are made in between. `any` and `all` stop at the first element that decides the answer.]

#prose[A type of your own can be added up too, if it declares `Add`; `product` asks for `Mul`. There is no zero for such a type, so the result is a `T?`, and `none` for an empty list:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run bill.sr
1649 cents
none
```,))]

#prose[`it` works the same way in the methods of arrays, `values.find(it > 4)`, and wherever a function with one parameter is expected, also in functions you write:]

#recipe[#listing(lang: "super", (```super
twice(n: i64, step: Fn[i64, i64]) : i64 => step(step(n))

main() {
    print(twice(3, it * 10))
    print([4, 9, 2].partition(it > 3).yes)
    print((1..6).chunks(2))
}
```,))
#terminal((```text
300
[4, 9]
[[1, 2], [3, 4], [5]]
```,))]

#prose[A type of your own joins in by declaring `Iter`. `next` gives the following element, and `none` at the end:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run countdown.sr
3
2
1
30
```,))]

=== Loops that run in parallel

#prose[`par` promises that the rounds of a loop do not need each other. A native program may then divide them among several threads. It does so when it knows the types of all values in the function and can show that no two rounds touch the same memory; `super run` goes through the rounds in order, with the same result. The simplest way to keep that promise is to give every round an element of its own to write to:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run parallel.sr
CHECKSUM=52168
same=true
```,))

#prose[The result does not depend on how the rounds were divided. What a round makes for itself, such as `local` here, belongs to that round and is released at its end. Adding up in a variable (`total += i`) works too; each thread adds its part, and the parts are added at the end. `par_sum`, `par_product`, `par_min`, `par_max` and `par_mean` are the pipeline endings that may use several threads.]

#prose[Floats are the one thing to watch: adding them in another order can change the last digits. Add integers, or add in a loop of your own, when every digit has to be the same each time.]

== 14. Tasks and channels

#prose[A task is work that runs beside the rest of the program. `spawn` starts one, and `await` waits for its result:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run scope_spawn.sr
user=300 cache=10 total=310
```,))

#prose[`scope { … }` does not end before all tasks started in it have ended. Use it when no task may outlive the block, for instance because the next line reads what they wrote.]

#prose[Tasks run on a pool of operating-system threads, which grows when tasks have to wait. A panic in a task comes out at its `await`. A task whose function returns `T!` gives that error at the `await`, where `or` handles it:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run many_tasks.sr
1
4
failed: 3 is too big
```,))]

#prose[A task has values of its own. It gets copies of the local variables it mentions, which costs little, because a copy is made only when one side writes (Chapter 2). So two tasks never see each other's changes by accident. What they share, they share through one of two things.]

#prose[A *channel* carries values from task to task. `chan[i64](4)` holds up to four numbers that nobody has fetched yet; `send` waits while it is full. That way a fast producer cannot run far ahead of a slow consumer. `close` says that nothing more will come, and a loop over the channel then ends:]

#recipe[#listing(lang: "super", (```super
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
```,))
#terminal((```text
$ super run workers.sr
total=385
false
```,))]

#prose[`recv` gives the next value, or `none` if the channel is closed and empty; `or` deals with that. `send` answers `false` if the channel is closed.]

#prose[A *`shared` cell* is one value that all tasks reach. `@cell += n` adds to it in one step that no other task can interrupt, and `.load()` reads it:]

#recipe[#listing(lang: "super", (```super
+main() {
    hits = shared 0
    scope {
        for 0..4 {
            spawn { for 0..1000 { @hits += 1 } }
        }
    }
    print(hits.load())
}
```,))
#terminal((```text
$ super run hits.sr
4000
```,))]

#prose[Use a cell for counters, and a channel for everything that is handed over. A `state` is no way to share: a task works on its own copy of it.]

#prose[*`select`* waits for several things at once and runs the arm of the first one that is ready. `after` gives a time limit, and `else` runs at once if nothing is ready:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run multiplex.sr
letters=6
asked to stop
nobody asked again
```,))

#prose[An arm without a name has the value in `it`; `_ =` says that you do not need it.]

#prose[Three habits help. Give every wait a limit if the other side may disappear. Let the side that sends close the channel. And start tasks inside a `scope` unless they are meant to run on.]

== 15. Errors, types, modules, Pods and compile time

=== Conditions, absent values and errors

#prose[`if` with braces gives a value, and `c ? a : b` is its short form. `ensure condition else { … }` runs its braces when the condition is false; they have to leave the function or the loop. So the checks stand at the top and the real work is not indented.]

#prose[Two kinds of types say that a value may be missing. A `T?` is a `T` or `none`. A `T!` is a `T` or an error, made with `fail "reason"`. Neither fits where a plain `T` is expected (E0202), so you cannot forget the other case. `or` deals with it:]

#listing(lang: "super", (```super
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
```, ```super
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
```,))

#listing-gap()
#terminal((```text
$ super run control.sr
3000 unprivileged default
Guest Amina
configured=8080 fallback=9090
gold silver bronze
hello Amina
skipping invalid user
```,))

#listing-gap()
#terminal((```text
$ super test control.sr
Finished  control.sr: 4 assertion(s) passed
Finished  super test: 4 passed, 0 file(s) failed
```,))

#prose[What may stand after `or`:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Form],
  [When the value is missing],
  [`or 3000`],
  [take this value; it is worked out only if needed],
  [`or return none`, `or return`],
  [leave the function],
  [`or break`, `or continue`],
  [leave the loop, or go on with the next round],
  [`or fail "no port"`],
  [make it an error of this function],
  [`or panic "no port"`],
  [stop the program],
  [`or err { … }`],
  [run the braces, with the error in `err`],
)

#prose[Where one line sets several variables, each value can have an `or` of its own:]

#recipe[#listing(lang: "super", (```super
use std.core.str

+area(text: str) : i64! {
    w, h = text.split_nth("x", 0).to_i64() or fail "no width", text.split_nth("x", 1).to_i64() or 1
    w * h
}

+main() {
    for ["3x4", "3", "?x4"] { print(area(it) or -1) }
}
```,))
#terminal((```text
$ super run area.sr
12
3
-1
```,))]

#prose[A test helps the compiler, too. After `ensure user != none else { return }`, and inside `if user != none { … }`, `user` is a plain `User`:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run domains.sr
Al: example.org
Bo: unknown
```,))

#prose[`fail` is for what can go wrong in a correct program: a missing file, wrong input. The caller decides what happens then. `panic` is for a mistake in the program itself. It prints its message and the place to standard error, and the program ends with status 1. An index outside an array, a division by zero and a failed `assert_eq` or `#assert` do the same:]

#recipe[#listing(lang: "super", (```super
+main() {
    print("before")
    #assert(1 + 1 == 3)
    print("after")
}
```,))
#terminal((```text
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
```,))]

#prose[A program that ends normally has status 0. If you need another one, declare `main() : i64` and return it.]

#prose[Use a fallback for a real default, such as a missing optional setting. For everything else, handle the error where you know what to do about it, and write it to the log once.]

=== Types

#prose[Super knows the type of an expression before the program runs, and refuses a program in which two known types cannot meet. You rarely write types for that: literals, calls and fields bring their own, and `if`, `when` and blocks have the type of their branches. What stays open is the dynamic type `_`: a parameter without a type, a result that is not declared, a value read from a map with mixed values. `_` fits everywhere, and everything fits in `_`.]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run orders.sr
1: tea (no note)
2: cup (blue)
10.5
1
```,))

#prose[The rules behind it are short:]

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

=== Types with a condition

#prose[A month is a number, but not every number is a month. `where` says which values belong to a type, and `it` is the value:]

#listing(lang: "super", (```super
use std.fmt.json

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
```,))

#listing-gap()
#terminal((```text
$ super run months.sr
1 13
13 is not a Month: `1 <= it && it <= 12` is false
1
month: 13 is not a Month: `1 <= it && it <= 12` is false
```,))

#prose[The condition is checked wherever a plain value reaches a place that is declared as a `Month`: a variable, a field, a parameter, a result, an element of a list. A constant is checked while the program is compiled:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0201]: this is not a `Month`
+Month = i64 where 1 <= it && it <= 12

+main() {
    due: Month = 13
    print(due)
}
```,))
#terminal((```text
$ super check thirteen.sr
error[E0201]: this is not a `Month`
 --> thirteen.sr:5:18
  |
5 |     due: Month = 13
  |                  ^^
  = help: a `Month` is a value where `1 <= it && it <= 12`
```,))]

#prose[A wrong value that shows only when the program runs is a panic, since it is a mistake in the program. For input, use `Month.of(n)`, which gives a `Month!`. Decoding gives an error too, as the last line above shows.]

#prose[A condition may call functions and use constants, but it cannot look at a `state`: what is a `Month` today has to be one tomorrow. When `super run --watch` takes in a program with another condition, a `state` that does not meet it starts again.]

#prose[What you read from such a place is a plain `i64`, so `due.month + 1` may be 13. The type exists only for the compiler; in memory and in C a `Month` is an `i64`. A condition can stand behind the number types, `bool`, `str`, `duration`, and another type with a condition. For a list or a struct, give the elements or fields such a type: `[Month]`.]

=== Modules

#prose[Every `.sr` file is a module. `+` exports a declaration, and everything else is private.]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Line],
  [What it does],
  [`use models`],
  [imports the file `models.sr` next to this one],
  [`use models.{Task, new_task}`],
  [imports only these names],
  [`use std.net.http`],
  [imports a module of the standard library],
  [`use std.gui as App`],
  [gives the module another name here: `App.Gui.new(…)`],
  [`use std.core.str.{byte_len as size}`],
  [gives one function another name here],
  [`+use models`],
  [imports the module and passes its exports on to whoever imports this file],
)

#prose[Names belong to the module that declares them, so two files can use the same name for different things:]

#recipe[#listing(lang: "super", (```super
// metric.sr
SCALE = 100

+to_base(x: f64) : f64 => x * SCALE
+label() : str => "cm"
```,))
#listing(lang: "super", (```super
// imperial.sr
SCALE = 12

+to_base(x: f64) : f64 => x * SCALE
+label() : str => "in"
```,))]

#prose[A program that imports both says which one it means by naming the module:]

#recipe[#listing(lang: "super", (```super
// units.sr, next to metric.sr, imperial.sr
use metric
use imperial as us

+main() {
    print("{metric.to_base(1.5)} {metric.label()}")
    print("{us.to_base(2.0)} {us.label()}")
}
```,))
#terminal((```text
$ super run units.sr
150 cm
24 in
```,))]

#prose[A bare `label()` could be either, and the compiler asks instead of picking one:]

#recipe[#listing(lang: "super", (```super
// units_broken.sr, next to metric.sr, imperial.sr
// super check: error[E0102]: `label` is exported by both `us` and `metric`
use metric
use imperial as us

+main() {
    print("{metric.to_base(1.5)} {label()}")
}
```,))
#terminal((```text
$ super check units_broken.sr
error[E0102]: `label` is exported by both `us` and `metric`
 --> units_broken.sr:7:35
  |
7 |     print("{metric.to_base(1.5)} {label()}")
  |                                   ^^^^^
  = help: say which: `us.label` or `metric.label`
```,))]

#prose[`metric.SCALE` would be E0104, because the module keeps that name to itself. Types and constants are named the same way: `shapes.Circle{r: 1.0}`, `config.LIMIT`, `net.Mode.Slow`. The file's own declarations come before imported ones.]

#prose[Here is a program of two files, `models.sr` and `main.sr`:]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#listing(lang: "super", (```super
// main.sr, next to models.sr
use models.{Task, new_task}

+show(task: Task) : str => "{task.describe()} is {task.done ? \"done\" : \"open\"}"

+main() {
    task = new_task(1, "ship 0.1.0")
    print(show(task))
    task.done = true
    print(show(task))
}
```,))

#listing-gap()
#terminal((```text
$ super run main.sr
#1 ship 0.1.0 is open
#1 ship 0.1.0 is done
```,))

=== Pods: packages

#prose[A *Pod* is a directory with a `Pod.toml` and its source in `src/`. `kind` is `bin` for a program, `lib` for a library, or `macro` for a library of compile-time code. Dependencies are other directories or Git repositories; a Git entry names exactly one `tag`, `branch` or `rev`:]

#recipe[#listing(lang: "toml", (```toml
[pod]
name = "orders"
version = "0.1.0"
kind = "bin"

[dependencies]
geo = { path = "../geo" }
router = { git = "https://github.com/acme/router.git", tag = "v1.4.0" }
codec = { git = "https://gitlab.com/acme/codec.git", rev = "abc123" }
```,))]

#prose[`super new --bin app`, `super new --lib geo` and `super new --macro tables` create one. `super add ../geo` adds a dependency on a directory, `super add github:acme/router@v1.4.0` one on a repository. `super fetch` gets them all and writes `Pod.lock`, which records the exact commit of every Git source. Commit that file for a program, and everybody builds the same code. `super update` looks for newer commits, and `super vendor` copies all dependencies into `vendor/`.]

#prose[`super run`, `super build` and `super check` without a file name use the Pod of the current directory. The entry is `src/main.sr`, `src/lib.sr` or `src/macros.sr`. The result of a build lies in `target/<profile>/<name>`. `[build] profile` in `Pod.toml` chooses the profile, and a flag on the command line comes before it.]

#prose[`super install` builds a program for release and puts it on your `PATH`; `super uninstall`, `super list` and `super which` go with it. `super clean` deletes what was built. A workspace is a directory of Pods with a `[workspace] members` list; these commands then work on every member. Appendix A has all commands.]

#prose[A line above a declaration can make it depend on the system or on a feature of the Pod. What does not apply is removed before the compiler looks at it:]

#recipe[#listing(lang: "super", (```super
#cfg(target_os = "windows")
+config_dir() : str => r"C:\ProgramData\orders"

#cfg(not(target_os = "windows"))
+config_dir() : str => "/etc/orders"

+main() { print(config_dir()) }
```,))]

#prose[On Linux and macOS this prints `/etc/orders`.]

=== Compile-time code

#prose[Some things are known before a program runs: a table of squares, the fields of a struct, the text of a file next to the source. `#` tells the compiler to work them out while it compiles.]

#prose[`#NAME = expression` computes a constant, and `#NAME` reads it. The code behind it is ordinary Super: functions, loops, structs and texts work as they do in a running program. What depends on the running program, such as `state`, tasks or printing, is E0501.]

#listing(lang: "super", (```super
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
```,))

#listing-gap()
#terminal((```text
$ super run comptime.sr
6765 [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]
x=1;y=2.5;
7 55 16
large
```,))

- `#{ … }` computes a block, and `#fib(10)` calls a function while compiling. The function is an ordinary one and gives the same there as in the running program. It may use the library, such as `std.core.str`; only what needs the running machine is an error: `state`, tasks, printing, files, the clock. So is a value of a type with a `drop`, because only the running program knows when it ends.
- `#for x in list { … }` writes its body once for every element. `#if` keeps one branch and drops the other.
- Durations are computed as well: after `#WAIT = 200.ms`, `#LONG = WAIT * 3 + 1.s` is 1.6 seconds.
- A type answers questions: `T.name`, `T.fields`, `T.field_types`, `T.variants`, `T.size`. `p.(#f)` is the field of `p` whose name is in `#f`.

#prose[`embed` puts the content of a file into the program. The path starts at the file with the source or at the root of the Pod; a bare name is also found in `assets/`. With a `banner.txt` that says `Super 0.1.0`, this prints that line:]

#recipe[#listing(lang: "super fragment", (```super fragment
// banner.sr, next to banner.txt
banner = embed "banner.txt"

+main() { print(banner) }
```,))
#terminal((```text
$ super run banner.sr
Super 0.1.0
```,))]

#prose[The file is read when the program is built, after the constants are computed. So `#TEXT = embed "banner.txt"` works, and a constant that is computed from `TEXT` is an error.]

#prose[A function can also take and give \*code\*. `'{ … }` is a piece of code, and `${…}` puts a piece into another one:]

#recipe[#listing(lang: "super", (```super
power(base: _, n: i64) {
    if n == 0 { return '{ 1 } }
    rest = power(base, n - 1)
    '{ ${base} * ${rest} }
}

cube(x: i64) : i64 => #power('{ x }, 3)

+main() { print(cube(4)) }
```,))
#terminal((```text
$ super run cube.sr
64
```,))]

#prose[`cube` contains `x * x * x * 1` and no loop. Variables inside a piece of code never clash with the variables around it.]

#prose[A few attributes stand on the line before a function or a loop: `#inline` suggests to insert a function where it is called, `#unroll(4)` repeats the body of a loop, `#simd` was described in Chapter 3, and `#assert_size(T, n)` at the top level fails if a type has another size than expected.]

=== Keywords, macros, functions

#prose[Keywords are the only words with a meaning of their own. A name with `#` in front is a macro or something the compiler offers at compile time, and everything else is a function or a method. `#assert`, `#dbg` and `#todo` are macros from `std.core.macros`, which every module sees; `#routes` comes from `std.net.http`.]

#prose[A macro is a list of rules. Each has a pattern and a template, and the first pattern that matches the whole call wins. `$x:expr` stands for an expression, `$( … ),+` repeats, and a `$name` that the pattern does not mention is a new local that cannot clash with yours:]

#listing(lang: "super", (```super
//! Pattern macros are ordinary Super source: `#name { (pattern) => { template } }`.
//! Run: super test examples/doc_macros/main.sr

/// Square any expression; `$x` is evaluated as one unit.
#square {
    ($x:expr) => { $x * $x }
}

/// Largest of one or more values; `$a` and `$b` are hygienic locals.
#max_of {
    ($only:expr) => { $only }
    ($head:expr, $($rest:expr),+) => {
        $a = $head
        $b = #max_of($($rest),+)
        if $a > $b { $a } else { $b }
    }
}

test "user macros are ordinary source" {
    #assert(#square(3) == 9)
    #assert(#square(1 + 2) == 9)
    assert_eq(#max_of(4, 9, 2), 9)
    routes = ["/a", "/b"]
    assert_eq(len(routes), 2)
}
```,))

#listing-gap()
#terminal((```text
$ super test examples/doc_macros/main.sr
Finished  examples/doc_macros/main.sr: 4 assertion(s) passed
Finished  super test: 4 passed, 0 file(s) failed
```,))

#prose[A `+` exports a macro like a function. Section 3.9 of the specification lists the kinds of patterns and what the compiler offers to templates (`#stringify`, `#concat`, `#location`, `#error` and others).]

=== What happens when you run a program

#prose[`super check` reads the program with everything it imports, and reports errors. `super run` then translates it to instructions for Super's virtual machine. The machine counts how often functions are called and loops go round. After 100 calls or 200 rounds, its just-in-time compiler turns that part into machine code, if it works with integers, floats, `bool` and arrays of numbers. Everything else stays in the machine, and the results are the same either way. `SUPER_JIT=off` turns the compiler off, and `super disasm --jit FILE` shows for each function its machine code or the operation that keeps it in the machine.]

#prose[`super build` translates the program to C23 instead, and the C compiler makes an executable of it. That takes longer and gives the fastest program. Use it for what you hand out.]

#prose[`super run --jit` is a third way: it builds an executable like `super build`, keeps it in a cache, and starts it.]

#prose[`super run --watch FILE` keeps a program alive while you edit it. When you save a file, the next call of a function runs its new version. `state` keeps its values, and all other module variables are computed again. A function that is running already goes on with its old code, so put the work of an endless loop into a function that the loop calls:]

#recipe[#listing(lang: "super", (```super
use std.sys.time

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
```,))]

#prose[Start this with `super run --watch ticks.sr`, change the text in `step` and save: the next line has the new text, and the count goes on. A mistake in the source is reported, and the program goes on with the code it has.]

#prose[That completes the tour of the language. The next part uses it.]

#part-end(2)

= Part III — The Standard Library Cookbook

#prose[This part is a cookbook. Each chapter takes one corner of the library and shows complete programs: paste one into a file, run it with `super run`, and test it with `super test`. The output under a program is what it printed.]

#prose[The library is written in Super. Every file under `stdlib/` has its own `test` blocks, so you can open one and see how it is used.]

== Before you start

#prose[*Imports.* The modules are grouped, and the group is part of the import:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Group],
  [Import lines],
  [core],
  [`use std.core.str`, `use std.core.bytes`, `use std.core.collections`, `use std.core.regex`, `use std.core.uuid`, `use std.core.tasks`, `use std.core.cache`, `use std.core.trie`, `use std.core.fuzzy`, `use std.core.graph`, `use std.core.sketch`],
  [fmt],
  [`use std.fmt.json`, `use std.fmt.csv`, `use std.fmt.toml`, `use std.fmt.bin`, `use std.fmt.compress`, `use std.fmt.cbor`, `use std.fmt.snappy`, `use std.fmt.markdown`, `use std.fmt.diff`, `use std.fmt.semver`],
  [datetime],
  [`use std.datetime`, `use std.datetime.cron`, `use std.datetime.local`],
  [io],
  [`use std.io.buf`, `use std.io.poll`, `use std.io.stdio`, `use std.io.archive`, `use std.io.walk`, `use std.io.watch`; on Linux also `std.sys.epoll` and `std.sys.io_uring`],
  [net],
  [`use std.net.http`, `use std.net.ws`, `use std.net.tcp`, `use std.net.udp`, `use std.net.url`, `use std.net.retry`, `use std.net.ratelimit`, `use std.net.jsonrpc`],
  [db],
  [`use std.db.sqlite`, `use std.db.pg`, `use std.db.mysql`, `use std.db.redis`, `use std.db.clickhouse`, `use std.db.migrate`],
  [game],
  [`use std.game.ecs`, `use std.game.app`, `use std.game.physics2d`, `use std.game.ai`, `use std.game.tilemap`, `use std.game.assets`, `use std.game.fx`],
  [sec],
  [`use std.sec.crypto`, `use std.sec.encoding`, `use std.sec.jwt`, `use std.sec.hash`, `use std.sec.sha2`, `use std.sec.pq`, `use std.sec.x509`, `use std.sec.otp`, `use std.sec.merkle`],
  [math],
  [`use std.math.core`, `use std.math.linalg`, `use std.math.rand`, `use std.math.noise`, `use std.math.stats`, `use std.math.geom`, `use std.math.quat`, `use std.math.complex`, `use std.math.bigint`, `use std.math.rational`, `use std.math.color`],
  [diag],
  [`use std.diag.test`, `use std.diag.log`, `use std.diag.metrics`, `use std.diag.sim`, `use std.diag.model`, `use std.diag.trace`],
  [interfaces],
  [`use std.cli.cmd` (also `use std.cli` or `use std.clap`), `use std.tui`, `use std.gui`, `use std.gui.widgets`],
)

#prose[*Names.* After `use std.sec.crypto` you can write `sha256_hex(x)` or `crypto.sha256_hex(x)`. The long form is needed when two imported modules export the same name: `std.fmt.bin` and `std.fmt.compress` both have an `adler32`, and a bare `adler32(…)` is then E0102. Write `bin.adler32(…)` or `compress.adler32(…)`. A local variable hides an imported function of the same name.]

#prose[*Changes.* A method that changes its value is called with `@`: `@room.join(101)`, `@w.spawn()`. The others are called without: `w.count()`.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 16. `std.core` and `std.fmt`: text, containers, bytes, and wire formats

#prose[`core` has text, containers, byte buffers, regular expressions, and UUIDs. `fmt` turns values into JSON, CSV, TOML, binary frames, and compressed data, and back again.]

=== 16.1 A text toolkit

#prose[Everything in `std.core.str` is a plain function over `str`, so `trim(x)` and `x.trim()` are the same. This recipe turns a title into a URL slug, pulls cells out of a comma-separated line, and parses a number with a fallback.]

#listing(lang: "super", (```super
use std.core.str

+slug(title: str) : str {
    lowered = to_lower(trim(title))
    replace(lowered, " ", "-")
}

+csv_cell(line: str, n: i64) : str  => trim(split_nth(line, ",", n))

+main() {
    print(slug("  Hello Super World  "))
    print(pad_left("42", 6, "0"))
    print(repeat("=", 12))
    line = "amina, 31 , cairo"
    print("{csv_cell(line, 0)}|{csv_cell(line, 1)}|{csv_cell(line, 2)}")
    age = to_i64(csv_cell(line, 1)) or 0
    print("age + 1 = {age + 1}")
    is_toml = starts_with("super.toml", "super")
    is_sr = ends_with("main.sr", ".sr")
    print("{is_toml} {is_sr}")
}

test "slug normalizes titles" {
    assert_eq(slug("  Hello Super World  "), "hello-super-world")
}

test "csv cell trims whitespace" {
    assert_eq(csv_cell("amina, 31 , cairo", 1), "31")
}
```,))

#prose[Running it prints:]

#recipe[#terminal((```text
hello-super-world
000042
============
amina|31|cairo
age + 1 = 32
true true
```,))]

#prose[`to_i64(...)` returns a value-error type (`i64!`), so the `or 0` is required. `split_nth` reads one field of a delimited line without building an array of every field; reach for `split` only when you truly need every field.]

=== 16.2 Containers: sets, maps, rings, and priority queues

#prose[Arrays and maps are part of the language (Chapter 8). The keys of such a map are text. `std.core.collections` adds containers for the other cases. All of them take values of any type:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Container],
  [What it is for],
  [`HashMap`],
  [Finds a value by a key of any type. Keeps the order in which keys were added.],
  [`Set`],
  [Holds each value once, in the order of adding, with `union`, `intersect` and `difference`.],
  [`SortedMap`],
  [Keeps its keys in order: `first`, `last`, `range(from, to)`, `nth`.],
  [`Deque`],
  [A queue open at both ends.],
  [`RingBuf`],
  [The newest values, up to a fixed number.],
  [`PriorityQueue`],
  [Gives the value with the \*smallest\* priority first.],
  [`LruCache`],
  [A fixed number of entries; the least recently used one goes first.],
  [`IntMap`, `BitSet`, `SpatialGrid`],
  [Integers to integers, a set of small integers, and points on a plane, in plain number arrays.],
)

#listing(lang: "super", (```super
use std.core.collections

Point: Eq, Hash = {
    x: i64
    y: i64

    eq(self, other) : bool => self.x == other.x && self.y == other.y
    hash(self) : i64 => self.x * 31 + self.y
}

+main() {
    seen = Set.of(["ana", "bo", "ana", "cy"])
    print("{seen} has {len(seen)} names")

    names = HashMap.new()
    @names.put(Point{x: 0, y: 0}, "origin")
    @names.put(Point{x: 3, y: 4}, "harbor")
    print(names.get(Point{x: 3, y: 4}) or "nowhere")

    counts = HashMap.new()
    for ["pear", "fig", "pear"] { @counts.update(it, 0, |n| => n + 1) }
    for entry in counts { print("{entry.key}: {entry.value}") }

    prices = SortedMap.new()
    for [30, 10, 20, 40] { @prices.put(it, "lot {it}") }
    print(prices.range(15, 40).map(it.value))

    recent = RingBuf.new(3)
    for 1..6 { @recent.push_overwrite(it) }
    print("the newest are {recent.items()}")

    jobs = PriorityQueue.new()
    @jobs.push(30, "sweep")
    @jobs.push(10, "bake")
    @jobs.push(20, "sell")
    for job in jobs { print("next: {job}") }
}

test "a set holds each value once" {
    s = Set.of([1, 1, 2])
    assert_eq(len(s), 2)
    assert_eq(s, Set.of([2, 1]))
}

test "a deque works at both ends" {
    line = Deque.new()
    @line.push("second")
    @line.push_front("first")
    assert_eq(@line.pop_front(), "first")
    assert_eq(@line.pop(), "second")
    assert_eq(@line.pop(), none)
}
```,))

#listing-gap()
#terminal((```text
{ana, bo, cy} has 3 names
harbor
pear: 2
fig: 1
["lot 20", "lot 30"]
the newest are [3, 4, 5]
next: bake
next: sell
next: sweep
```,))

#prose[A type of your own is a key when it declares `Hash` and `Eq`; without them two values are the same key when all their fields are equal. `for` goes through a copy, so `jobs` still holds its three entries after the loop. What may be missing is an optional: `names.get(…)` when there is no such key, `@line.pop()` when the queue is empty. `or` deals with both.]

=== 16.3 Building and reading binary packets

#prose[`ByteBuf` is a growable byte builder with explicit endianness, and `ByteReader` reads such bytes. Every read returns a value or an error, so a packet that was cut short is a case you handle with `or`.]

#listing(lang: "super", (```super
use std.core.bytes
use std.core.str

+encode_hello(version: i64, id: i64, name: str) {
    buf = ByteBuf.new()
    @buf.put_u8(version)
    @buf.put_u32_be(id)
    @buf.put_u16_le(byte_len(name))
    @buf.put_str(name)
    buf
}

+main() {
    buf = encode_hello(2, 70000, "amina")
    print("packet is {buf.size()} bytes")
    r = reader(buf.data)
    version = @r.read_u8() or 0
    id = @r.read_u32_be() or 0
    n = @r.read_u16_le() or 0
    print("version={version} id={id} name_len={n} left={r.remaining()}")
}

test "packet header round trips" {
    buf = encode_hello(2, 70000, "amina")
    assert_eq(buf.size(), 12)
    r = reader(buf.data)
    assert_eq(@r.read_u8() or 0, 2)
    assert_eq(@r.read_u32_be() or 0, 70000)
    assert_eq(@r.read_u16_le() or 0, 5)
}
```,))

#listing-gap()
#terminal((```text
packet is 12 bytes
version=2 id=70000 name_len=5 left=5
```,))

#prose[The header is 1 + 4 + 2 bytes and the name is 5, hence 12 in total and 5 left for the reader after the header is consumed.]

=== 16.4 Regular expressions for log lines

#prose[`std.core.regex` has character classes, repetition (`+`, `*`, `?`, `{2,5}`), groups, alternatives (`GET|POST`), anchors, and the usual functions for searching. `compile` gives a pattern or an error; `regex_none()` is a pattern that matches nothing. A search takes time in proportion to the text, so a pattern cannot be made to hang by the text it reads. What the engine does not have, such as `\1` or `(?=…)`, is an error of `compile`.]

#listing(lang: "super", (```super
use std.core.regex
use std.core.str

+status_of(line: str) : i64 {
    re = compile("[0-9][0-9][0-9]") or regex_none()
    if is_match(re, line) {
        return to_i64(match_text(re, line)) or 0
    }
    0
}

+main() {
    entries = ["GET /health 200 3ms", "POST /orders 503 120ms", "GET /missing 404 1ms"]
    bad = 0
    for line in entries {
        s = status_of(line)
        if s >= 400 { bad += 1 }
    }
    print("{bad} of 3 requests failed")
    digits = compile("[0-9]+") or regex_none()
    print("matches in first line: {count_matches(digits, entries[0])}")
}

test "status extraction" {
    assert_eq(status_of("POST /orders 503 120ms"), 503)
    assert_eq(status_of("no digits here"), 0)
}
```,))

#listing-gap()
#terminal((```text
2 of 3 requests failed
matches in first line: 2
```,))

#prose[Parts in parentheses are groups. `captures` gives the first match with its groups, `captures_all` every match; `(?<name>…)` gives a group a name. A group that took no part in the match has no text, so `or` can choose between alternatives. `replace_with` calls a function for each match, and `replace_template` fills in `$1` or `${name}`. In a Super string, `{` is written `\{` where it would begin an expression.]

#listing(lang: "super", (```super
use std.core.regex

/// `2026-12-25` as `25.12.2026`, wherever it stands.
+german_dates(text: str) : str {
    date = compile("(?<year>\\d\{4})-(?<month>\\d\\d)-(?<day>\\d\\d)") or regex_none()
    replace_template(date, text, "$\{day}.$\{month}.$\{year}") or text
}

+main() {
    pair = compile("(?<key>\\w+)=(\"([^\"]*)\"|\\S+)") or regex_none()
    line = "level=warn msg=\"disk is full\" free=12"
    for captures_all(pair, line) {
        key = it.named("key") or ""
        value = it.group(3) or it.group(2) or ""
        print("{key}: {value}")
    }
    digits = compile("\\d+") or regex_none()
    print(replace_with(digits, "3 of 20", |m| => "<{m.group(0) or \"\"}>"))
    print(german_dates("from 2026-12-25 to 2027-01-06"))
}

test "dates" {
    assert_eq(german_dates("on 2026-02-03."), "on 03.02.2026.")
    assert_eq(german_dates("no date"), "no date")
}
```,))

#listing-gap()
#terminal((```text
level: warn
msg: disk is full
free: 12
<3> of <20>
from 25.12.2026 to 06.01.2027
```,))

=== 16.5 JSON in both directions

#prose[`JsonObj` writes an object member by member: `@o.str(...)`, `@o.int(...)`, `@o.float(...)`, `@o.bool(...)`. `json_get_int`, `json_get_str`, `json_get_float` and `json_get_bool` pick single members out of a text. They return an optional, so `or` supplies a value for a missing member. In a web handler you will rather use `req.json(Task)`, which fills a struct (Chapter 18).]

#listing(lang: "super", (```super
use std.fmt.json

+order_json(id: i64, customer: str, total: f64, paid: bool) : str {
    o = JsonObj.new()
    @o.int("id", id)
    @o.str("customer", customer)
    @o.float("total", total)
    @o.bool("paid", paid)
    o.end()
}

+main() {
    body = order_json(9001, "Amina", 120.5, true)
    print(body)
    print("valid = {json_valid(body)}")
    id = json_get_int(body, "id") or -1
    who = json_get_str(body, "customer") or "anonymous"
    total = json_get_float(body, "total") or 0.0
    print("{id} {who} {total}")
    missing = json_get_int(body, "coupon") or 0
    print("coupon = {missing}")
    items = "[10, 20, 30]"
    second = json_array_at(items, 1) or "none"
    print("items = {json_array_len(items)}, second = {second}")
}

test "built documents validate and parse back" {
    body = order_json(7, "Bo \"B\"", 9.25, false)
    #assert(json_valid(body))
    assert_eq(json_get_int(body, "id") or -1, 7)
    assert_eq(json_get_str(body, "customer") or "", "Bo \"B\"")
    assert_eq(json_get_bool(body, "paid") or true, false)
}

test "malformed json is rejected" {
    assert_eq(json_valid("{\"a\":1,}"), false)
    #assert(!(json_valid("[1 2]")))
}
```,))

#listing-gap()
#terminal((```text
{"id":9001,"customer":"Amina","total":120.5,"paid":true}
valid = true
9001 Amina 120.5
coupon = 0
items = 3, second = 20
```,))

#prose[`json_valid` checks the whole text: structure, escapes, and that nothing follows the end. Call it first for input that you do not trust.]

=== 16.6 Configuration files: TOML and CSV

#prose[TOML parsing yields a `TomlDoc` with typed getters addressed by dotted key (`server.limits.rate`). CSV parsing yields rows you address by row and column, or by header name once you know the column.]

#listing(lang: "super", (```super
use std.fmt.toml
use std.fmt.csv

+CONFIG = "title = \"inventory\"\n[server]\nhost = \"0.0.0.0\"\nport = 8_080\ntls = true\n[server.limits]\nrate = 2.5\n"

+REPORT = "sku,name,qty\nA-1,Widget,12\nB-2,\"Gadget, large\",3\n"

+main() {
    doc = toml_parse(CONFIG) or TomlDoc.new()
    host = doc.get_str("server.host") or "127.0.0.1"
    port = doc.get_int("server.port") or 80
    tls = doc.get_bool("server.tls") or false
    rate = doc.get_float("server.limits.rate") or 1.0
    print("{host}:{port} tls={tls} rate={rate}")

    rows = csv_parse(REPORT)
    print("rows = {csv_row_count(rows)}")
    print("row 2 name = {csv_cell(rows, 2, 1)}")
    qty_col = csv_col(rows, "qty")
    print("qty column = {qty_col}")
}

test "toml scalars" {
    doc = toml_parse(CONFIG) or TomlDoc.new()
    assert_eq(doc.get_int("server.port") or 0, 8080)
    assert_eq(doc.get_str("title") or "", "inventory")
}

test "csv handles quoted commas" {
    rows = csv_parse(REPORT)
    assert_eq(csv_cell(rows, 2, 1), "Gadget, large")
    assert_eq(csv_get(rows, 1, "qty"), "12")
}
```,))

#listing-gap()
#terminal((```text
0.0.0.0:8080 tls=true rate=2.5
rows = 3
row 2 name = Gadget, large
qty column = 2
```,))

#prose[Quoted fields keep their commas (`"Gadget, large"` stays one cell), and underscores in TOML integers (`8_080`) are honored.]

#prose[`toml_parse` fails with the line when a key or a table is given twice, when a line goes on after its value, and when a text or a list is not closed. `csv_parse` always gives rows; use `csv_try_parse` for files that you do not trust, which fails when a quote is not closed.]

=== 16.7 Compact frames: varints, zigzag, and checksums

#prose[`std.fmt.bin` is the toolbox for hand-rolled protocols: LEB128-style varints, zigzag encoding for signed numbers, a length-prefixed `frame`/`unframe` pair, and `adler32` and `fnv1a32` checksums over byte arrays.]

#listing(lang: "super", (```super
use std.fmt.bin

+main() {
    payload = [1, 2, 3, 250]
    wire = frame(payload)
    back = unframe(wire) or []
    print("framed {bin_len(wire)} bytes, decoded {bin_len(back)} bytes")

    enc = varint_encode(300)
    first = varint_decode(enc, 0) or -1
    print("300 -> {bin_len(enc)} bytes -> {first}")
    print("zigzag(-3) => {zigzag_encode(-3)}")
    print("adler32 = {adler32(payload)}")
}

test "frame round trip" {
    back = unframe(frame([9, 8, 7])) or []
    assert_eq(bin_len(back), 3)
    assert_eq(back[0], 9)
}

test "varints are compact" {
    assert_eq(bin_len(varint_encode(127)), 1)
    assert_eq(bin_len(varint_encode(128)), 2)
    assert_eq(varint_decode(varint_encode(1234567890), 0) or -1, 1234567890)
}
```,))

#listing-gap()
#terminal((```text
framed 9 bytes, decoded 4 bytes
300 -> 2 bytes -> 300
zigzag(-3) => 5
adler32 = 17694977
```,))

#prose[`frame` prefixes the payload with a varint length and appends a four-byte Adler-32 trailer, so a four-byte payload becomes a 1 + 4 + 4 = nine-byte frame. The zigzag code turns small negative numbers into small positive ones: `-3` becomes `5`.]

=== 16.8 Compressed snapshots

#prose[`std.fmt.compress` pairs an LZ4 block codec with CRC-32 and Adler-32. `compress_frame` wraps the compressed bytes with a checksum, and `decompress_frame` verifies it on the way back.]

#listing(lang: "super", (```super
use std.fmt.compress

+main() {
    text = "snapshot-payload-aaaa-bbbb-aaaa"
    packed = compress_frame(text)
    unpacked = decompress_frame(packed) or ""
    print("round trip ok = {unpacked == text}")
    ca = crc32_str("a")
    cb = crc32_str("b")
    print("crc differs = {ca != cb}")
}

test "lz4 round trip" {
    s = "hello hello hello super compress"
    assert_eq(lz4_decompress(lz4_compress(s)) or "", s)
}

test "framed payload carries a checksum" {
    s = "snapshot-payload-aaaa-bbbb-aaaa"
    assert_eq(decompress_frame(compress_frame(s)) or "", s)
}
```,))

#listing-gap()
#terminal((```text
round trip ok = true
crc differs = true
```,))

=== 16.9 Identifiers, logs, metrics, and durations

#prose[`Uuid` produces and parses RFC 4122 identifiers. `Logger` formats structured lines and can be given a fixed clock, which makes log assertions deterministic. `Metrics` keeps counters, gauges, and histograms. `Duration` carries its unit, so a timeout is not mistaken for a count. The literals of the language do too: `250.ms` times a number is a duration again, and one duration divided by another is a number.]

#listing(lang: "super", (```super
use std.core.uuid
use std.diag.log
use std.diag.metrics
use std.sys.time
use std.core.str

+main() {
    id = Uuid.v4()
    shown = id.to_str()
    print("request id has {byte_len(shown)} characters")

    lg = Logger.new("orders")
    @lg.set_clock(1700000000000)
    @lg.info("order created")
    print(lg.last())

    m = Metrics.new()
    @m.histogram("latency_ms", [5.0, 10.0, 50.0])
    for [3.0, 7.0, 12.0, 80.0] { @m.observe("latency_ms", it) }
    @m.inc("orders_total", 1.0)
    seen = m.hist_count("latency_ms")
    print("observations = {seen}")

    budget = Duration.ms(250)
    print("budget = {budget.as_ms()} ms")
    wait = 250.ms
    print("{wait * 3 / 2}, {wait / 40.ms} pauses of 40 ms, {wait % 40.ms} left")
}

test "uuid v4 text form" {
    assert_eq(byte_len(Uuid.v4().to_str()), 36)
    parsed = Uuid.parse("123e4567-e89b-42d3-a456-426614174000") or Uuid.nil()
    assert_eq(parsed.to_str(), "123e4567-e89b-42d3-a456-426614174000")
}

test "deterministic log lines" {
    lg = Logger.new("t")
    @lg.set_clock(0)
    @lg.info("hello")
    assert_eq(lg.last(), "1970-01-01T00:00:00.000Z INFO  [t] hello")
}

test "durations convert" {
    assert_eq(Duration.s(2).as_ms(), 2000)
}
```,))

#listing-gap()
#terminal((```text
request id has 36 characters
2023-11-14T22:13:20.000Z INFO  [orders] order created
observations = 4
budget = 250 ms
375ms, 6 pauses of 40 ms, 10ms left
```,))

#prose[The fixed clock `1700000000000` always renders as `2023-11-14T22:13:20.000Z`, so the same test passes on every machine.]

=== 16.10 Differences, versions, and Markdown

#prose[`std.fmt.diff` compares texts by lines, words or characters, writes and reads unified patches, and merges two changes of the same text. `std.fmt.semver` orders versions and tells which of them satisfy a requirement. `std.fmt.markdown` reads CommonMark, with tables, strikethrough and task lists, into a tree. `to_html` of that tree is safe for text from strangers: HTML in the text is shown as text, and links that would run scripts keep only their text.]

#listing(lang: "super", (```super
use std.core.str
use std.fmt.{diff, markdown, semver}

+main() {
    old = "one\ntwo\nthree\n"
    new = "one\n2\nthree\nfour\n"
    d = Diff.lines(old, new)
    print("+{d.added()} -{d.removed()}")
    text = d.unified("a/list", "b/list", 1)
    print(text.trim())
    patch = Patch.parse(text) or err { panic err }
    print((patch.apply(old) or "") == new)
    merged = Merge.of(old, "zero\n" + old, new)
    print("{merged.conflicts} conflicts, {merged.text.lines()}")

    wanted = VersionReq.parse("^1.2, <1.9") or VersionReq.any()
    versions = ["1.1.0", "1.4.2", "1.10.0", "2.0.0"].map(Semver.parse(it) or Semver.of(0, 0, 0))
    print(wanted.best(versions) or Semver.of(0, 0, 0))

    page = Markdown.parse("# Notes\n\n- [x] *read* <b>this</b>\n- [bad](javascript:alert)\n")
    print(page.to_html().trim())
}

test "a patch goes both ways" {
    patch = Diff.lines("a\nb\n", "a\nc\n").patch("x", "x", 3)
    assert_eq(patch.apply("a\nb\n") or "", "a\nc\n")
    assert_eq(patch.reverse().apply("a\nc\n") or "", "a\nb\n")
}
```,))

#listing-gap()
#terminal((```text
+2 -1
--- a/list
+++ b/list
@@ -1,3 +1,4 @@
 one
-two
+2
 three
+four
true
0 conflicts, ["zero", "one", "2", "three", "four", ""]
1.4.2
<h1>Notes</h1>
<ul>
<li><input type="checkbox" checked="" disabled="" /> <em>read</em> &lt;b&gt;this&lt;/b&gt;</li>
<li>bad</li>
</ul>
```,))

#prose[A patch that does not fit is an error that names the place. `patch.reverse()` takes a change back.]

=== 16.11 CBOR and Snappy

#prose[`std.fmt.cbor` is a binary relative of JSON (RFC 8949). `encode_sorted` gives equal values equal bytes, which signatures need. `std.fmt.snappy` compresses less than LZMA or DEFLATE do and is quick; `snappy_frame` adds checksums. Give its readers the most bytes that they may produce, so that a small file cannot fill the memory.]

#listing(lang: "super", (```super
use std.core.bytes
use std.fmt.{cbor, snappy}

+main() {
    order = Cbor.Map([KeyValue.of("id", Cbor.Int(7)), KeyValue.of("tags", Cbor.Array([Cbor.Text("new"), Cbor.Text("paid")]))])
    data = order.encode() or err { panic err }
    print("{len(data)} bytes")
    back = Cbor.decode(data) or err { panic err }
    print("{back}")
    print((back.get("id") or Cbor.Null).as_int() or 0)

    page = str_to_bytes((0..100).map("line {it}\n").join(""))
    stream = snappy_frame(page)
    print("{len(page)} bytes, {len(stream)} packed")
    again = snappy_unframe(stream, 10_000) or err { panic err }
    print(again == page)
    stream[20] = stream[20] ^ 1
    _ = snappy_unframe(stream, 10_000) or err { return print(err) }
}
```,))

#listing-gap()
#terminal((```text
20 bytes
{"id": 7, "tags": ["new", "paid"]}
7
790 bytes, 424 packed
true
snappy: the copy at byte 20 begins 108 bytes back, before the data
```,))

=== 16.12 Searches, routes, caches, and estimates

#prose[`Fuzzy` finds texts that contain the letters of a pattern in their order and puts the best first, as the pickers of editors do. `closest` answers "did you mean". A `Trie` finds keys by their beginning, and a `RouteTable` the most specific network of an address. `RecentCache` keeps the entries that were used last. The types in `std.core.sketch` answer questions about streams that are too long to keep: `HyperLogLog` counts different items with a fixed number of small counters, 4096 at the setting below, and an error of about 1.6 %.]

#listing(lang: "super", (```super
use std.core.{cache, fuzzy, sketch, trie}

+main() {
    for Fuzzy.of("sbar").rank(["crossbar", "SideBar", "ruler"]) { print(it.marked("[", "]")) }
    print(closest("instal", ["install", "remove"]) or "?")

    pages = Trie[i64].new()
    _ = @pages.put("/docs", 1)
    _ = @pages.put("/docs/install", 2)
    print(pages.keys_with("/docs/"))
    routes = RouteTable[str].new()
    _ = @routes.put("10.0.0.0/8", "inside") or err { panic err }
    _ = @routes.put("0.0.0.0/0", "outside") or err { panic err }
    print("{routes.lookup(\"10.1.2.3\") or \"?\"} {routes.lookup(\"9.9.9.9\") or \"?\"}")

    squares = RecentCache[i64, i64].new(2) or err { panic err }
    for [3, 4, 3, 5, 3] { _ = @squares.get_or(it, |n| => n * n) or 0 }
    print("{squares.keys()} {squares.usage().hits} hits")

    visitors = HyperLogLog.new(12) or err { panic err }
    for 0..50000 { @visitors.add("guest {it % 10000}") }
    count = visitors.count()
    print(count > 9500 && count < 10500)
}
```,))

#listing-gap()
#terminal((```text
[S]ide[Bar]
cros[sbar]
install
["/docs/install"]
inside outside
[5, 3] 2 hits
true
```,))

#prose[`TimedCache` also forgets entries after a time. It takes the time as an argument, so that a test need not wait.]

=== 16.13 Graphs

#prose[Nodes and edges of a `Graph` are numbers. It has searches, shortest paths, components, bridges, spanning trees, matching and maximum flow; none of them recurses.]

#listing(lang: "super", (```super
use std.core.graph

+main() {
    roads = Graph.undirected(5)
    for [.{a: 0, b: 1, km: 2.5}, .{a: 1, b: 2, km: 1.0}, .{a: 0, b: 2, km: 4.0}, .{a: 2, b: 3, km: 1.5}] {
        _ = @roads.add_edge(it.a, it.b, it.km) or err { panic err }
    }
    paths = roads.dijkstra(0) or err { panic err }
    print("{paths.distance(3)} over {paths.nodes_to(3)}")
    print(paths.distance(4) == none)

    // Step 3 needs 1 and 2, and those need 0.
    steps = Graph.directed(4)
    for [[0, 1], [0, 2], [1, 3], [2, 3]] { _ = @steps.connect(it[0], it[1]) or err { panic err } }
    when steps.topological_sort() or err { panic err } {
        Ordering.Sorted { order } => print(order)
        Ordering.Cyclic { cycle } => print("a circle: {cycle}")
    }
}
```,))

#listing-gap()
#terminal((```text
5 over [0, 1, 2, 3]
true
[0, 1, 2, 3]
```,))

=== 16.14 Groups of tasks

#prose[Chapter 14 shows tasks and channels. `std.core.tasks` has the usual groups of them. Each work is a function without parameters that may fail.]

#listing(lang: "super", (```super
use std.core.tasks
use std.sys.time

/// A page that takes `ms` milliseconds to come.
load(name: str, ms: i64) : str! {
    ensure name != "" else { fail "no name" }
    sleep_ms(ms)
    "<{name}>"
}

+main() {
    print(all([|| => load("a", 20), || => load("b", 5)]) or err { panic err })
    print(race_ok([|| => load("far", 2000), || => load("near", 5), || => load("", 0)]) or err { panic err })
    print(within(20.ms, || => load("slow", 2000)) or "too late")
    names = ["a", "b", "c", "d", "e"]
    print(limited(2, names.map(|name| => || => load(name, 5))) or err { panic err })
    _ = all([|| => load("a", 1), || => load("", 1)]) or err { return print("failed: {err}") }
}
```,))

#listing-gap()
#terminal((```text
["<a>", "<b>"]
<near>
too late
["<a>", "<b>", "<c>", "<d>", "<e>"]
failed: no name
```,))

#prose[`all` gives the results in the order of the works and ends at the first error; `limited` does the same with a few at a time. `race` takes what ends first, `race_ok` the first that does not fail. `within` gives up after a time.]

#prose[A running task cannot be stopped from outside. The works that lost a race run on beside the program until they end, and what they still do happens. Give the group a `Stop` as its last argument, and look at `stop.asked()` in the works, to end them early.]

=== 16.15 The time zone of this system

#prose[`system_zone()` of `std.datetime.local` finds the zone in `TZ`, `/etc/localtime` or `/etc/timezone`. When it finds none, the zone is UTC and `problem` says why. `zone_load("Africa/Cairo")` reads a zone file, and `zone_from_rule` a rule as in `TZ`.]

#recipe[#listing(lang: "super", (```super
use std.datetime
use std.datetime.local

+main() {
    rule = zone_from_rule("CET-1CEST,M3.5.0,M10.5.0/3") or err { panic err }
    for [1_767_225_600, 1_782_864_000] { print(ZonedDateTime.from_unix(it, rule)) }
}

test "this system has a zone" {
    here = system_zone()
    #assert(here.source != "" || here.problem != "")
}
```,))
#terminal((```text
2026-01-01T01:00:00+01:00
2026-07-01T02:00:00+02:00
```,))]

=== 16.16 Simulated disks, checked designs, and traces

#prose[Code that takes a `Files`, a `Clock` or an `Entropy` from `std.diag.sim` can be tested with a disk that fails or a machine that stops at any operation. The test below stops it at each step of a save. `std.diag.model` visits every state that a small model can reach and shows the shortest way to a broken rule; here it finds the count that is lost when two programs read before either writes. `std.diag.trace` follows a request through several programs and sends what it measured to a collector that takes OTLP.]

#listing(lang: "super", (```super
use std.core.str
use std.diag.{model, sim, trace}

save(@files: Files, text: str) : bool! {
    @files.write_atomic("notes", text) or err { fail err }
}

/// Two programs that read a number and write it back one larger.
Shared = { value: i64 = 0, read: [i64] = [-1, -1], done: [bool] = [false, false] }

step(s: Shared, who: i64) : Shared {
    if s.read[who] < 0 {
        s.read[who] = s.value
    } else {
        s.value = s.read[who] + 1
        s.done[who] = true
    }
    s
}

+main() {
    counter = Model[Shared, i64].new([Shared{}], |s| => [0, 1].keep(!s.done[it]), |s, who| => step(s, who))
        .may_end(|s| => s.done == [true, true])
        .invariant("no count is lost", |s| => s.done != [true, true] || s.value == 2)
    verdict = counter.check()
    path = verdict.counterexample() or panic "nothing found"
    print("wrong after the steps {path.actions()}")

    seeds = SeededEntropy.new(1)
    tracer = Tracer.new(@seeds) or err { panic err }
    order = @tracer.root("GET /orders", 1_000)
    query = @tracer.child(order.context, "load orders", 2_000)
    @query.finish(5_000)
    @order.finish(9_000)
    spans = MemSpans{}
    _ = @spans.export([query, order])
    print(spans.tree().trim())
}

test "a crash leaves the old or the new text" {
    for n in 1..6 {
        files = FaultyFiles.new()
        #assert(@save(@files, "old") or false)
        @files.crash_at(n)
        _ = save(@files, "new")
        @files.restart()
        #assert(["old", "new"].contains(@files.read("notes") or "?"))
    }
}
```,))

#listing-gap()
#terminal((```text
wrong after the steps [0, 1, 0, 1]
GET /orders 0.008 ms
  load orders 0.003 ms
```,))

#prose[The verdict `Proved` means that all states were seen. When a limit ended the search it is `Bounded`, and says so.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 17. `std.io`: buffers, `io_uring`, `epoll`, and event loops

#prose[This chapter is for programs that speak a protocol of their own. For a web server you do not need it: `App.serve` in Chapter 18 has its own event loop.]

#prose[`std.io.poll` tells you which of many sockets are ready. It uses epoll or io\_uring on Linux, kqueue on macOS and FreeBSD, and WSAPoll on Windows. `std.io.buf` supplies fixed-capacity byte rings and `std.io.stdio` wraps process streams; `std.sys.epoll` and `std.sys.io_uring` exist on Linux only. The recipes connect to the same machine only.]

=== 17.0 Process stdio

#prose[`print` writes a line to standard output. `std.io.stdio` has the rest: standard error, output without a line end, flushing, and reading from standard input:]

#recipe[#listing(lang: "super", (```super
use std.io.stdio

+main() {
    stdout.write_str("ready\n") or 0
    eprint("diag: waiting for a line\n") or 0
    line = stdin.read_line() or "eof"
    stdout.write_str("got={line}\n") or 0
    stdout.flush() or false
}
```,))
#terminal((```text
$ echo tea | super run stdio.sr
ready
diag: waiting for a line
got=tea
```,))]

=== 17.1 Ring buffers for byte streams

#prose[`RingWriter` accepts bytes until it is full and answers `false` when it refuses one; `RingReader` takes bytes out of an array. Both have a fixed size.]

#listing(lang: "super", (```super
use std.io.buf

+main() {
    out = RingWriter.new(8)
    for 1..11 {
        stored = @out.push(it * 10)
        if !stored { print("full after {out.len()} bytes") }
    }
    first = @out.pop()
    print("popped {first}, {out.remaining()} slot free")

    incoming = RingReader.from_bytes([7, 8, 9])
    total = 0
    while incoming.available() > 0 {
        total += @incoming.read_byte()
    }
    print("drained sum = {total}")
}

test "writer refuses bytes once full" {
    w = RingWriter.new(2)
    #assert(@w.push(1))
    #assert(@w.push(2))
    #assert(!(@w.push(3)))
    assert_eq(@w.pop(), 1)
    #assert(@w.push(3))
}
```,))

#listing-gap()
#terminal((```text
full after 8 bytes
full after 8 bytes
popped 10, 1 slot free
drained sum = 24
```,))

#prose[Ten pushes into a writer of size 8: the last two are refused. That is the moment to send what is there.]

=== 17.2 `io_uring`: submit, complete, repeat

#prose[`IoUring.new()` asks the kernel for a submission/completion ring pair. `submit_nop` queues a no-op tagged with a token of your choosing, `wait(max, timeout_ms)` returns the completions, and `is_native()` tells you whether this is a real ring of the kernel or the replacement on top of epoll, which the library uses where the kernel refuses a ring. The same token-based API drives socket polls through `poll_add`.]

#listing(lang: "super", (```super
use std.sys.io_uring

+main() {
    ring = IoUring.new() or err {
        print("io_uring unavailable: {err}")
        return
    }
    submitted = @ring.submit_nop(42) or err { false }
    ready = ring.wait(4, 0) or err { [] }
    print("submitted={submitted} completions={len(ready)}")
    print("native ring = {ring.is_native()}")
    @ring.close()
}

test "nop completes with its token" {
    ring = IoUring.new() or err {
        assert_eq(1, 1)
        return
    }
    _ = @ring.submit_nop(73)
    ready = ring.wait(4, 0) or err { [] }
    assert_eq(ready[0].token, 73)
    #assert(@ring.close())
}
```,))

#listing-gap()
#terminal((```text
submitted=true completions=1
native ring = true
```,))

#prose[The `or err { … }` on `IoUring.new()` handles a system that offers neither.]

=== 17.3 `epoll`: a real loopback echo

#prose[This recipe stands up a listener, connects a client to it, and uses a single `Epoll` instance to learn \*when\* each socket is ready, then echoes a message back. The tokens (`1`, `2`) are values you choose when registering a socket; they come back with every readiness event so you can tell sockets apart without a lookup table.]

#listing(lang: "super", (```super
use std.sys.epoll
use std.net.tcp
use std.core.bytes

+ADDR = "127.0.0.1:39911"

+main() {
    listener = TcpListener.bind(ADDR) or err {
        print("sockets unavailable: {err}")
        return
    }
    ep = Epoll.new() or err { return }
    @ep.add(listener.fd, EPOLL_IN, 1) or err { return }

    client = TcpStream.connect(ADDR) or err { return }
    ready = ep.wait(8, 1000) or err { return }
    print("listener events: {len(ready)}, token {ready[0].token}")

    conn = @listener.accept() or err { return }
    @client.write_str("ping") or err { return }
    @ep.add(conn.fd, EPOLL_IN, 2) or err { return }
    ready2 = ep.wait(8, 1000) or err { return }
    print("connection token: {ready2[0].token}")

    data = @conn.read(64) or err { return }
    @conn.write(data) or err { return }
    echoed = @client.read(64) or err { return }
    print("echoed: {bytes_to_str(echoed)}")
    @ep.close()
}

test "readiness flags classify events" {
    #assert(epoll_readable(EPOLL_IN))
    #assert(!(epoll_writable(EPOLL_IN)))
    #assert(epoll_failed(EPOLL_HUP))
}
```,))

#listing-gap()
#terminal((```text
listener events: 1, token 1
connection token: 2
echoed: ping
```,))

#prose[`EPOLL_IN`, `EPOLL_OUT`, `EPOLL_ERR`, `EPOLL_HUP`, and `EPOLL_EDGE` are bit flags, and `epoll_readable`, `epoll_writable`, and `epoll_failed` classify an event mask for you. Add `EPOLL_EDGE` to a registration when you want edge-triggered delivery, and call `socket_set_nonblock(fd, true)` on the socket first.]

=== 17.4 A multi-client event loop

#prose[For many clients, use one `Epoll`, one token per socket, and a loop that handles whichever token comes back. Token `0` is the listener; every accepted connection registers with its own file descriptor as its token.]

#listing(lang: "super", (```super
use std.sys.epoll
use std.net.tcp
use std.core.bytes

+ADDR = "127.0.0.1:39912"
+CLIENTS = 3

+main() {
    listener = TcpListener.bind(ADDR) or err {
        print("sockets unavailable: {err}")
        return
    }
    ep = Epoll.new() or err { return }
    @ep.add(listener.fd, EPOLL_IN, 0) or err { return }

    peers = []
    for 0..CLIENTS {
        @peers.push(TcpStream.connect(ADDR) or err { return })
    }

    conns = []
    handled = 0
    spins = 0
    while handled < CLIENTS && spins < 50 {
        spins += 1
        ready = ep.wait(16, 200) or err { return }
        for ev in ready {
            token = ev.token
            if token == 0 {
                conn = @listener.accept() or err { return }
                @conns.push(conn)
                @ep.add(conn.fd, EPOLL_IN, conn.fd) or err { return }
                slot = len(conns) - 1
                @peers[slot].write_str("hello from client {slot}")
            } else {
                for c in conns {
                    if c.fd == token {
                        data = @c.read(64) or err { return }
                        print("a client said: {bytes_to_str(data)}")
                        @ep.remove(c.fd) or err { return }
                        handled += 1
                    }
                }
            }
        }
    }
    print("handled {handled} of {CLIENTS} clients")
    @ep.close()
}

test "event flags are distinct bits" {
    assert_eq(EPOLL_IN | EPOLL_OUT, 5)
    #assert(epoll_readable(EPOLL_IN | EPOLL_OUT))
}
```,))

#listing-gap()
#terminal((```text
a client said: hello from client 0
a client said: hello from client 1
a client said: hello from client 2
handled 3 of 3 clients
```,))

#prose[Keep the work per event short, since all other clients wait for it, and remove a socket (`@ep.remove(fd)`) before you close it. The limit on `spins` only makes sure that this example ends.]

=== 17.5 `std.io.poll`: the same on every system

#prose[`std.io.poll` offers the same loop as `PollLoop`, on every system. Its methods mirror `Epoll` one for one — `register` is `add` (and it switches the socket to non-blocking mode for you), `update` is `modify`, `unregister` is `remove`, and `wait` and `close` are unchanged:]

#book-table(
  columns: (1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [`PollLoop`],
  [`Epoll` equivalent],
  [Meaning],
  [`POLL_READ`],
  [`EPOLL_IN`],
  [the socket has bytes to read or a connection to accept],
  [`POLL_WRITE`],
  [`EPOLL_OUT`],
  [the socket can accept more bytes],
  [`POLL_ERROR`],
  [\`EPOLL\_ERR \\],
  [EPOLL\_HUP\`],
  [the peer failed or hung up],
  [`poll_can_read(m)`],
  [`epoll_readable(m)`],
  [classify a returned mask],
)

=== 17.6 Walking and watching directories

#prose[`std.io.walk` goes through a directory in the order of the names, can leave out what `.gitignore` names, and knows patterns such as `src/**/*.sr`. `std.io.watch` compares two looks at a tree and tells what was created, modified, removed or renamed. `MemTree` is a tree in memory for tests; a program takes `DiskTree{}`.]

#listing(lang: "super", (```super
use std.io.{walk, watch}

+main() {
    tree = MemTree.of({"app/.gitignore": "*.log\nbuild/\n", "app/main.sr": "main() \{}", "app/run.log": "x", "app/build/out.c": "x"})
    walker = Walker.new(tree, "app")
    @walker.use_gitignore()
    before = TreeSnapshot.take([walker], TreeSnapshot{}, 100)
    for walker { print(it.path) }

    @tree.rename("app/main.sr", "app/start.sr")
    @tree.put("app/more.sr", "x", 101)
    walker = Walker.new(tree, "app")
    @walker.use_gitignore()
    after = TreeSnapshot.take([walker], before, 102)
    for before.changes_to(after) { print(it.text()) }
}

test "patterns" {
    sources = Glob.compile("src/**/*.\{sr,md}") or err { panic err }
    #assert(sources.matches("src/main.sr"))
    #assert(sources.matches("src/a/b/notes.md"))
    #assert(!sources.matches("main.sr"))
}
```,))

#listing-gap()
#terminal((```text
app
app/.gitignore
app/main.sr
renamed app/main.sr to app/start.sr
created app/more.sr
```,))

#prose[To watch a real directory, make a `Watcher` from the walker and call `wait`. It looks again and again, on every system in the same way, and reports when nothing has changed for a moment.]

=== 17.7 Other programs

#prose[`proc_run` in `std.sys.proc` runs a program to its end. A `ProcCommand` can also start one that runs beside yours, so that the two can talk. No shell reads the arguments.]

#listing(lang: "super", (```super
use std.sys.proc

/// Sort lines with the program `sort`.
sorted(lines: [str]) : str! {
    command = ProcCommand{program: "sort", stdin: ProcStream.Pipe, stdout: ProcStream.Pipe}
    child = command.start() or err { fail err }
    for lines { _ = child.write("{it}\n") or err { fail err } }
    _ = child.close_input() or err { fail err }
    text = child.read_all() or err { fail err }
    status = child.wait() or err { fail err }
    ensure status.ok() else { fail "sort ended with {status.shell_code()}" }
    text
}

+main() {
    print(sorted(["pear", "apple", "fig"]) or err { err })

    // One that takes too long.
    sleeper = ProcCommand{program: "sleep", args: ["30"]}.start() or err { panic err }
    status = sleeper.wait_within(50) or none
    if status == none {
        _ = sleeper.kill() or false
        ended = sleeper.wait() or ProcStatus{}
        print("stopped by signal {ended.signal}")
    }
}
```,))

#listing-gap()
#terminal((```text
apple
fig
pear

stopped by signal 9
```,))

#prose[Each stream leads to your program's own (`Inherit`, the default), to a pipe (`Pipe`) or nowhere (`Null`), and `stderr` can lead to `stdout`. `read_line` gives one line as soon as it is there. With `group: true`, a signal also reaches the programs that the child started. Reading, writing and waiting let your other tasks run. When the last value of a `ProcChild` is gone, its pipes are closed.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 18. `std.net` over HTTP: routers, middleware, and responses

#prose[A web server is an `App` with routes. A route has a function that takes a `Request` and gives a `Response`. Both are ordinary values, so you can test a complete server without opening a socket.]

=== 18.1 A small API

#listing(lang: "super", (```super
use std.net.http

Task = {
    id: i64
    title: str
    done: bool = false
}

NewTask = {
    title: str
}

state tasks = []

+build() : App {
    app = App.new()
    app = @app.get("/tasks", |_req| { ok(tasks) })
    app = @app.post("/tasks", |req| {
        input = req.json(NewTask) or err { return bad_request({error: "{err}"}) }
        task = Task{id: tasks.len() + 1, title: input.title}
        @tasks.push(task)
        created(task)
    })
    app
}

+main() {
    app = build()
    @app.serve("127.0.0.1:8080") or err { panic "{err}" }
}

test "a task is stored" {
    app = build()
    made = @app.handle(request("POST", "/tasks", "{\"title\": \"write\"}"))
    assert_eq(made.status, 201)
    list = @app.handle(request("GET", "/tasks", ""))
    #assert(list.body.contains("write"))
}

test "a wrong body is refused" {
    app = build()
    res = @app.handle(request("POST", "/tasks", "{\"title\": 5}"))
    assert_eq(res.status, 400)
}
```,))

#prose[`ok`, `created`, `bad_request`, `not_found` and the others take a value and write it as JSON; a text is sent as it is. A handler that returns something else than a `Response` does not compile. `req.json(NewTask)` fills the struct or says what is wrong: `title: expected str, found i64`. That goes for everything inside as well: with a field `tags: [str]`, the answer to a wrong list is `tags[1]: expected str, found i64`.]

#prose[`serve` opens the port, answers requests until the program gets Ctrl-C or SIGTERM, lets running requests finish, and returns. `app.handle(request(…))` gives the same answer without a port, which is what the tests use.]

#prose[Routes can also be written as a list, `app = #routes { get "/health" { ok("up") } }`, or as functions with `#get("/health")` on the line before; an `App` finds these by itself. `http.declared_routes()` gives the `App` that has them all, to add more routes or middleware before `@app.serve(…)`.]

#prose[*Many clients.* One event loop watches all connections. A client that is slow or says nothing does not delay the others. Handlers run one after the other, so a handler that computes for a second makes everybody wait for a second. `serve_with` takes a `ServeConfig` with limits for time, header, body and number of connections.]

#prose[*HTTPS and several processors.* HTTPS needs a certificate and a key in two files. `workers(4)` starts four copies of the program that share the port:]

#recipe[#listing(lang: "super", (```super
use std.net.http

+main() : i64 {
    app = App.new()
    app = @app.get("/health", |_req| { ok("up") })
    config = ServeConfig.defaults()
    config = @config.tls("cert.pem", "key.pem").redirect_http("0.0.0.0:8080").workers(4)
    @app.serve_with("0.0.0.0:8443", config) or err {
        print("server failed: {err}")
        return 1
    }
    0
}
```,))]

#prose[*When something goes wrong.* A panic in a handler ends its process, because nobody knows what state it left behind. The client whose request it was still gets a 500, and those that wait get a 503 that asks them to come back. With several workers the others go on, and a new one takes the place of the one that ended. With one worker, add `.restart_on_crash()` to the config for that. A request that waits longer than `queue_timeout` (10 seconds) for a handler gets a 503 as well, so a flood of requests does not make everybody wait for ever.]

#prose[New certificate files are picked up without a restart. Workers are processes and share no memory, so with more than one, a `state` such as `tasks` above belongs into a database (18.4).]

#prose[All of this works under `super run` and in a program made with `super build`.]

=== 18.2 A router and a handler you can test

#prose[`App` uses a `Router`, and you can use one yourself, for instance to test routes on their own. It turns a method and a path into a number that you chose, and remembers the parts of the path written as `:name`:]

#listing(lang: "super", (```super
use std.net.http
use std.fmt.json

+ROUTE_HEALTH = 1
+ROUTE_LIST = 2
+ROUTE_CREATE = 3
+ROUTE_SHOW = 4

+build_router() : Router {
    r = Router.new()
    @r.add("GET", "/health", ROUTE_HEALTH)
    @r.add("GET", "/tasks", ROUTE_LIST)
    @r.add("POST", "/tasks", ROUTE_CREATE)
    @r.add("GET", "/tasks/:id", ROUTE_SHOW)
    r
}

+handle(r: Router, req: Request) : Response {
    m = r.match(req.method, req.path)
    if m.status == 405 { return method_not_allowed({error: "method not allowed"}) }
    if m.status != 200 { return not_found({error: "no such route"}) }
    if m.id == ROUTE_HEALTH { return ok({status: "ok"}) }
    if m.id == ROUTE_LIST { return ok([]) }
    if m.id == ROUTE_CREATE {
        title = json_get_str(req.body, "title") or ""
        if title == "" { return bad_request({error: "title required"}) }
        return created({id: "1", title: title})
    }
    ok({id: route_param(m, "id"), title: "demo"})
}

+main() {
    r = build_router()
    print(render(handle(r, request("GET", "/health", ""))))
    fresh = handle(r, request("POST", "/tasks", "{\"title\":\"Ship Super\"}"))
    print("{fresh.status} {fresh.body}")
    shown = handle(r, request("GET", "/tasks/42?verbose=1", ""))
    print("{shown.status} {shown.body}")
    wrong = handle(r, request("DELETE", "/tasks", ""))
    print("{wrong.status}")
}

test "unknown paths are 404 and wrong verbs are 405" {
    r = build_router()
    assert_eq(handle(r, request("GET", "/nope", "")).status, 404)
    assert_eq(handle(r, request("DELETE", "/tasks", "")).status, 405)
}
```, ```super
test "creating a task validates the body" {
    r = build_router()
    bad = handle(r, request("POST", "/tasks", "{}"))
    assert_eq(bad.status, 400)
    good = handle(r, request("POST", "/tasks", "{\"title\":\"x\"}"))
    assert_eq(good.status, 201)
}

test "bearer middleware guards routes" {
    req = req_with_header(request("GET", "/tasks", ""), "Authorization", "Bearer s3cret")
    guard = mw_require_token(req, "s3cret") or ok("pass")
    assert_eq(guard.status, 200)
    anon = mw_require_token(request("GET", "/tasks", ""), "s3cret") or ok("pass")
    assert_eq(anon.status, 401)
}
```,))

#listing-gap()
#terminal((```text
HTTP/1.1 200 OK
Content-Type: application/json
Content-Length: 15

{"status":"ok"}
201 {"id":"1","title":"Ship Super"}
200 {"id":"42","title":"demo"}
405
```,))

#prose[The router tells three cases apart: a route that fits (`200`), a path that exists with another method (`405`), and no such path (`404`).]

=== 18.3 Before and after a handler

- `@app.use(Mw.Logger)` adds a step that sees every request and response. There are ready ones: `@app.use_bearer(token)`, `@app.use_cors(origins, false)`, `@app.use_rate_limit(rate, burst)`, `@app.use_max_body(bytes)`, `@app.use_hsts(…)`, `@app.use_csp(…)`.
- With `use_cors(origins, true)`, browsers send cookies along, but only from origins that the list names. An origin that only `"*"` lets in gets no credentials.
- `req_client_ip(req)` is the address of the client, and `use_rate_limit` counts by it. Behind a proxy, name it with `@app.trust_proxies(["10.0.0.0/8"])`; from anybody else, `X-Forwarded-For` is ignored.
- A group's steps also hold for paths written with escapes: `/%61dmin/users` is in the group `/admin`.
- For uploads, `multipart_parse(req.bytes(), boundary)` reads the parts of a form, and `mp_bytes(form, name)` gives a file as it was sent. `req.bytes()` keeps what is not text.
- A `panic` in a handler ends the server. Answer errors with a response; a panic is for faults in the program.
- With a router of your own, call the check first: `mw_require_token(req, token)` gives the response that refuses the request, or `none`.
- `with_header` and `with_cookie` add to a finished response. `query_get(req.path, "page")` reads one parameter of the address.
- For a stream or a WebSocket, a handler returns `takeover(|conn| { … })` and then has the connection to itself, beside all others.

=== 18.4 Keeping data: a database

#prose[`std.db.sqlite` keeps data in a file, with nothing to install. The values go in as parameters, never as part of the SQL text, and rows come back as structs:]

#listing(lang: "super", (```super
use std.db.sqlite
use std.db.migrate

+Task = {
    id: i64
    title: str
    done: bool = false
}

FIRST = "CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, done BOOLEAN NOT NULL DEFAULT 0)"

+open_store(path: str) : Sqlite! {
    db = Sqlite.open(path) or err { fail err }
    migrate(db, [Migration{version: 1, name: "tasks", up: FIRST}]) or err { fail err }
    db
}

+main() {
    db = open_store(":memory:") or err { panic "{err}" }
    for ["write a chapter", "tea'; DROP TABLE tasks"] {
        db.run("INSERT INTO tasks (title) VALUES (?)", [it]) or err { panic "{err}" }
    }
    db.run("UPDATE tasks SET done = 1 WHERE id = ?", [1]) or err { panic "{err}" }

    tasks = db.query(Task, "SELECT * FROM tasks ORDER BY id", []) or err { panic "{err}" }
    for tasks { print("{it.id} {it.title} {it.done}") }

    db.tx(|c| {
        c.run("DELETE FROM tasks", []) or err { fail err }
        fail "changed my mind"
    }) or err { print("not deleted: {err}") }
    print(db.value("SELECT count(*) FROM tasks", []) or 0)
}
```,))

#listing-gap()
#terminal((```text
1 write a chapter true
2 tea'; DROP TABLE tasks false
not deleted: changed my mind
2
```,))

#prose[`tx` runs a function in a transaction and takes everything back if the function fails. `migrate` brings the tables up to date: it remembers in the database which steps have run, and refuses a step that was edited afterwards. Use a file name instead of `":memory:"` to keep the data.]

#prose[`std.db.pg` (PostgreSQL) and `std.db.mysql` have the same methods. `Pg` and `Mysql` keep several connections open and share them between tasks. What one task leaves behind on a connection, such as a setting, a lock or a temporary table, is gone before the next one gets it; `db.session()` holds one connection for as long as you need it. `std.db.redis` and `std.db.clickhouse` speak to Redis and ClickHouse.]

=== 18.5 Rate limits and JSON-RPC

#prose[`Rate.new(60, Duration.min(1), 2)` means 60 a minute, and at most 2 at once. A `KeyedLimiter` counts for each caller and remembers at most as many as you say. The time is an argument; a server passes `monotonic_ns()`. `std.net.jsonrpc` has the messages of JSON-RPC 2.0 without a connection: `handle` takes the text that came in and gives the text to send back, or nothing for a notification.]

#listing(lang: "super", (```super
use std.fmt.json
use std.net.{jsonrpc, ratelimit}
use std.sys.time

Pair = { a: i64, b: i64 }

add(params: str) : RpcReply {
    pair = json_decode(Pair, params) or err { return RpcReply.Fail(RpcError.invalid_params("{err}")) }
    RpcReply.ok(pair.a + pair.b)
}

+main() {
    rate = Rate.new(60, Duration.min(1), 2) or err { panic err }
    limits = KeyedLimiter.new(rate, 100_000)
    second = 1_000_000_000
    for now in [0, 0, 0, second] {
        answer = @limits.take("10.0.0.7", now, 1)
        print(answer.allowed)
    }

    methods = RpcMethods.new()
    _ = @methods.on("add", add) or err { panic err }
    print(methods.handle("\{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"add\",\"params\":\{\"a\":2,\"b\":3}}") or "nothing")
    print(methods.handle("\{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"sub\"}") or "nothing")
}
```,))

#listing-gap()
#terminal((```text
true
true
false
true
{"jsonrpc":"2.0","id":1,"result":5}
{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"Method not found","data":"sub"}}
```,))

#prose[For language servers and similar programs, `RpcDecoder` cuts a stream into messages, one a line or with a `Content-Length` before each.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 19. `std.net` over WebSocket: handshakes, frames, and rooms

#prose[`std.net.ws` implements WebSocket (RFC 6455) as functions over byte arrays: the handshake, the coding of frames, and a list of who is in a room. They need no socket, so they are easy to test.]

=== 19.1 Handshake, codec, and fan-out

#prose[This recipe makes the handshake for the RFC's sample key, joins three clients to a `WsRoom`, encodes a text frame, decodes it again, and builds a close frame. `broadcast` shows the standard fan-out shape: encode *once*, then queue the same bytes for every subscriber except the sender.]

#listing(lang: "super", (```super
use std.net.ws
use std.core.str

+broadcast(room: WsRoom, sender: i64, message: str) : i64 {
    wire = ws_encode(ws_text(message), 0) or []
    delivered = 0
    for client in room.subscribers() {
        if client != sender {
            delivered += 1
        }
    }
    delivered * len(wire)
}

+main() {
    reply = ws_upgrade_response("dGhlIHNhbXBsZSBub25jZQ==") or "handshake failed"
    print(reply)

    room = WsRoom.new(8)
    @room.join(101)
    @room.join(102)
    @room.join(103)
    print("{room.count} clients in the room")
    bytes_out = broadcast(room, 101, "hello team")
    print("fan-out from 101 queued {bytes_out} bytes")

    wire = ws_encode(ws_text("hi room"), 0) or []
    frame = ws_decode(wire) or ws_close(WS_CLOSE_PROTOCOL_ERROR, "bad frame")
    print("decoded: {ws_text_of(frame)}")
    bye = ws_close(WS_CLOSE_NORMAL, "bye")
    print("close code: {ws_close_code(bye)}")
}

test "handshake derives the RFC 6455 accept key" {
    reply = ws_upgrade_response("dGhlIHNhbXBsZSBub25jZQ==") or ""
    assert_eq(find(reply, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=") >= 0, true)
}

test "text frames round trip" {
    wire = ws_encode(ws_text("ping"), 0) or []
    assert_eq(ws_text_of(ws_decode(wire) or ws_close(1002, "x")), "ping")
}

test "rooms deduplicate members and fan out" {
    room = WsRoom.new(4)
    #assert(@room.join(1))
    #assert(!(@room.join(1)))
    @room.join(2)
    assert_eq(broadcast(room, 1, "x"), 3)
    #assert(@room.leave(1))
    assert_eq(room.count, 1)
}
```,))

#listing-gap()
#terminal((```text
HTTP/1.1 101 Switching Protocols
Upgrade: websocket
Connection: Upgrade
Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=


3 clients in the room
fan-out from 101 queued 24 bytes
decoded: hi room
close code: 1000
```,))

#prose[Details worth knowing:]

- `ws_encode(frame, mask_key)` takes a mask key because clients must mask and servers must not; pass `0` on the server side.
- `ws_decode` returns a value-error, so a malformed frame becomes an ordinary failure you convert into a close frame with `WS_CLOSE_PROTOCOL_ERROR`.
- Control frames (`ws_ping`, `ws_pong`, `ws_close`) are capped at 125 bytes of payload by the protocol; `ws_pong_for(ping)` echoes a ping's payload.
- `WsRoom` rejects duplicate joins and removes members in O(1) by swapping the last member into the hole.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 20. `std.game`: ECS, a fixed timestep, physics, and AI

#prose[`std.game.ecs` stores entities and their components. `std.game.app` turns real time into steps of a fixed length. `std.game.physics2d` has circles, boxes, and collisions. `std.game.ai` has path finding (A\\\*), steering, state machines, and behavior trees.]

=== 20.1 An ECS world driven by a fixed clock

#prose[Entities are plain integers that carry a generation, so a stale handle can never reach a recycled slot. Components are stored by name. `App.new(60)` creates a 60 Hz clock; `advance(real_dt)` returns how many whole ticks have accumulated, so the screen may be drawn at any rate while the simulation always takes 60 steps per second.]

#listing(lang: "super", (```super
use std.game.ecs
use std.game.app
use std.math.core

+Pos = {
    x: f64 = 0.0
    y: f64 = 0.0
}

+Vel = {
    vx: f64 = 0.0
    vy: f64 = 0.0
}

+spawn_mover(@world, x: f64, vx: f64) : i64 {
    e = @world.spawn()
    @world.add(e, "Pos", Pos{x: x, y: 0.0})
    @world.add(e, "Vel", Vel{vx: vx, vy: 1.0})
    e
}

+movement(@world, dt: f64) : i64 {
    moved = 0
    for e in world.query(["Pos", "Vel"]) {
        p = world.get(e, "Pos")
        v = world.get(e, "Vel")
        @world.add(e, "Pos", Pos{x: p.x + v.vx * dt, y: p.y + v.vy * dt})
        moved += 1
    }
    moved
}

+main() {
    world = World.new()
    a = spawn_mover(@world, 0.0, 2.0)
    spawn_mover(@world, 10.0, -1.0)
```, ```super
    clock = App.new(60)
    steps = 0
    for 0..30 {
        ticks = @clock.advance(1.0 / 30.0)
        for 0..ticks {
            movement(@world, clock.dt)
            steps += 1
        }
    }
    p = world.get(a, "Pos")
    seconds = round(clock.time * 100.0) / 100.0
    px = round(p.x * 100.0) / 100.0
    py = round(p.y * 100.0) / 100.0
    print("simulated {steps} ticks over {seconds} s")
    print("mover a is at ({px}, {py})")
    print("entities alive: {world.count()}")
}

test "movement applies velocity once per tick" {
    world = World.new()
    e = spawn_mover(@world, 0.0, 4.0)
    assert_eq(movement(@world, 0.5), 1)
    p = world.get(e, "Pos")
    assert_eq(p.x, 2.0)
    assert_eq(p.y, 0.5)
}

test "stale handles cannot touch recycled slots" {
    world = World.new()
    old = @world.spawn()
    @world.despawn(old)
    fresh = @world.spawn()
    assert_eq(@world.add(old, "Hp", 5), false)
    assert_eq(@world.add(fresh, "Hp", 9), true)
}

test "fixed timestep yields a steady tick count" {
    clock = App.new(60)
    assert_eq(@clock.run_frames(120, 1.0 / 60.0), 120)
}
```,))

#listing-gap()
#terminal((```text
simulated 60 ticks over 1 s
mover a is at (2, 1)
entities alive: 2
```,))

#prose[Thirty frames at 30 fps is one second of real time, which the clock converts into exactly sixty 60 Hz ticks; the mover with velocity `(2, 1)` therefore ends at `(2, 1)`. Keep to this shape and a game replays the same way each time: a fixed `dt`, and adding or removing entities only outside the loop over them.]

=== 20.2 Physics and AI in one scene

#prose[A 2D world with gravity, a falling circle, and a static floor; an 8×8 grid with a wall that A\\\* must route around; and a two-state finite machine for an NPC.]

#listing(lang: "super", (```super
use std.game.physics2d
use std.game.ai

+drop_ball(frames: i64) : f64 {
    w = p2_world(0.0, -9.0)
    @w.p2_add(p2_circle(0.0, 5.0, 0.5, 1.0))
    @w.p2_add(p2_box(0.0, -1.0, 10.0, 1.0, 0.0))
    for 0..frames {
        @w.p2_step(1.0 / 60.0)
    }
    w.bodies[0].y
}

+main() {
    y = drop_ball(180)
    print("ball rests at y = {y}")

    maze = Grid.new(8, 8)
    for 1..6 { @maze.block(3, it) }
    route = maze.astar(0, 3, 6, 3, false)
    print("path length: {len(route)}")
    print("walls: {maze.walls()}")

    npc = Fsm.new("idle")
    @npc.on("idle", "see_player", "chase")
    @npc.on("chase", "lose_player", "idle")
    @npc.fire("see_player")
    print("npc is now {npc.cur}")
}

test "the ball comes to rest on the floor" {
    y = drop_ball(180)
    #assert(y > 0.0 && y < 1.0)
}

test "a wall forces a detour" {
    g = Grid.new(8, 8)
    for 1..6 { @g.block(3, it) }
    straight = 7
    assert_eq(len(g.astar(0, 3, 6, 3, false)) > straight, true)
}

test "state machines only follow declared edges" {
    m = Fsm.new("idle")
    @m.on("idle", "see_player", "chase")
    #assert(!(@m.fire("jump")))
    #assert(@m.fire("see_player"))
    assert_eq(m.cur, "chase")
}
```,))

#listing-gap()
#terminal((```text
ball rests at y = 0.4899966613247863
path length: 13
walls: 5
npc is now chase
```,))

#prose[A body with infinite mass (`mass 0.0`) is static, which is how the floor stays put. `astar(sx, sy, gx, gy, diag)` returns the cell path as flat indices, so its length is the number of cells visited, start and goal included.]

=== 20.3 Choosing the right game tool

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [You want…],
  [Reach for…],
  [thousands of similar entities with optional components],
  [`std.game.ecs` `World`],
  [a frame-rate-independent simulation],
  [`std.game.app` `App` with a fixed `hz`],
  [collision and response between circles and boxes],
  [`std.game.physics2d` `p2_collide`, `p2_step`],
  [grid pathfinding, steering, or decision logic],
  [`std.game.ai` `Grid.astar`, `ai_seek`, `Fsm`, `Bt`],
  [procedural terrain or loot],
  [`std.math.noise` and `std.math.rand` (chapter 22)],
  [a sprite cel, a looping frame, or a sound cue on the display list],
  [`std.game.fx` `Sprite`, `Clip`, `Cue`, `Mixer`],
)

#prose[`Sprite` declares `Widget`, so a window can take `ball.paint()` and mount it. The recipe in the interface chapter prints one cel and one cue.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 21. `std.sec`: hashes, signatures, passwords, tokens, and post-quantum keys

#prose[The `sec` modules have digests, HMAC, comparison in constant time, password hashing, signed messages, one-time codes (TOTP), base64 and percent encoding, JSON Web Tokens (HS256), BLAKE3 and SHA-3, and the NIST post-quantum schemes for keys and signatures.]

=== 21.1 Everyday primitives

#prose[This recipe computes a digest and a keyed tag, round-trips base64, percent-encodes a query value, hashes and verifies a password, and issues and verifies a session token with an expiry.]

#listing(lang: "super", (```super
use std.sec.crypto
use std.sec.encoding
use std.sec.jwt
use std.core.str

+issue_session(secret: str, user: str, now: i64) : str {
    jwt_make(secret, user, now, now + 900)
}

+main() {
    digest = sha256_hex("super")
    print("sha256 = {digest}")
    tag = hmac_sha256_hex("api-key", "GET /orders")
    print("hmac   = {tag}")

    b64 = base64_encode("hello, super")
    print("base64 = {b64}")
    plain = base64_decode(b64) or "decode failed"
    print("back   = {plain}")
    query = url_encode("a b&c=d")
    print("query  = {query}")

    stored = pw_hash_with("correct horse", "fixed-salt", 1000)
    right = pw_verify("correct horse", stored)
    wrong = pw_verify("battery staple", stored)
    print("password ok    = {right}")
    print("password wrong = {wrong}")

    token = issue_session("s3cret", "user-7", 1000)
    good = jwt_verify("s3cret", token, 1500)
    print("token valid = {good.valid}, subject = {good.sub}")
    stale = jwt_verify("s3cret", token, 5000)
    print("expired valid = {stale.valid}")
}

test "signed messages detect tampering" {
    signed = sign_message("k", "pay 10")
    assert_eq(open_message("k", signed) or "rejected", "pay 10")
    assert_eq(open_message("other", signed) or "rejected", "rejected")
}

test "tokens expire and reject wrong secrets" {
    token = issue_session("s3cret", "user-1", 1000)
    assert_eq(jwt_verify("s3cret", token, 1500).valid, true)
    assert_eq(jwt_verify("s3cret", token, 2500).valid, false)
    assert_eq(jwt_verify("wrong", token, 1500).valid, false)
}

test "constant time compare" {
    assert_eq(ct_eq("abc", "abc"), true)
    assert_eq(ct_eq("abc", "abd"), false)
}

test "totp matches the RFC 6238 length" {
    code = totp("12345678901234567890", 59, 30, 8)
    assert_eq(byte_len(code), 8)
}
```,))

#listing-gap()
#terminal((```text
sha256 = 73d1b1b1bc1dabfb97f216d897b7968e44b06457920f00f2dc6c1ed3be25ad4c
hmac   = 196ad605d8375cab842e29946668ba414fac6bf0f789c7fa733120d0b810a0ba
base64 = aGVsbG8sIHN1cGVy
back   = hello, super
query  = a%20b%26c%3Dd
password ok    = true
password wrong = false
token valid = true, subject = user-7
expired valid = false
```,))

#prose[What to copy:]

- Compare secrets with `ct_eq`, never with `==`.
- Store `pw_hash(password, salt)` records (they carry the scheme, iteration count, and salt), verify with `pw_verify`, and use `pw_needs_rehash` to upgrade old records at login. The recipe passes a small iteration count so it finishes instantly; the default is deliberately expensive.
- Tokens carry their own expiry, and `jwt_verify(secret, token, now)` takes the clock as an argument, so expiry tests need no sleeping.
- `sign_message` / `open_message` protect a text against changes; for a forged one, `open_message` gives `none`.

=== 21.2 Modern hashes and post-quantum cryptography

#prose[`std.sec.hash` adds BLAKE3, SHA-3, and cheap non-cryptographic checksums (`fnv1a32`, `crc32`). `std.sec.pq` provides an ML-KEM key encapsulation (agree on a session key), an ML-DSA signature scheme, and a hybrid X25519+ML-KEM option for the transition period.]

#prose[`std.sec.hash` and `std.sec.crypto` have some names in common. If you import both, write `hash.…` or `crypto.…` for these.]

#listing(lang: "super", (```super
use std.sec.hash
use std.sec.pq
use std.core.str

+fingerprint(payload: str) : str  => blake3_hex(payload)

+seal_session_key() : bool! {
    keys = pq_kem_keygen()
    sealed = pq_kem_encaps(keys.ek) or err { fail err }
    opened = pq_kem_decaps(keys.seed, sealed.ct) or err { fail err }
    opened == sealed.ss
}

+main() {
    fp = fingerprint("user-7:profile")
    print("blake3 = {fp}")
    sha3 = sha3_256_hex("super")
    fnv = fnv1a32("super")
    print("sha3   = {sha3}")
    print("fnv1a  = {fnv}")
    print("kem round trip = {seal_session_key() or false}")

    signer = pq_sign_keygen()
    sig = pq_sign(signer.id, "release-0.1.0") or err { panic err }
    genuine = pq_verify(signer.vk, "release-0.1.0", sig)
    forged = pq_verify(signer.vk, "release-0.1.1", sig)
    print("signature verifies = {genuine}")
    print("tampered verifies  = {forged}")
}

test "blake3 digests are 64 hex characters and deterministic" {
    d = fingerprint("audit")
    assert_eq(byte_len(d), 64)
    #assert(d == fingerprint("audit"))
}

test "kem shared secrets agree" {
    #assert(seal_session_key() or false)
}
```,))

#listing-gap()
#terminal((```text
blake3 = f2dd7fdde42e22cce901a3e11c264f792ea913023e624baa16de723bbdf6120a
sha3   = 79de1c617efcf3d784ca3b5d1be7fefb1d1287b079fe4527640c36446cd29ea0
fnv1a  = 4152230356
kem round trip = true
signature verifies = true
tampered verifies  = false
```,))

#prose[The key encapsulation flow is: the receiver publishes `ek`; the sender runs `pq_kem_encaps(ek)` and keeps the shared secret `ss` while sending the ciphertext `ct`; the receiver runs `pq_kem_decaps(seed, ct)` and recovers the same `ss`. Both can fail, on a key or ciphertext that is damaged or cut short, so take their values with `or`. Derive working keys from that secret with `pq_kdf`.]

=== 21.3 A list that one hash fixes

#prose[A `HashTree` is the tree of RFC 6962. Publish its root and its length, and anybody can check with a few hashes that an entry is in the list, or that the list only grew since an earlier root.]

#recipe[#listing(lang: "super", (```super
use std.core.bytes
use std.sec.merkle

+main() {
    entries = ["amina paid 10", "omar paid 20", "lina paid 30"].map(str_to_bytes(it))
    log = HashTree.new()
    for entries { _ = @log.append(it) or panic "no list of bytes" }
    root = log.root()
    proof = log.inclusion_proof(1, 3) or panic "no entry 1"
    print("{len(proof)} hashes prove entry 1: {HashTree.has_entry(root, 3, 1, entries[1], proof)}")
    print("and not another: {HashTree.has_entry(root, 3, 1, entries[0], proof)}")
}
```,))
#terminal((```text
2 hashes prove entry 1: true
and not another: false
```,))]

#prose[The tree signs nothing. Sign the root together with the length.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 22. `std.math.core`: scalars, vectors, randomness, noise, and statistics

#prose[`std.math.core` holds scalar functions; `std.math.linalg` holds `Vec2`, `Vec3`, and 4×4 matrix helpers; `std.math.rand` is a seedable generator with the same sequence on every platform; `std.math.noise` produces value, Perlin, fractal, and Worley noise; `std.math.stats` has means, medians, percentiles and the like.]

=== 22.1 One tour of the numeric toolbox

#listing(lang: "super", (```super
use std.math.core
use std.math.rand
use std.math.stats
use std.math.linalg
use std.math.noise

+orbit(radius: f64, angle: f64) : Vec2 {
    v2_rotate(v2(radius, 0.0), angle)
}

+main() {
    print("sqrt(2) => {sqrt(2.0)}")
    print("clamp(15, 0, 10) => {clamp(15.0, 0.0, 10.0)}")

    dice = Rng.new(42)
    rolls = []
    for 0..1000 {
        @rolls.push(@dice.range(1, 7))
    }
    avg = round(mean(rolls) * 10.0) / 10.0
    print("mean of 1000 d6 rolls ~ {avg}")

    p = orbit(2.0, 1.5707963267948966)
    px = round(p.x * 1000.0) / 1000.0
    py = round(p.y * 1000.0) / 1000.0
    print("quarter turn: ({px}, {py})")

    heading = v2_norm(v2(3.0, 4.0))
    print("unit vector: ({heading.x}, {heading.y})")

    height = perlin2(1.5, 2.5, 7)
    print("terrain sample is deterministic: {height == perlin2(1.5, 2.5, 7)}")
}

test "same seed gives the same sequence" {
    a = Rng.new(7)
    b = Rng.new(7)
    for 0..20 { assert_eq(@a.range(0, 100), @b.range(0, 100)) }
}

test "dice stay in range" {
    r = Rng.new(1)
    for 0..200 {
        v = @r.range(1, 7)
        #assert(v >= 1 && v < 7)
    }
}
```, ```super
test "vector helpers" {
    assert_eq(v2_len(v2(3.0, 4.0)), 5.0)
    assert_eq(v2_dot(v2(1.0, 0.0), v2(0.0, 1.0)), 0.0)
    assert_eq(v3_cross(v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)).z, 1.0)
}

test "statistics" {
    xs = [1.0, 2.0, 3.0, 4.0, 5.0]
    assert_eq(mean(xs), 3.0)
    assert_eq(median(xs), 3.0)
    assert_eq(percentile(xs, 0.5), 3.0)
    #assert(stddev(xs) > 1.41 && stddev(xs) < 1.42)
}
```,))

#listing-gap()
#terminal((```text
sqrt(2) => 1.4142135623730951
clamp(15, 0, 10) => 10
mean of 1000 d6 rolls ~ 3.5
quarter turn: (0, 2)
unit vector: (0.6, 0.8)
terrain sample is deterministic: true
```,))

#prose[Three things to know:]

- *Same seed, same numbers.* `Rng.new(seed)` gives the same numbers for the same seed on every system. That is what replays, generated worlds, and tests need. `Rng.from_clock()` gives other numbers each time. For keys and passwords use `std.sec`, not `Rng`.
- *`@` on every draw.* Each draw changes the generator, so it is written `@dice.range(1, 7)`.
- *New values.* Vector functions return new values (`v2_rotate`, `v2_norm`, `v3_cross`) and leave their arguments alone.

#prose[\*A note on `stats`:\* percentile and quantile take their probability in the range 0 to 1 (`percentile(xs, 0.9)` is the 90th percentile), and the `median` of an even number of values is the mean of the two in the middle.]

=== 22.2 Large whole numbers, exact fractions, and colors

#prose[An `i64` wraps around when a result does not fit. `BigInt` has no limit but memory, and `Rational` is a fraction without rounding. `Color` reads and writes the colors of CSS, mixes them in the space you name, and measures contrast.]

#recipe[#listing(lang: "super", (```super
use std.math.{bigint, color, rational}

+main() {
    big = BigInt.of(2).pow(100) or err { panic err }
    print("{big} {(big + BigInt.of(1)).is_prime()}")
    third = Rational.of(1, 3)
    print("{third + third} {(third + third).to_decimal(4)}")
    print("{0.1 + 0.2 == 0.3} {Rational.of(1, 10) + Rational.of(2, 10) == Rational.of(3, 10)}")
    print(round_to(2.675, 2))

    brand = Color.parse("#3366cc") or err { panic err }
    print("{brand.mix(Color.white(), 0.5, MixSpace.OkLab).to_gamut().hex()}")
    print("readable on white: {brand.contrast(Color.white()) >= 4.5}")
}
```,))
#terminal((```text
1267650600228229401496703205376 false
2/3 0.6667
false true
2.67
#96b4e9
readable on white: true
```,))]

#prose[`round_to(2.675, 2)` is 2.67: the float nearest to 2.675 lies a little below it, and `round_to` looks at that value exactly. `BigInt` does not take the same time for all numbers, so use `std.sec` for secrets.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== Interfaces — `std.cli.cmd`, `std.tui`, and `std.gui`

#prose[`std.cli.cmd` reads command lines, `std.tui` draws in a terminal, and `std.gui` opens windows.]

#prose[One import, `use std.cli.cmd` (or `use std.cli`, `use std.clap`), has everything for commands and options:]

#recipe[#listing(lang: "super", (```super
use std.cli.cmd

+main() {
    cmd = Command.new("tasks")
    cmd = cmd.about("task tracker")
    cmd = cmd.version("1.0")
    cmd = cmd.flag("verbose", "v", "more logs")
    cmd = cmd.opt("port", "p", "PORT", "8080", "listen port", false)
    cmd = cmd.as_int()
    add = Command.new("add")
    add = add.about("add a task")
    add = add.pos("title", true, "task title")
    cmd = @cmd.sub(add)
    print(cmd.help())
}
```,))]

#prose[`super run` prints:]

#recipe[#terminal((```text
tasks 1.0
task tracker

Usage: tasks [OPTIONS] [COMMAND]

Commands:
  add             add a task

Options:
  -v, --verbose           more logs
  -p, --port <PORT>       listen port [default: 8080]
  -h, --help              Print help
  -V, --version           Print version
```,))]

#prose[`parse_args` reads the command line of the process, and `parse` takes the arguments as an array, which is handy in tests. An option takes its value from the command line, then from an environment variable if you named one with `from_env`, then from its default. More that you can say about an option or a command:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Method],
  [Effect],
  [`as_int`, `as_float`],
  [the option added last must be a number],
  [`counts`],
  [a repeated flag counts: `-vv` is 2],
  [`conflicts`, `requires`],
  [which options exclude or need each other],
  [`alias`],
  [another name for a subcommand],
  [`group`, `author`, `after_help`],
  [more lines in the help],
  [`complete_bash`],
  [the words for completion in bash],
)

#prose[`-h` and `-V` are there by themselves. For a misspelled option, the message suggests the nearest one.]

#prose[`std.tui` draws on a `Screen` of cells: `print_at`, `block`, `paragraph`, `list`, `gauge`, `tabs`, `sparkline`, `table`, `scrollbar` and `bars`. `theme` and `Style` choose colors. `layout_grid` divides an area, `tier` says whether the terminal is narrow (`compact`, under 40 columns) or wide (`wide`, from 100), and `reflow` puts cells below each other when they would get too narrow. `plain` gives the screen as text, for tests. `ansi` gives only what changed since the last frame. `Term.open` switches the terminal to raw mode, and does so only if there is one; `mouse_parse` reads mouse events.]

#recipe[#listing(lang: "super", (```super
use std.tui

+hud_line(score: i64, health: i64) : str {
    text = "SCORE={score} HP={health}"
    view = Screen.new(byte_len(text), 1)
    @view.print_at(0, 0, text, 7, 0, 0)
    view.row(0)
}

+main() { print(hud_line(1200, 3)) }
```,))
#terminal((```text
$ super run hud.sr
SCORE=1200 HP=3
```,))]

#prose[`std.gui` builds a tree of controls: containers (`column`, `row`, `grid`, `scroll`) with labels, buttons, inputs, lists, sliders and more inside. `layout` computes the places. Then `run` opens a window and handles its events. For tests there is `paint`, which gives the drawing as text, one line per shape, without a window, and `mirror`, which draws the tree on a `std.tui` screen.]

#prose[Each control can have colors, a font size, alignment, padding and opacity (`style`, `metrics`); `theme` sets all colors at once (`dark`, `light`, `contrast`). In a window narrower than 480 pixels, a row becomes a column and a grid has one column. `animate` moves or fades a control over time. `note` puts an event into the queue and `take` gets the next one, so a test can click.]

#prose[The controls come from the operating system: GTK 4 on Linux (Wayland first, then X11), Win32 on Windows, and Cocoa on macOS. If the first choice cannot open a window, the others are tried. The environment variable `SUPER_GUI` overrides this:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [`SUPER_GUI`],
  [What opens],
  [unset, on a display],
  [The control set of the system: GTK on Linux, Win32 on Windows, Cocoa on macOS],
  [`1`, `native`, `window`],
  [The same, even without `DISPLAY` or `WAYLAND_DISPLAY`],
  [`gtk`],
  [GTK 4. On Linux this is Wayland, then X11],
  [`wayland`, `x11`],
  [GTK 4 on that display system],
  [`win32`],
  [Win32 controls],
  [`cocoa`, `macos`],
  [Cocoa controls],
  [`0`, `headless`, `quiet`],
  [No window. For tests],
  [`ppm`],
  [A Portable Pixmap of the display list (`SUPER_GUI_OUT` names the file)],
  [`dump`],
  [No window; the drawing commands on standard error],
)

#recipe[#listing(lang: "super", (```super
use std.gui

+inspector() : str {
    app = Gui.new("Physics", 160, 80)
    root = @app.column("root")
    @app.label(root, "title", "World")
    @app.layout()
    @app.paint()
}

+main() { print(inspector()) }
```,))
#terminal((```text
$ super run inspector.sr
fill 0 0 160 80 18 18 24
text 16 12 230 230 230 |World
```,))]

#prose[The drawing begins with the background, and has a line with `World`.]

#prose[There are more controls: `toggle`, `checkbox`, `radio`, `dialog`, `field`, `toast`, `flash`, `shape`, `titlebar`, `chrome`, and `badge`. Escape closes a dialog, and choosing a radio button clears the others of its group.]

#prose[For a control of your own, declare the trait `Widget` of `std.gui.widgets`: `paint` gives the drawing, `hit` says whether a point belongs to it, and `measure` gives its width. `custom` puts what `paint` returned into the window:]

#listing(lang: "super", (```super
use std.gui
use std.gui.widgets
use std.core.str

+BadgeCard: Widget = {
    label: str = ""
    w: i64 = 80
    paint(self) : str  => "text 8 8 230 220 255 |{self.label}\n"
    hit(self, x: i64, y: i64) : bool  => widget_hit(x, y, 0, 0, self.w, 24)
    measure(self, max_w: i64) : i64  => widget_measure(max_w, self.w)
}

+main() {
    app = Gui.new("Desk", 160, 80)
    root = @app.column("root")
    @app.toggle(root, "sound", "Sound", true)
    card = BadgeCard{label: "new"}
    @app.custom(root, "pin", card.paint())
    @app.layout()
    frame = @app.paint()
    sound = "Sound"
    label = "new"
    print("{contains(frame, sound)} {contains(frame, label)} {card.hit(4, 4)}")
}
```,))

#listing-gap()
#terminal((```text
$ super run desk.sr
true true true
```,))

#prose[`std.game.fx` does the same for games. `Sprite` declares `Widget`, so `paint` is a `sprite x y w h name frame` line and `step` advances the cel. `Clip` counts frames. `Cue.play` is a `sound name gain` line, and `Mixer` concatenates the cues it has heard. The module itself opens no sound device; the window plays the cue.]

#recipe[#listing(lang: "super", (```super
use std.game.fx

+main() {
    ball = Sprite{name: "ball", x: 10, y: 20, w: 8, h: 8, frame: 0, frames: 4}
    @ball.step()
    cue = Cue{name: "bounce", gain: 80}
    print("{ball.paint()}{cue.play()}")
}
```,))
#terminal((```text
$ super run sprite.sr
sprite 10 20 8 8 ball 1
sound bounce 80
```,))]

== Numerical methods — `std.math` beyond the basics

#prose[Chapter 22 used the everyday part of `std.math`. These modules are for heavier work:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Module],
  [What it has],
  [`std.math.linalg`],
  [dense, diagonal and sparse (CSR) matrices; LU, Cholesky and QR; the iterative solvers `cg`, `gmres`, `bicgstab`],
  [`std.math.special`],
  [`gamma`, `erf`, `beta`, `zeta`, Bessel functions, Lambert W],
  [`std.math.ad`],
  [derivatives of functions, without writing them down],
  [`std.math.optimize`],
  [minima and roots: `brent`, `nelder_mead`, `bfgs`, `l_bfgs`, `adamw`, linear and quadratic programs],
  [`std.math.integrate`],
  [areas (`quad_gk`, `tanh_sinh`) and differential equations (`rk4`, `dopri5`, and `rosenbrock4` and `bdf2` for stiff ones)],
  [`std.math.interp`, `std.math.poly`],
  [splines, polynomials, Chebyshev series],
  [`std.math.fft`],
  [Fourier transforms of any length],
  [`std.math.stats`, `std.math.rand`],
  [statistics; random numbers from a seed, and evenly spread points (`Halton`, `Sobol`)],
  [`std.math.algebra`],
  [sums with less rounding error (`kahan_sum`, `neumaier_sum`), `softmax`, numbers modulo a prime],
)

#prose[*Derivatives.* A `Dual64` carries a value and its rate of change through a calculation. Write the function without types, and it works for plain numbers and for duals:]

#recipe[#listing(lang: "super", (```super
use std.math.ad
use std.math.special

+curve(x) => x * x + x

+main() {
    print(curve(3.0))
    at_three = curve(Dual64{v: 3.0, d: 1.0})
    print("value {at_three.v}, slope {at_three.d}")
    print(gamma(5.0))
}
```,))
#terminal((```text
$ super run slope.sr
12
value 12, slope 7
24
```,))]

#prose[The solvers in `optimize` and `integrate` take the function as a `ReverseTape`, a recording of its steps, because they need values and derivatives of the same function. You make one with `ReverseTape.new()`, `@t.input()` and steps such as `@t.n_mul(a, b)`; `tape_poly` makes one from the coefficients of a polynomial. Here is the lowest point of `x² - 4x + 7`:]

#recipe[#listing(lang: "super", (```super
use std.math.ad
use std.math.optimize

+main() {
    best = brent_min(tape_poly([7.0, -4.0, 1.0]), 0.0, 5.0, 0.000001, 100)
    print("x = {round_to(best.x[0], 3)}, value = {round_to(best.fx, 3)}")
}

round_to(x: f64, digits: i64) : f64 {
    scale = 1.0
    for 0..digits { scale *= 10.0 }
    (x * scale + 0.5).to_int() / scale
}
```,))
#terminal((```text
$ super run lowest.sr
x = 2, value = 3
```,))]

#prose[*Linear equations.* Factor the matrix once, then solve for as many right-hand sides as you like:]

#recipe[#listing(lang: "super", (```super
use std.math.linalg

+main() {
    // 2x + y = 5  and  x + 3y = 10
    factors = lu(dense(2, 2, [2.0, 1.0, 1.0, 3.0]))
    print(factors.solve([5.0, 10.0]))
}
```,))
#terminal((```text
$ super run equations.sr
[1, 3]
```,))]

== Tables — `std.data`

#prose[`std.data` works with tables whose columns have types and may have gaps, for reports and analyses that would otherwise need a database or a spreadsheet.]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Module],
  [What it has],
  [`std.data.column`],
  [one column: `IntCol`, `FloatCol`, `BoolCol`, `StrCol`, each with its missing entries],
  [`std.data.frame`],
  [`Frame`, a table in memory: filter, sort, join, group],
  [`std.data.expr`],
  [the conditions and calculations in a filter; a comparison with a missing value is neither true nor false],
  [`std.data.plan`],
  [`LazyFrame`: collects the steps, simplifies them, and runs them at `collect()`],
  [`std.data.io`],
  [reads and writes CSV and Excel files],
)

#prose[`scan_csv` starts a lazy plan on a file. The rows are parsed and worked on only at `collect()`:]

#recipe[#listing(lang: "super", (```super
use std.data.io
use std.data.frame
use std.sys.fs

+main() {
    fs_write_str("events.csv", "id,region,amount\n1,eu,10\n2,us,5\n3,eu,0\n4,us,7\n") or err { panic "{err}" }

    events = scan_csv("events.csv") or err { panic "{err}" }
    totals = events
        .where("amount > 0")
        .group_by(["region"], [agg_sum("amount", "total")])
        .collect() or err { panic "{err}" }
    print(totals.to_text(10))
    write_xlsx("totals.xlsx", totals, "Totals") or err { panic "{err}" }
}
```,))
#terminal((```text
$ super run totals.sr
region | total
eu     | 10
us     | 12
```,))]

#prose[The laws beside these modules say, among other things, that simplifying a plan does not change its result. `super verify` checks them (Part VI explains what such a check is worth).]

#part-end(3)

= Part IV — Ten Benchmark Programs and the C They Become

#prose[\*Super 0.1.0\*]

#prose[This part prints the ten programs of Super's benchmark suite in full and reads the C that `super build` makes from each of them. It is the place to look when you want to know what a line of Super costs in a native program.]

#prose[Each program is one file with a `main` and a few helpers. None of them reads any input: all random numbers come from the same small generator (`state * 1103515245 + 12345`, modulo 2³¹), so every run prints the same line `CHECKSUM=<integer>`. The checksum shown in each chapter was printed by `super run` and by the native program.]

#prose[The measured times are in `docs/REPORT.md`. This part gives none.]

== How to read the C

#prose[`super emit-c` writes the C for a program without compiling it:]

#recipe[#listing(lang: "bash", (```bash
super emit-c -r benchmarks/01_nbody/algo.sr -o nbody.c
```,))]

#prose[The file starts with several thousand lines of runtime: text, maps, printing, the checks. Your own code is at the end, after the line `/* --- unboxed instances --- */`. Local names become `l0_i`, `l1_f` and so on: the letter is the type (`i` integer, `f` float, `s` text, `ai` array of integers, `af` array of floats).]

#prose[These things come back in every chapter:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [In the C],
  [Where it comes from],
  [`int64_t *restrict l0_ai, int64_t l0_ai_n`],
  [A parameter that holds an array of `i64`: a pointer and a length. `restrict` promises the C compiler that no other parameter reaches the same block. The promise holds because an array that a function changes is never reachable through a second parameter.],
  [`sup_ix(i, n)`],
  [The bounds check: one unsigned comparison. It returns `i`, or it ends the program with the message `index … is out of bounds`. Super writes one for each `a[i]`; the C compiler removes those it can prove.],
  [`sup_irem(a, b)`, `sup_idiv(a, b)`],
  [`%` and `/` on integers, with the check for a zero divisor. When the divisor is a constant, the C compiler drops the check.],
  [`sup_hold(p)`, `sup_drop(p)`],
  [A second owner takes a block; an owner lets go of it. The last `sup_drop` releases the block.],
  [`sup_zeroed(n, size)`, `sup_room(n, size)`],
  [A new block for an array, filled with zeros or not yet filled.],
  [`[[unsequenced]]`],
  [A C23 attribute on a helper that only computes a number from its arguments, so the C compiler may merge or move calls to it.],
  [`static inline __attribute__((always_inline))`],
  [Small helpers, and functions marked `#inline`.],
)

#prose[The C compiler gets `-O3 -flto -march=native -funroll-loops` and a few more flags in the `release` profile. Two flags are there in every profile: `-fwrapv`, so that integer overflow wraps, and `-ffp-contract=off`, so that a multiplication and an addition are not merged into one rounding. `release` does not use `-ffast-math`; only the `fast` profile does (Appendix A.4).]

== 23. 01\_nbody

=== 23.1 The problem and its data

#prose[64 bodies in a plane attract each other for 500 steps of `dt = 0.001`. The term `0.01` added to each squared distance keeps two close bodies from flying apart. For each body the program adds up the pull of all the others, then changes the velocity; after all velocities, it moves the bodies.]

#prose[The data is five arrays of 64 floats: `x`, `y`, `vx`, `vy`, `m`. The inner loop reads `x[j]`, `y[j]` and `m[j]` one after the other, which is the order they have in memory. All five together take 2,560 bytes.]

=== 23.2 The program — `benchmarks/01_nbody/algo.sr`

#listing(lang: "super", (```super
// 01_nbody — 64 bodies × 500 steps; LCG; std.math.sqrt
use std.math.core

+main() {
    n, steps, dt, rng = 64, 500, 0.001, 12648430
    x, y, vx, vy, m = [0.0; 64], [0.0; 64], [0.0; 64], [0.0; 64], [0.0; 64]
    for 0..n {
        rng = (rng * 1103515245 + 12345) % 2147483648
        x[it] = (rng / 2147483648.0) * 2.0 - 1.0
        rng = (rng * 1103515245 + 12345) % 2147483648
        y[it] = (rng / 2147483648.0) * 2.0 - 1.0
        rng = (rng * 1103515245 + 12345) % 2147483648
        vx[it] = (rng / 2147483648.0 - 0.5) * 0.01
        rng = (rng * 1103515245 + 12345) % 2147483648
        vy[it] = (rng / 2147483648.0 - 0.5) * 0.01
        rng = (rng * 1103515245 + 12345) % 2147483648
        m[it] = 0.5 + rng / 2147483648.0
    }
    for 0..steps {
        for i in 0..n {
            ax, ay = 0.0, 0.0
            for j in 0..n {
                if i != j {
                    dx = x[j] - x[i]
                    dy = y[j] - y[i]
                    inv = 1.0 / sqrt(dx * dx + dy * dy + 0.01)
                    inv3 = inv * inv * inv
                    ax += m[j] * dx * inv3
                    ay += m[j] * dy * inv3
                }
            }
            vx[i] += ax * dt
            vy[i] += ay * dt
        }
        for 0..n {
            x[it] += vx[it] * dt
            y[it] += vy[it] * dt
        }
    }
    cs = (0..n).map(
        to_int(floor(x[it] * 1000.0)) +
            to_int(floor(y[it] * 1000.0)) +
            to_int(floor(vx[it] * 1000000.0))
    ).sum()
    print("CHECKSUM={cs}")
}
```,))

=== 23.3 The C

- *The arrays are in the stack frame of `main`.* `[0.0; 64]` has a small, fixed size and never leaves the function, so it becomes a local C array that starts at a multiple of 64 bytes. The program does not allocate for them.
- *`dt` is gone.* It never changes, so its value stands in the formula: `l36_f = (t8_f + (l26_f * 0.001));`.
- *`ax, ay = 0.0, 0.0` are two C variables* of type `double`, and so are `dx`, `dy`, `inv` and `inv3`.
- *`sqrt` is the C function `sqrt`*, reached through two helpers that are always inlined.
- *`(0..n).map(…).sum()` is one loop* with one running total. No array is built for the result of `map`.

=== 23.4 The checksum

#prose[`CHECKSUM=13388893`]

#prose[It adds `floor(x * 1000)`, `floor(y * 1000)` and `floor(vx * 1000000)` over all bodies. The larger factor on `vx` makes a small error in the velocities visible. Floats are sensitive to the order of additions, so a version of this program in another language has to add in the same order to get the same integer.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 24. 02\_mandelbrot\_parallel

=== 24.1 The problem and its data

#prose[For each point of a 1024 × 1024 grid over the complex plane, count the steps until the iteration `z = z² + c` leaves the circle of radius 2, up to 128 steps. The result is the sum of all counts. Rows are independent of each other, but some take far longer than others.]

#prose[There is no array. Each row keeps its own count in `local` and adds it to `cs` at the end.]

=== 24.2 The program — `benchmarks/02_mandelbrot_parallel/algo.sr`

#listing(lang: "super", (```super
// 02_mandelbrot_parallel - 1024x1024 maxiter 128 (OpenMP row parallel + reduction)
+W = 1024
+H = 1024
+MAXIT = 128

+main() {
    cs = 0
    par y in 0..H {
        cy = (y * 1.0 / H) * 2.0 - 1.0
        local = 0
        for x in 0..W {
            cx = (x * 1.0 / W) * 3.5 - 2.5
            zx, zy, iter = 0.0, 0.0, 0
            for 0..MAXIT {
                zx2 = zx * zx
                zy2 = zy * zy
                break if zx2 + zy2 > 4.0
                zy = 2.0 * zx * zy + cy
                zx = zx2 - zy2 + cx
                iter += 1
            }
            local += iter
        }
        cs += local
    }
    print("CHECKSUM={cs}")
}
```,))

=== 24.3 The C

#prose[`par y in 0..H` becomes a C loop with an OpenMP line above it (shortened here):]

#recipe[#listing(lang: "c", (```c
#pragma omp parallel for schedule(guided, 4) … if(((it8_hi - it8_lo)) >= 64) private(…) reduction(+:l0_i)
```,))]

- *`reduction(+:l0_i)`* is `cs += local`. Each thread adds into a copy of its own, and the copies are added together after the loop. The compiler recognizes the `+=` on a variable from outside the `par` loop; you write nothing special.
- *`private(…)`* lists the variables that belong to one round of the loop, such as `cy` and `local`.
- *`schedule(guided, 4)`* hands out blocks of rows that get smaller towards the end, at least four rows at a time, so a thread with cheap rows takes more of them.
- *`if(… >= 64)`* runs a short loop on one thread, because starting threads would cost more than it saves.
- *`break if`* becomes a comparison and a `goto` behind the inner loop. The inner loop has only floats and one integer, no array and no call.

=== 24.4 The checksum

#prose[`CHECKSUM=33883642`]

#prose[It is the total number of steps. It does not depend on the number of threads, because integers can be added in any order. It does depend on the exact test (`>` and not `>=`) and on computing `zy` before `zx`.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 25. 03\_astar\_pathfinding

=== 25.1 The problem and its data

#prose[Forty searches for a shortest path on a 64 × 64 grid in which up to a fifth of the cells are blocked. A step goes up, down, left or right and costs 1. The estimate of the remaining way is the sum of the horizontal and the vertical distance. The cells still to visit wait in a binary heap that the program writes itself.]

#prose[A cell is one number, `y * 64 + x`. All data is in flat arrays with one entry per cell: `walkable`, `gscore` (the best cost so far) and `came` (the cell before). The heap is two arrays, the cells in `heap` and their priorities in `hprio`; `hn` is an array with one element, the size of the heap, so that a function can change it through `@hn`.]

=== 25.2 The program — `benchmarks/03_astar_pathfinding/algo.sr`

#listing(lang: "super", (```super
// 03_astar — 64×64, 40 queries; reused dense buffers + #inline heap
use std.core.collections
+S = 64
+CELLS = 4096
+QUERIES = 40
+INF = 0x3FFF_FFFF
// Module-level direction tables (once) — comptime `#` literals were rematerialized
// as fresh arena arrays on every neighbor step.
DIRS_DX = [1, -1, 0, 0]
DIRS_DY = [0, 0, 1, -1]

#inline
+lcg(@rng): i64 {
    v = (rng[0] * 1103515245 + 12345) % 2147483648
    rng[0] = v
    v
}

#inline
+abs(x: i64): i64 => x < 0 ? -x : x

#inline
+heur(a: i64, b: i64): i64 => abs(a % S - b % S) + abs(a / S - b / S)

#inline
+heap_push(@heap, @hprio, @hn, node: i64, prio: i64) {
    i = hn[0]
    heap[i] = node
    hprio[i] = prio
    hn[0] = i + 1
    while i > 0 {
        p = (i - 1) / 2
        if hprio[i] >= hprio[p] { return }
        heap[i], heap[p] = heap[p], heap[i]
        hprio[i], hprio[p] = hprio[p], hprio[i]
        i = p
    }
}
```, ```super
#inline
+heap_pop(@heap, @hprio, @hn): i64 {
    top = heap[0]
    n = hn[0] - 1
    hn[0] = n
    heap[0] = heap[n]
    hprio[0] = hprio[n]
    i = 0
    loop {
        l = 2 * i + 1
        r = l + 1
        sm = i
        if l < hn[0] { sm = hprio[l] < hprio[sm] ? l : sm }
        if r < hn[0] { sm = hprio[r] < hprio[sm] ? r : sm }
        if sm == i { return top }
        heap[i], heap[sm] = heap[sm], heap[i]
        hprio[i], hprio[sm] = hprio[sm], hprio[i]
        i = sm
    }
    top
}
```, ```super
#inline
+astar(@gscore, @came, @heap, @hprio, @hn, walkable, start: i64, goal: i64): i64 {
    // Bulk fill — avoid per-cell store loops on every query.
    gscore = arr_memset(gscore, CELLS, INF)
    came = arr_memset(came, CELLS, 0 - 1)
    hn[0] = 0
    gscore[start] = 0
    heap_push(@heap, @hprio, @hn, start, heur(start, goal))
    while hn[0] > 0 {
        cur = heap_pop(@heap, @hprio, @hn)
        if cur == goal {
            len, c = 0, goal
            while c != start && c >= 0 {
                len += 1
                c = came[c]
            }
            return len
        }
        cx, cy = cur % S, cur / S
        for d in 0..4 {
            nx, ny = cx + DIRS_DX[d], cy + DIRS_DY[d]
            if nx >= 0 && ny >= 0 && nx < S && ny < S {
                ni = ny * S + nx
                if walkable[ni] == 1 {
                    tent = gscore[cur] + 1
                    if tent < gscore[ni] {
                        came[ni] = cur
                        gscore[ni] = tent
                        heap_push(@heap, @hprio, @hn, ni, tent + heur(ni, goal))
                    }
                }
            }
        }
    }
    -1
}
```, ```super
+main() {
    rng = [10846167]
    walkable, gscore, came, heap, hprio, hn = [1; 4096], [INF; 4096], [-1; 4096], [0; 4096], [0; 4096], [0]
    for 0..(CELLS / 5) {
        cell = lcg(@rng) % CELLS
        if cell != 0 && cell != CELLS - 1 { walkable[cell] = 0 }
    }
    cs = 0
    for 0..QUERIES {
        a, b = lcg(@rng) % CELLS, lcg(@rng) % CELLS
        while walkable[a] == 0 { a = lcg(@rng) % CELLS }
        while walkable[b] == 0 { b = lcg(@rng) % CELLS }
        cs += astar(@gscore, @came, @heap, @hprio, @hn, walkable, a, b)
    }
    print("CHECKSUM={cs}")
}
```,))

=== 25.3 The C

- *`#inline` functions become `static inline` with `always_inline`.* `lcg`, `heur`, `heap_push`, `heap_pop` and `astar` all end up inside `main`.
- *`@heap, @hprio, @hn` become `int64_t *restrict`.* A write to `heap[i]` cannot change `hn[0]`, and the C compiler knows it.
- *The big arrays are made once.* `main` allocates the five arrays of 4,096 entries before the first search, and all searches use the same blocks. `arr_memset` writes over the array that it gets when nobody else holds it, so clearing `gscore` and `came` for each search does not allocate either.
- *`DIRS_DX` and `DIRS_DY` are module values.* They are built once when the program starts, and the loop over the four directions reads them.

=== 25.4 The checksum

#prose[`CHECKSUM=1622`]

#prose[It is the sum of the forty path lengths; a search without a path adds -1. Two equally short paths have the same length, so the result does not depend on which of them the heap finds first.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 26. 04\_json\_serde

=== 26.1 The problem and its data

#prose[The directory is named after JSON, but this program does not read or write JSON. It draws the three fields of 10,000 made-up records (an id, an amount in cents and a number of items) and adds them into a checksum. It measures integer arithmetic, and it is the smallest program of the ten. Chapters 16 and 18 show real JSON.]

#prose[There is no array and no record. All data is in local variables.]

=== 26.2 The program — `benchmarks/04_json_serde/algo.sr`

#recipe[#listing(lang: "super", (```super
// 04_json_serde — LCG field checksum (checksum gate)
+N = 10000
+main() {
    rng = 4861952
    cs = 0
    for 0..N {
        rng = (rng * 1103515245 + 12345) % 2147483648
        id = rng % 1000000
        rng = (rng * 1103515245 + 12345) % 2147483648
        total_cents = rng % 100000
        rng = (rng * 1103515245 + 12345) % 2147483648
        cs = cs + 2 * (id + total_cents + (rng % 8 + 1) * 17)
    }
    print("CHECKSUM={cs}")
}
```,))]

=== 26.3 The C

#prose[Apart from the loop counter, the body of the loop is six C statements, one for each line of Super. The first two:]

#recipe[#listing(lang: "c", (```c
l0_i = sup_irem(((l0_i * 1103515245LL) + 12345LL), 2147483648LL);
l4_i = sup_irem(l0_i, 1000000LL);
```,))]

- *All divisors are constants*, so the C compiler can replace the divisions by multiplications, shifts and masks.
- *Each random number needs the one before it.* The loop is a chain, and neither vector instructions nor threads can speed it up.
- *`print` is outside the loop.* The text `CHECKSUM=…` is built once and released after printing.

=== 26.4 The checksum

#prose[`CHECKSUM=10980458832`]

#prose[Every record adds `2 * (id + total_cents + items * 17)`. One random number too many or too few changes all records after it.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 27. 05\_parallel\_mapreduce

=== 27.1 The problem and its data

#prose[Count words in 64 KiB of generated text. The text is made of ten words (`alpha` to `juliet`) in random order, separated by spaces. The program finds each word, computes a hash of it and counts it in a table; words of three letters or more are counted a second time under the hash of their first three letters. Then it looks for the highest count.]

#prose[Despite the name of the directory, the program runs on one thread.]

#prose[The text is an array of 65,536 integers, one for each byte. The table is two arrays of the same length, `keys` and `counts`. A key goes to the slot `key % BUCKETS`; if another key is there, to the next one. A count of 0 marks a free slot.]

=== 27.2 The program — `benchmarks/05_parallel_mapreduce/algo.sr`

#listing(lang: "super", (```super
// 05_parallel_mapreduce - 64 KiB corpus; full-scan checksum (parity with C)
use std.core.str

+CORPUS = 65_536
+BUCKETS = 65_536
+U32 = 0x1_0000_0000
+WORDS = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet"]
+LCG_MOD = 0x8000_0000
+COFFEE = 0xC0FFEE

+lcg(@rng) : i64 {
    v = (rng[0] * 1103515245 + 12345) % LCG_MOD
    rng[0] = v
    v
}

+bump(@keys, @counts, key: i64, add: i64) : i64 {
    i = key % BUCKETS
    for probe in 0..BUCKETS {
        j = (i + probe) % BUCKETS
        if counts[j] == 0 {
            keys[j] = key
            counts[j] = add
            return add
        }
        if keys[j] == key {
            n = counts[j] + add
            counts[j] = n
            return n
        }
    }
    0
}

+fnv(bytes, start: i64, nbytes: i64) : i64 {
    h = 2166136261
    for k in 0..nbytes {
        h = (h ^ (bytes[start + k] % 256)) % U32
        h = (h * 16777619) % U32
    }
    h
}
```, ```super
+main() {
    rng = [370945]
    bytes = [120; CORPUS]
    pos = 0
    while pos + 16 < CORPUS {
        s2 = lcg(@rng)
        w = WORDS[s2 % 10]
        wl = byte_len(w)
        for wi in 0..wl {
            if pos < CORPUS {
                bytes[pos] = ord(w[wi])
                pos += 1
            }
        }
        if pos < CORPUS {
            bytes[pos] = 32
            pos += 1
        }
    }
    while pos < CORPUS {
        bytes[pos] = 120
        pos += 1
    }
```, ```super
    keys = [0; BUCKETS]
    counts = [0; BUCKETS]
    i = 0
    while i < CORPUS {
        while i < CORPUS && (bytes[i] < 97 || bytes[i] > 122) {
            i += 1
        }
        start = i
        while i < CORPUS && bytes[i] >= 97 && bytes[i] <= 122 {
            i += 1
        }
        if i > start {
            h = fnv(bytes, start, i - start)
            bump(@keys, @counts, h, 1)
            if i - start >= 3 {
                bump(@keys, @counts, fnv(bytes, start, 3) ^ COFFEE, 1)
            }
        }
    }
    total, best, best_key = 0, 0, 0
    for bi in 0..BUCKETS {
        c = counts[bi]
        if c > 0 {
            total += c
            // Strictly higher count wins; equal count keeps the smaller key.
            when (c > best, c == best && keys[bi] < best_key) {
                (true, _) => {
                    best = c
                    best_key = keys[bi]
                }
                (false, true) => { best_key = keys[bi] }
                else => { best = best } // lower count: keep current best
            }
        }
    }
    cs = total ^ (best * 1315423911) ^ best_key
    print("CHECKSUM={cs}")
}
```,))

=== 27.3 The C

- *Every element is an `int64_t`.* The compiler does not choose a smaller type for you, not even for bytes and small counts. The text therefore takes 512 KiB, and so does each array of the table.
- *`bump(@keys, @counts, …)` gets two `restrict` pointers* and changes the arrays in place.
- *`fnv(bytes, …)` gets a pointer and a length.* Passing the array without `@` does not copy it: `fnv` only reads.
- *`w[wi]` is a text of one character.* `ord(w[wi])` makes that text, reads its code and releases it. The loops over the counted bytes, which run more often, work on integers only.
- *The `when` on two conditions* is two booleans and a chain of comparisons. No pair is built in memory.

=== 27.4 The checksum

#prose[`CHECKSUM=1422520636761`]

#prose[It combines the total of all counts, the highest count and the key that has it. Of two keys with the same count the smaller one wins, so the result does not depend on the order in the table.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 28. 06\_mergesort\_radix

=== 28.1 The problem and its data

#prose[Sort 50,000 random integers with a merge sort and check that the result is in order. The function sorts the left half, sorts the right half and merges the two. There is no radix sort in this version, although the directory is named after both.]

#prose[`a` is the array to sort. `tmp` has the same length; `merge_sorted` asks for it.]

=== 28.2 The program — `benchmarks/06_mergesort_radix/algo.sr`

#listing(lang: "super", (```super
// 06_mergesort — 50_000 ints, LCG fill, mergesort, checksum
use std.core.collections

+N = 50_000

+lcg(@rng): i64 {
    v = (rng[0] * 1103515245 + 12345) % 2147483648
    rng[0] = v
    v
}

+merge(a, tmp, lo: i64, mid: i64, hi: i64) => merge_sorted(a, tmp, lo, mid, hi)

+mergesort(a, tmp, lo: i64, hi: i64) {
    if hi - lo <= 1 { return a }
    mid = lo + (hi - lo) / 2
    a = mergesort(a, tmp, lo, mid)
    a = mergesort(a, tmp, mid, hi)
    merge(a, tmp, lo, mid, hi)
}

+main() {
    rng = [395799]
    a = [0; 50_000]
    tmp = [0; 50_000]
    for 0..N { a[it] = lcg(@rng) }
    a = mergesort(a, tmp, 0, N)
    cs = 0
    ok = 1
    for 0..N {
        cs = (cs ^ (a[it] % 4294967296)) * 131 + a[it] / 4294967296
        if it > 0 && a[it] < a[it - 1] { ok = 0 }
    }
    print("CHECKSUM={cs ^ ok}")
}
```,))

=== 28.3 The C

#prose[This program is a good place to see ownership at work. `mergesort` takes an array and returns it, without a single `@`: the line for the left half is `a = mergesort(a, tmp, lo, mid)`.]

- *The array is never copied.* In the C, `mergesort` takes hold of the block (`sup_hold`), hands it down, gets it back and lets go of the old name (`sup_drop`). What moves is a pointer and a count of owners; the 50,000 numbers stay in one block.
- *`merge_sorted` is part of the runtime.* It copies the left half aside, into the stack frame up to 256 numbers and into a temporary block above that, and merges back into `a`. The compiler gives it the array itself, not a copy.
- *The recursion is a C function that calls itself.* Its arguments are pointers and integers.

=== 28.4 The checksum

#prose[`CHECKSUM=3556374819638513243`]

#prose[A running value is multiplied by 131 and mixed with each element in turn, so the order of the elements counts. At the end it is combined with `ok`, which is 1 when every element is at least as large as the one before.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 29. 07\_crc32\_lz4\_compress

=== 29.1 The problem and its data

#prose[Compute the CRC-32 checksum (the one used by ZIP and PNG files) of two texts: a block of 4,096 bytes, made by doubling a 64-byte text six times, and a text of nine such blocks, 36,864 bytes. A loop over the block adds a few random numbers. There is no LZ4 compression in this version.]

#prose[The data is two texts. `crc32_str` comes from `std.fmt.compress`, which is written in Super.]

=== 29.2 The program — `benchmarks/07_crc32_lz4_compress/algo.sr`

#recipe[#listing(lang: "super", (```super
// 07_crc32 — IEEE CRC32 on expanded LCG-scrambled block (parity checksum)
use std.fmt.compress
use std.core.str

#SEED = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.."

+main() {
    block = #SEED
    for 0..6 { block = block + block }
    block_len = 64 * 64
    rng = 8137778
    acc = 0
    for 0..4096 {
        rng = (rng * 1103515245 + 12345) % 2147483648
        acc += (rng % 255) + ord(block[it % block_len])
    }
    payload = block
    for 0..8 { payload = payload + block }
    cs = crc32_str(payload) + crc32_str(block) + acc % 1000
    print("CHECKSUM={cs}")
}
```,))]

=== 29.3 The C

- *`payload = payload + block` appends in place.* Nobody else holds the old value of `payload`, so the compiler turns the line into a call that makes the text longer. The block grows when it has to.
- *`block = block + block` builds a new text* each time, because both sides of the `+` are the text itself, and releases the old one.
- *The CRC loop does three things per byte*: mix the byte in, look up one of 256 table entries, shift by eight bits. The table is a module value in `std.fmt.compress` and is built once.
- *`crc32_str` first turns the text into an array of integers*, one per byte, and releases the array at the end.

=== 29.4 The checksum

#prose[`CHECKSUM=5987620402`]

#prose[It is the sum of the two CRC values and a number below 1,000 from the loop with the random numbers. CRC-32 is a standard, so you can check both values with any other tool that computes it.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 30. 08\_ecs\_simulation

=== 30.1 The problem and its data

#prose[2,000 things move in a field of 600 × 600 for 20 steps. Each step moves everything and turns around whatever left the field; sorts all things into cells of size 10; and takes one point from each thing that has more than three others within a distance of 2. To find them it looks only at the nine cells around a thing.]

#prose[Each property has an array of its own: `px`, `py`, `vx`, `vy` and `hp`. The cells are linked lists in two arrays of integers: `heads[cell]` is the first thing in a cell and `next[i]` the one after `i`; -1 ends the list.]

=== 30.2 The program — `benchmarks/08_ecs_simulation/algo.sr`

#listing(lang: "super", (```super
// 08_ecs — 2000 entities × 20 ticks; SoA + @restrict component arrays (parity with C)
use std.math.core

+N = 2000
+TICKS = 20
+CELL = 10
+GRID = 64
+CELLS = 4096
+LCG_MOD = 2147483648

+lcg(@rng): i64 {
    v = (rng[0] * 1103515245 + 12345) % LCG_MOD
    rng[0] = v
    v
}
+next_f(@rng): f64 => lcg(@rng) / 2147483648.0
+clamp_cell(v: i64): i64 {
    return 0 if v < 0
    return GRID - 1 if v >= GRID
    v
}

// Both axis checks at once: a tuple `when` over the two bounds tests.
+in_grid(nx: i64, ny: i64): bool {
    when (nx >= 0 && ny >= 0, nx < GRID && ny < GRID) {
        (true, true) => true
        else => false
    }
}

// Hot tick body: `@` SoA arrays lower to `T * restrict` with no per-iter bounds shims.
+integrate(@px, @py, @vx, @vy) {
    for 0..N {
        npx, npy, nvx, nvy = px[it] + vx[it], py[it] + vy[it], vx[it], vy[it]
        nvx = -nvx if npx < 0.0 || npx > 600.0
        nvy = -nvy if npy < 0.0 || npy > 600.0
        px[it], py[it], vx[it], vy[it] = npx, npy, nvx, nvy
    }
}

+rebuild_grid(@px, @py, @heads, @next) {
    for 0..CELLS { heads[it] = -1 }
    for 0..N {
        cx, cy = clamp_cell(to_int(px[it] / CELL)), clamp_cell(to_int(py[it] / CELL))
        cell = cy * GRID + cx
        next[it], heads[cell] = heads[cell], it
    }
}
```, ```super
+collide(@px, @py, @hp, heads, next) {
    for 0..N {
        i, cx, cy, hits = it, clamp_cell(to_int(px[it] / CELL)), clamp_cell(to_int(py[it] / CELL)), 0
        for 0..9 {
            ox, oy = it % 3 - 1, it / 3 - 1
            nx, ny = cx + ox, cy + oy
            if !in_grid(nx, ny) { continue }
            id = heads[ny * GRID + nx]
            while id >= 0 {
                if id != i {
                    dx, dy = px[i] - px[id], py[i] - py[id]
                    hits += 1 if dx * dx + dy * dy < 4.0
                }
                id = next[id]
            }
        }
        hp[i] -= 1 if hits > 3
    }
}

+main() {
    rng = [15482888]
    px, py, vx, vy, hp = [0.0; N], [0.0; N], [0.0; N], [0.0; N], [0; N]
    for 0..N {
        px[it], py[it] = next_f(@rng) * 600.0, next_f(@rng) * 600.0
        vx[it], vy[it] = (next_f(@rng) - 0.5) * 2.0, (next_f(@rng) - 0.5) * 2.0
        hp[it] = 10 + lcg(@rng) % 20
    }
    heads, next = [-1; CELLS], [-1; N]
    for 0..TICKS {
        integrate(@px, @py, @vx, @vy)
        rebuild_grid(@px, @py, @heads, @next)
        collide(@px, @py, @hp, heads, next)
    }
    cs = (0..N).map(
        hp[it] + to_int(floor(px[it] * 10.0)) +
            to_int(floor(py[it] * 10.0))
    ).sum()
    print("CHECKSUM={cs}")
}
```,))

=== 30.3 The C

- *Each `@` array is a `restrict` pointer.* `integrate` gets four of them, so the C compiler knows that a write to `px` does not change `vx`.
- *`heads` and `next` are passed to `collide` without `@`.* They too arrive as pointers, and nothing is copied, because `collide` only reads them.
- *`px[it], py[it], vx[it], vy[it] = npx, npy, nvx, nvy`* reads all four values on the right before it writes the first one on the left. In the C these are plain `double` variables.
- *`clamp_cell` and `in_grid` are marked `[[unsequenced]]`* and always inlined, although the program does not ask for it. The compiler sees that they only compute with their arguments.
- *The arrays of 2,000 elements are in the stack frame of `main`.* `heads`, with 4,096 elements, is a block. The steps allocate nothing.

=== 30.4 The checksum

#prose[`CHECKSUM=11972521`]

#prose[It adds the points of all things and their positions, multiplied by ten and rounded down. An error in the search for neighbours changes the points, and an error in the movement changes the positions.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 31. 09\_matmul\_tiled

=== 31.1 The problem and its data

#prose[Multiply two matrices of 256 × 256 floats. The result is one number: the square root of the sum of the squares of all elements.]

#prose[A matrix is one flat array of 65,536 floats, row after row; the element in row `i` and column `j` is at `i * n + j`. The loops run in the order `i`, `k`, `j`. With this order the inner loop goes through one row of `b` and one row of `c` from left to right. The order known from school, `i`, `j`, `k`, would jump a whole row ahead in `b` at each step.]

#prose[The program does not divide the matrices into tiles, and the compiler does not do it either.]

=== 31.2 The program — `benchmarks/09_matmul_tiled/algo.sr`

#listing(lang: "super", (```super
// 09_matmul_tiled — 256×256 f64 multiply
use std.math.core

+N = 256
+NN = 65536

+matmul(@a, @b, @c, n: i64) {
    for i in 0..n {
        for k in 0..n {
            aik = a[i * n + k]
            for j in 0..n {
                c[i * n + j] += aik * b[k * n + j]
            }
        }
    }
}

+main() {
    a = [0.0; 65536]
    b = [0.0; 65536]
    c = [0.0; 65536]
    for 0..NN {
        a[it] = ((it * 17) % 100) / 100.0
        b[it] = ((it * 31) % 100) / 100.0
    }
    matmul(@a, @b, @c, N)
    fro = 0.0
    #simd
    for 0..NN { fro += c[it] * c[it] }
    cs = to_int(floor(sqrt(fro) * 1000.0))
    print("CHECKSUM={cs}")
}
```,))

=== 31.3 The C

- *Three loops stay three loops*, in the order in which the program has them. The compiler does not rearrange them.
- *`@a, @b, @c` are three `double *restrict`*, so the C compiler may assume that writing a row of `c` leaves `b` as it is.
- *`aik` is a local `double`.* It is read once per round of the middle loop.
- *`c[i * n + j] += …` computes the index once*, in a variable of its own, and uses it for reading and for writing.
- *`#simd` on the last loop* makes the compiler check that nothing in the loop stands in the way: no early exit, no inner loop, no text. The C for the loop is the same as without it. Turning a loop into vector instructions is the work of the C compiler, and without `-ffast-math` it has to add floats in the order in which they are written.

=== 31.4 The checksum

#prose[`CHECKSUM=16065614`]

#prose[It is the square root, multiplied by 1,000 and rounded down. A wrong index changes it.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 32. 10\_sha256\_merkle\_tree

=== 32.1 The problem and its data

#prose[Build a hash tree over 1,024 leaves with SHA-256. A leaf is the hash of a message of 64 bytes. Each node above is the hash of its two children, 32 + 32 bytes, and a node without a partner is paired with itself. The levels have 1,024, 512, 256 … nodes, down to one root. That makes 2,047 hashes. SHA-256 adds a second block of 64 bytes to a message of 64 bytes, so each hash works through two blocks.]

#prose[A message is an array of 64 integers, a hash an array of 32, and a level is an array of hashes.]

=== 32.2 The program — `benchmarks/10_sha256_merkle_tree/algo.sr`

#listing(lang: "super", (```super
// 10_sha256_merkle — 1024 leaves; dense msg buffers + std.sec.sha2
use std.sec.sha2
use std.core.collections

+LEAVES = 1024

#inline
+hash_leaf(i: i64) : _ {
    msg = [0; 64]
    for 0..64 { msg[it] = (i * 131 + it * 17) % 256 }
    sha2_256(msg)
}

#inline
+hash_pair(a, b) : _ {
    cat = [0; 64]
    for 0..32 {
        cat[it], cat[it + 32] = a[it], b[it]
    }
    sha2_256(cat)
}

+main() {
    level = []
    for 0..LEAVES { level = arr_push(level, hash_leaf(it)) }
    n = LEAVES
    for 0..20 {
        if n > 1 {
            next = []
            m = (n + 1) / 2
            for 0..m {
                a = level[it * 2]
                b = if it * 2 + 1 < n { level[it * 2 + 1] } else { a }
                next = arr_push(next, hash_pair(a, b))
            }
            level, n = next, m
        }
    }
    cs, d = 0, level[0]
    for 0..32 { cs = cs * 131 + (d[it] % 256) }
    print("CHECKSUM={cs}")
}
```,))

=== 32.3 The C

- *SHA-256 is Super code.* `std.sec.sha2` is compiled with the program. Its helpers for rotating and mixing are one-line C functions with `[[unsequenced]]`, on `int64_t` values that are cut to 32 bits after each step.
- *`level = arr_push(level, …)` appends in place*, because nobody else holds the array. The block doubles when it is full.
- *`a = level[it * 2]` copies no hash.* `a` becomes a second owner of the 32 numbers (`sup_hold`) and lets go of them at the end of the round.
- *`level, n = next, m` moves the new level into `level`.* The old level is released at this point, with all its hashes that nobody else holds.
- *Each hash allocates.* The message, the padded message, the working arrays and the result are blocks of their own, released as soon as they are used up. `sha2_256` is written for clarity; it does not reuse buffers from one call to the next.

=== 32.4 The checksum

#prose[`CHECKSUM=4258982549689610983`]

#prose[It folds the 32 numbers of the root into one integer. SHA-256 is a standard, so any other implementation must arrive at the same root. A single wrong bit in any leaf changes it.]

#part-end(4)

= Part V — Ten Flagship Projects

#prose[Parts I and II taught the language, Part III the standard library, and Part IV showed what the C compiler gets to see. This part uses all of it. Each of the next ten chapters takes one program from the `examples/` directory, prints its complete source, explains the decisions in it, shows the output of `super test`, and ends with a few ideas for changes of your own.]

#prose[Every listing is the file from the repository, and every project passes `super test` with Super 0.1.0.]

#book-table(
  columns: (auto, 0.82fr, 1.2fr, 1.62fr),
  style: "chapter",
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Chapter],
  [Project],
  [Directory],
  [What it teaches],
  [33],
  [Arcade space shooter],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 01\_space\_shooter\`]],
  [ECS, `state` and hot reload, a collision grid, a pilot for the demo],
  [34],
  [Task and auth REST API],
  [`examples/02_task_api`],
  [Modules with private fields, SQLite, password hashes, JWT, tests without a socket],
  [35],
  [Log analyzer],
  [`examples/03_log_analyzer`],
  [Pipelines, sum types, channels and workers, percentiles, `embed`],
  [36],
  [Roguelike dungeon],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 04\_roguelike\_dungeon\`]],
  [A dungeon generator, lines of sight, A\*, a turn-based game in the terminal],
  [37],
  [Tower defense],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 05\_tower\_defense\`]],
  [50 000 creeps in columns, a grid built every tick, VM against native code],
  [38],
  [Physics sandbox],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 06\_physics\_sandbox\`]],
  [Impulses with friction, a quadtree, tasks that return values],
  [39],
  [Realtime chat broker],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 07\_realtime\_chat\_broker\`]],
  [One task that owns the state, WebSocket, `select` with `after`],
  [40],
  [Sharded KV cache engine],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 08\_kv\_cache\_engine\`]],
  [One task per shard, expiry, eviction, batches for Redis],
  [41],
  [HTTP load tester],
  [#text(font: "JetBrains Mono", size: 6.75pt)[\`examples/ \ 09\_http\_load\_tester\`]],
  [Workers and a channel of tickets, percentiles, options],
  [42],
  [Map-reduce engine],
  [`examples/10_mapreduce_kv`],
  [Tasks that return maps, hashing keys to reducers, `embed`],
)

#prose[All ten are built the same way. The rules of the program are in small functions that take values and return values. Clocks, sockets and random numbers are at the edge. Most tests pass in the time or a random generator with a fixed seed, and so can compare exact values. The tests of the servers in chapters 39 and 41 connect to a real server on a free local port.]

#prose[To run any project from the repository root:]

#recipe[#listing(lang: "bash", (```bash
super test examples/01_space_shooter/
```,))]

#prose[You can also `cd` into the directory and run `super test .`, which is what the output blocks below show.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 33. Project 1 — The Arcade Space Shooter

#prose[Rows of enemies march across the terminal and come one row closer at every turn; you steer a ship under them and shoot. Everything on the field, the ship, the enemies and the shots, is an \*entity\* of one ECS world (chapter 20), and the game is a few loops over those that have the right components.]

=== 33.1 Architecture

- *Components* are small structs: `Pos`, `Vel`, `Collider`, `Enemy` and `Sprite`. An enemy has all five. The ship and the shots have no `Enemy`, and that is how the loops tell friend from foe.
- *`state world`* and *`state game`* are the whole game. Because they are `state`, they keep their values when you edit the source under `super run --watch`.
- *`step(key)`* is one frame: a new wave if none is left, the key, movement, borders, collisions. It knows neither a terminal nor a clock, so the tests and the demo call it as the player does.
- *`play`* and *`demo`* are the two ways to call it: one with keys from the terminal, 20 times a second, and one with a pilot that presses the keys, as fast as it goes.

=== 33.2 The complete source

#listing(lang: "super", (```super
// An arcade shooter for the terminal. Everything on the field is an entity of one ECS world.
//
// Play:  super run examples/01_space_shooter/        left and right steer, down stops, space fires, r restarts, q quits
// Watch: super run --watch examples/01_space_shooter/        edit while the game goes on
// Demo:  super run examples/01_space_shooter/ -- --demo 600  a pilot plays that many frames, no terminal needed
// Test:  super test examples/01_space_shooter/

use std.cli.cmd
use std.game.ecs
use std.math.{core, rand}
use std.sys.time
use std.tui

WIDTH = 40
HEIGHT = 16
FRAME_MS = 50
SHIP_SPEED = 12.0
SHOT_SPEED = 20.0

#assert_size(Pos, 16)
Pos = {
    x: f64 = 0.0
    y: f64 = 0.0
}

#assert_size(Vel, 16)
Vel = {
    vx: f64 = 0.0
    vy: f64 = 0.0
}

#assert_size(Collider, 8)
Collider = {
    radius: f64 = 0.5
}

Enemy = {
    hp: i64 = 1
    score: i64 = 100

    damage(@self, amount: i64) : bool {
        self.hp -= amount
        self.hp <= 0
    }
}

Sprite = {
    glyph: str
    color: i64 = 7
}
```, ```super
Game = {
    score: i64 = 0
    health: i64 = 3
    wave: i64 = 0
    ship: i64 = -1
    reload: i64 = 0

    over(self) : bool => self.health <= 0
}

// Both keep their values when the source changes under `super run --watch`.
state world = World.new()
state game = Game{}

place(pos: Pos, vel: Vel, radius: f64, sprite: Sprite) : i64 {
    id = @world.spawn()
    @world.add(id, "Pos", pos)
    @world.add(id, "Vel", vel)
    @world.add(id, "Collider", Collider{radius})
    @world.add(id, "Sprite", sprite)
    id
}

launch() {
    world = World.new()
    game = Game{}
    game.ship = place(Pos{x: WIDTH / 2.0, y: HEIGHT - 1.0}, Vel{}, 0.8, Sprite{glyph: "A", color: 10})
}

/// Wave `n` has `n` rows, at most five, and is faster than the one before. Its front row is tough.
spawn_wave(n: i64) {
    rows = i_min(n, 5)
    for row in 0..rows {
        tough = row == rows - 1
        for col in 0..8 {
            id = place(
                Pos{x: 4.0 + col * 4.0, y: 0.5 + row},
                Vel{vx: row % 2 == 0 ? 3.0 + n : -3.0 - n},
                0.7,
                tough ? Sprite{glyph: "M", color: 13} : Sprite{glyph: "w", color: 11}
            )
            @world.add(id, "Enemy", tough ? Enemy{hp: 2, score: 250} : Enemy{})
        }
    }
}

update(dt: f64) {
    par @(pos: Pos), (vel: Vel) in world {
        pos.x += vel.vx * dt
        pos.y += vel.vy * dt
    }
}
```, ```super
/// Enemies turn at the walls and come one row closer, the ship stops there, and shots leave the field.
hold_borders() {
    for @(pos: Pos), @(vel: Vel) in world {
        outside = pos.x < 0.0 || pos.x > WIDTH - 1.0
        pos.x = clamp(pos.x, 0.0, WIDTH - 1.0)
        if world.has(it, "Enemy") {
            if outside {
                vel.vx = -vel.vx
                pos.y += 1.0
            }
            if pos.y > HEIGHT - 1.0 {
                game.health -= 1
                @world.despawn(it)
            }
        } else {
            if pos.y < 0.0 { @world.despawn(it) }
        }
    }
}

Body = {
    id: i64
    x: f64
    y: f64
    radius: f64

    touches(self, x: f64, y: f64, radius: f64) : bool {
        dx = self.x - x
        dy = self.y - y
        reach = self.radius + radius
        dx * dx + dy * dy <= reach * reach
    }
}

CELL = 4
COLS = WIDTH / CELL
ROWS = HEIGHT / CELL

/// Bodies sorted into square cells. No radius is above half a cell, so whatever touches a point's body
/// is in the cell of that point or in one of the eight around it.
SpatialGrid = {
    cells: _ = [[]; COLS * ROWS]

    column(x: f64) : i64 => i_clamp(x.to_int() / CELL, 0, COLS - 1)
    row(y: f64) : i64 => i_clamp(y.to_int() / CELL, 0, ROWS - 1)

    add(@self, body: Body) {
        @self.cells[SpatialGrid.row(body.y) * COLS + SpatialGrid.column(body.x)].push(body)
    }
```, ```super
    touching(self, x: f64, y: f64, radius: f64) : _ {
        col = SpatialGrid.column(x)
        row = SpatialGrid.row(y)
        found = []
        for r in i_max(row - 1, 0)..i_min(row + 2, ROWS) {
            for c in i_max(col - 1, 0)..i_min(col + 2, COLS) {
                for body in self.cells[r * COLS + c] {
                    if body.touches(x, y, radius) { @found.push(body.id) }
                }
            }
        }
        found
    }
}

/// A shot costs the enemy it hits a point; an enemy that reaches the ship is lost, and so is a life.
collide() {
    grid = SpatialGrid{}
    for (pos: Pos), (ball: Collider) in world {
        if !world.has(it, "Enemy") { @grid.add(Body{id: it, x: pos.x, y: pos.y, radius: ball.radius}) }
    }
    for (pos: Pos), (ball: Collider), @(enemy: Enemy) in world {
        foe = it
        for other in grid.touching(pos.x, pos.y, ball.radius) {
            if other == game.ship {
                game.health -= 1
                @world.despawn(foe)
                break
            }
            // A shot is spent on the first enemy it meets.
            continue if !world.is_alive(other)
            @world.despawn(other)
            if @enemy.damage(1) {
                game.score += enemy.score
                @world.despawn(foe)
                break
            }
        }
    }
}

steer(vx: f64) {
    @world.add(game.ship, "Vel", Vel{vx})
}

fire() {
    ensure game.reload == 0 else { return }
    game.reload = 5
    ship = world.get(game.ship, "Pos")
    shot = place(Pos{x: ship.x, y: ship.y - 1.0}, Vel{vy: -SHOT_SPEED}, 0.4, Sprite{glyph: "|", color: 14})
    @world.add(shot, "Shot", true)
}
```, ```super
press(key: Key) {
    if key.kind == "left" || key.ch == "a" { steer(-SHIP_SPEED) }
    if key.kind == "right" || key.ch == "d" { steer(SHIP_SPEED) }
    if key.kind == "down" || key.ch == "s" { steer(0.0) }
    if key.ch == " " { fire() }
}

/// The key a careful player would press now: under the place where the lowest enemy meets a shot, fire.
pilot() : Key {
    ship = world.get(game.ship, "Pos")
    lowest = -1.0
    gap = 0.0
    for (pos: Pos), (vel: Vel), (_enemy: Enemy) in world {
        if pos.y > lowest {
            lowest = pos.y
            gap = pos.x + vel.vx * (ship.y - pos.y) / SHOT_SPEED - ship.x
        }
    }
    if abs(gap) < 0.7 && game.reload == 0 { return Key{kind: "char", ch: " "} }
    Key{kind: gap < 0.0 ? "left" : "right", ch: ""}
}

/// One frame of the game.
step(key: Key) {
    if world.count_of("Enemy") == 0 {
        game.wave += 1
        spawn_wave(game.wave)
    }
    press(key)
    game.reload = i_max(game.reload - 1, 0)
    update(FRAME_MS / 1000.0)
    hold_borders()
    collide()
}

new_view() : Screen => Screen.new(WIDTH + 2, HEIGHT + 3)

draw(@view: Screen) {
    @view.clear(7, 0)
    @view.print_at(1, 0, "SCORE={game.score} HP={game.health} WAVE={game.wave}", 15, 0, 1)
    @view.block(Rect.new(0, 1, WIDTH + 2, HEIGHT + 2), "")
    for (pos: Pos), (sprite: Sprite) in world {
        @view.print_at(1 + pos.x.to_int(), 2 + pos.y.to_int(), sprite.glyph, sprite.color, 0, 1)
    }
    if game.over() { @view.print_at(WIDTH / 2 - 4, HEIGHT / 2, " GAME OVER ", 15, 1, 1) }
}
```, ```super
/// `frames` frames without a terminal; shows the field at the start and at the end.
demo(frames: i64) {
    view = new_view()
    draw(@view)
    print(view.plain())
    for 0..frames {
        break if game.over()
        step(pilot())
    }
    draw(@view)
    print(view.plain())
}

play(@term: Term) {
    view = new_view()
    while true {
        key = @term.poll()
        break if key.ch == "q" || key.kind == "esc" || (key.kind == "ctrl" && key.ch == "c")
        if key.ch == "r" { launch() }
        if !game.over() { step(key) }
        draw(@view)
        term.draw(@view)
        sleep_ms(FRAME_MS)
    }
}

+main() {
    command = Command.new("space_shooter").opt("demo", "", "FRAMES", "0", "let a pilot play that many frames", false).as_int()
    options = command.parse_cli() or err { return print("{err}") }
    if options.help { return print(command.help()) }
    // A round that was under way before a reload goes on.
    if game.ship < 0 { launch() }
    frames = options.get_int("demo", 0)
    if frames > 0 { return demo(frames) }
    term = Term.open()
    if term.raw { play(@term) } else { demo(200) }
    @term.close()
}

// --- tests ---

x_of(id: i64) : f64 {
    pos = world.get(id, "Pos")
    pos.x
}

enemy_at(x: f64, y: f64, hp: i64) : i64 {
    id = place(Pos{x, y}, Vel{vx: 4.0}, 0.7, Sprite{glyph: "w"})
    @world.add(id, "Enemy", Enemy{hp, score: 70})
    id
}
```, ```super
test "everything with a velocity moves by it" {
    ship = place(Pos{x: 1.0, y: 2.0}, Vel{vx: 10.0, vy: -4.0}, 0.5, Sprite{glyph: "A"})
    rock = @world.spawn()
    @world.add(rock, "Pos", Pos{x: 7.0, y: 7.0})
    update(0.5)
    assert_eq(world.get(ship, "Pos"), Pos{x: 6.0, y: 0.0})
    assert_eq(world.get(rock, "Pos"), Pos{x: 7.0, y: 7.0})
}

test "a wave is that many rows of eight, and its front row is tough" {
    spawn_wave(3)
    assert_eq(world.count_of("Enemy"), 24)
    toughest = 0
    for (pos: Pos), (enemy: Enemy) in world {
        #assert(pos.x >= 0.0 && pos.x <= WIDTH - 1.0)
        assert_eq(enemy.hp, pos.y > 2.0 ? 2 : 1)
        toughest += enemy.hp - 1
    }
    assert_eq(toughest, 8)
}

test "the grid finds what comparing with every body finds" {
    rng = Rng.new(7)
    grid = SpatialGrid{}
    bodies = []
    for 0..200 {
        body = Body{id: it, x: @rng.float_range(0.0, 40.0), y: @rng.float_range(0.0, 16.0), radius: @rng.float_range(0.1, 2.0)}
        @bodies.push(body)
        @grid.add(body)
    }
    met = 0
    for body in bodies {
        found = grid.touching(body.x, body.y, body.radius)
        @found.sort()
        all = bodies.keep(it.touches(body.x, body.y, body.radius)).map(it.id)
        assert_eq(found, all)
        met += len(all)
    }
    // More than each body meeting itself.
    #assert(met > 400)
}
```, ```super
test "shots wear an enemy down, and its score counts once" {
    launch()
    foe = enemy_at(10.0, 5.0, 2)
    first = place(Pos{x: 10.5, y: 5.5}, Vel{}, 0.4, Sprite{glyph: "|"})
    collide()
    #assert(world.is_alive(foe))
    #assert(!world.is_alive(first))
    assert_eq(game.score, 0)
    // Two at once: one kills, the other flies on.
    second = place(Pos{x: 10.0, y: 5.0}, Vel{}, 0.4, Sprite{glyph: "|"})
    third = place(Pos{x: 9.8, y: 5.0}, Vel{}, 0.4, Sprite{glyph: "|"})
    collide()
    #assert(!world.is_alive(foe))
    #assert(world.is_alive(second) != world.is_alive(third))
    assert_eq(game.score, 70)
}

test "a life is lost when an enemy hits the ship and when one gets past it" {
    launch()
    ram = enemy_at(x_of(game.ship), HEIGHT - 1.5, 5)
    collide()
    assert_eq(game.health, 2)
    #assert(!world.is_alive(ram))
    enemy_at(1.0, HEIGHT + 0.0, 5)
    hold_borders()
    assert_eq(game.health, 1)
    assert_eq(world.count_of("Enemy"), 0)
    #assert(world.is_alive(game.ship))
}

test "an enemy turns at the wall and comes closer" {
    foe = enemy_at(WIDTH - 1.0, 3.0, 1)
    update(0.25)
    hold_borders()
    assert_eq(world.get(foe, "Pos"), Pos{x: WIDTH - 1.0, y: 4.0})
    assert_eq(world.get(foe, "Vel"), Vel{vx: -4.0})
}

test "keys steer the ship up to the wall, and firing takes time" {
    launch()
    start = x_of(game.ship)
    step(Key{kind: "left", ch: ""})
    #assert(x_of(game.ship) < start)
    for 0..100 { step(Key{kind: "char", ch: "a"}) }
    assert_eq(x_of(game.ship), 0.0)
    fire()
    fire()
    assert_eq(world.count_of("Shot"), 1)
}
```, ```super
test "the field shows every enemy, and a demo always ends the same" {
    seen = []
    for 0..2 {
        launch()
        for 0..150 { step(pilot()) }
        view = new_view()
        draw(@view)
        @seen.push(view.plain())
    }
    assert_eq(seen[0], seen[1])
    #assert(game.score > 0)
    assert_eq(count(seen[0], "w") + count(seen[0], "M"), world.count_of("Enemy"))
    #assert(contains(seen[0], "SCORE={game.score} HP=3 WAVE={game.wave}"))
    // The ship, and the A of WAVE.
    assert_eq(count(seen[0], "A"), 2)
}
```,))

=== 33.3 Walkthrough

#prose[*Loops over components.* `for (pos: Pos), (ball: Collider), @(enemy: Enemy) in world` visits every entity that has all three, with `it` as its id. `@` marks what the loop may change. `update` says `par` instead of `for`: every entity only changes itself, so the order does not matter, and native code may move several at once.]

#prose[*Despawning while a loop runs.* `collide` and `hold_borders` remove entities from the world that they loop over. That is allowed; `world.is_alive(other)` then keeps a shot that has already hit one enemy from hitting a second.]

#prose[*Finding what touches.* Comparing every enemy with every shot would do for this field, but the grid is the pattern to know. `SpatialGrid` sorts bodies into cells of 4 by 4. No radius is above 2, so what touches a body lies in its cell or in one of the eight around it, and `touching` looks at nothing else. Two circles touch when the squared distance is at most the squared sum of their radii; that needs no square root.]

#prose[*A pilot instead of a recording.* `pilot` answers a `Key`, like the keyboard. It works out where the lowest enemy will be when a shot gets there, and steers under that place. With it, `--demo 600` plays a game that is the same every time and needs no terminal.]

#prose[*Layout contracts.* `#assert_size(Pos, 16)` stops the build when somebody adds a field to `Pos`. The movement loop reads these structs in bulk, so their size is worth a line.]

#prose[*What the tests compare with.* The grid test strews 200 bodies and demands exactly what comparing with \*all\* bodies finds. The other tests place things by hand and state the outcome: two shots at an enemy with one hit point left, and one of them flies on.]

=== 33.4 Running it

#recipe[#listing(lang: "bash", (```bash
super run examples/01_space_shooter/                  # play
super run --watch examples/01_space_shooter/          # play, and edit the source meanwhile
super run examples/01_space_shooter/ -- --demo 200    # let the pilot play
super test examples/01_space_shooter/
```,))]

#prose[The demo prints the field with only the ship on it, and then the field after 200 frames:]

#recipe[#terminal((```text
 SCORE=2000 HP=3 WAVE=2
┌────────────────────────────────────────┐
│      w   w   w   w   w   w   w   w     │
│  M   M   M   M   M   M   M   M         │
│                                        │
│                             |          │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                         A              │
└────────────────────────────────────────┘
```,))]

#prose[The tests report (paths shortened):]

#recipe[#terminal((```text
Finished  main.sr: 274 assertion(s) passed
Finished  super test: 274 passed, 0 file(s) failed
```,))]

#prose[There are 8 test blocks. Most of the assertions come from the grid test, one for each of its 200 bodies.]

=== 33.5 Make it yours

+ *Let them shoot back.* Give a shot of an enemy a positive `vy` and a component `Bomb`, and let the ship lose a life in `collide`.
+ *A shield.* Add a component `Shield{left: i64}` to the ship and spend it before `health`.
+ *Edit while playing.* Start with `--watch`, change `SHOT_SPEED` or the glyph in `launch`, and save. The wave goes on where it was.

=== 33.6 Pitfalls

- A changed `launch` only shows after `r`: the running game keeps the ship it has.
- `world.get(id, "Pos")` answers a copy. To change a component, use `@world.add(id, …)` or a loop with `@`.
- With a larger radius than half a cell, the grid would miss things. Change `CELL` with it; `COLS` and `ROWS` follow.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 34. Project 2 — The Task and Auth REST API

#prose[A backend that you could run: users register and log in, and each keeps a list of tasks that nobody else sees. Users and tasks live in SQLite, passwords are stored as Argon2id hashes, and a login answers a signed token that every task route wants to see.]

=== 34.1 Architecture

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [File],
  [Responsibility],
  [`models.sr`],
  [The tables, the shapes of requests, and all SQL: `Users`, `TaskList`],
  [`auth.sr`],
  [Tokens: who is asking?],
  [`routes.sr`],
  [`Api`: requests into calls of the models, results into answers],
  [`main.sr`],
  [The app with its middleware, the command line, and the integration tests],
)

#book-table(
  columns: (1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Route],
  [Body],
  [Answers],
  [`POST /api/register`],
  [`name`, `password`],
  [201, or 409 when the name is taken],
  [`POST /api/login`],
  [`name`, `password`],
  [200 with a `token`, or 401],
  [`GET /api/tasks`],
  [],
  [200 with all tasks of the user],
  [`POST /api/tasks`],
  [`title`],
  [201 with the task],
  [`GET /api/tasks/:id`],
  [],
  [200 with the task],
  [`PUT /api/tasks/:id`],
  [`title`, `done`],
  [200 with the changed task],
  [`DELETE /api/tasks/:id`],
  [],
  [200 with the task that was],
)

#prose[A body that is not the JSON it should be gives 400, one with an impossible value 422, another content type 415, a task route without a good token 401, and a task that is not there, or not yours, 404.]

=== 34.2 `models.sr`

#listing(lang: "super", (```super
//! Users and tasks, and the SQLite tables they live in. All SQL of the program is here.

use std.core.str
use std.db.sqlite
use std.sec.crypto
use std.sys.fs

SCHEMA = "
CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tasks (
    id INTEGER PRIMARY KEY,
    owner_id INTEGER NOT NULL REFERENCES users (id),
    title TEXT NOT NULL,
    done BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE INDEX IF NOT EXISTS tasks_by_owner ON tasks (owner_id, id);"

/// What `/register` and `/login` take.
+Login = {
    name: str
    password: str

    check(self) : bool! {
        ensure self.name != "" && self.name == trim(self.name) else { fail "a name is required" }
        ensure char_count(self.password) >= 10 else { fail "a password has at least 10 characters" }
        true
    }
}

+CreateTask = {
    title: str
}

+UpdateTask = {
    title: str
    done: bool
}

+Task = {
    id: i64
    title: str
    done: bool
}

/// Everybody who has registered. The password hashes stay in this file.
+Users = {
    -db: Sqlite

    of(db: Sqlite) : Users => Users.{db}
```, ```super
    /// False when the name is taken.
    register(self, who: Login) : bool! {
        hash = argon2id_hash(who.password, pw_new_salt())
        added = self.db.run("INSERT INTO users (name, password_hash) VALUES ($1, $2) ON CONFLICT DO NOTHING", [who.name, hash]) or err { fail err }
        added == 1
    }

    /// The id of the user with this name and password, or 0. A name that nobody has takes as long as a
    /// wrong password, so the time does not tell which names exist.
    login(self, who: Login) : i64! {
        users = self.db.query("SELECT id, password_hash FROM users WHERE name = $1", [who.name]) or err { fail err }
        if len(users) == 0 {
            argon2id_hash(who.password, pw_new_salt())
            return 0
        }
        argon2id_verify(who.password, users[0].password_hash) ? users[0].id : 0
    }
}

/// The tasks of one user. Every statement names the owner, so nobody reaches the tasks of another.
+TaskList = {
    -db: Sqlite
    -owner: i64

    of(db: Sqlite, owner: i64) : TaskList => TaskList.{db, owner}

    every(self) : _! => self.db.query(Task, "SELECT id, title, done FROM tasks WHERE owner_id = $1 ORDER BY id", [self.owner])

    create(self, title: str) : Task! {
        self.db.query_one(Task, "INSERT INTO tasks (owner_id, title) VALUES ($1, $2) RETURNING id, title, done", [self.owner, title])
    }

    /// These three find no row when the task is not there, or not this user's.
    find(self, id: i64) : _! {
        self.db.query(Task, "SELECT id, title, done FROM tasks WHERE id = $1 AND owner_id = $2", [id, self.owner])
    }

    change(self, id: i64, to: UpdateTask) : _! {
        self.db.query(Task, "UPDATE tasks SET title = $3, done = $4 WHERE id = $1 AND owner_id = $2 RETURNING id, title, done", [id, self.owner, to.title, to.done])
    }

    remove(self, id: i64) : _! {
        self.db.query(Task, "DELETE FROM tasks WHERE id = $1 AND owner_id = $2 RETURNING id, title, done", [id, self.owner])
    }
}

/// The database in the file at `path`, with its tables. `:memory:` is one that is gone afterwards.
+open_db(path: str) : Sqlite! {
    db = Sqlite.open(path) or err { fail err }
    db.exec(SCHEMA) or err { fail err }
    db
}
```, ```super
test "a password is stored as a hash, and two equal ones as different hashes" {
    db = open_db(":memory:") or err { panic "{err}" }
    users = Users.of(db)
    for ["amina", "omar"] { #assert(users.register(Login{name: it, password: "correct horse"}) or false) }
    rows = db.query("SELECT password_hash FROM users ORDER BY id", []) or err { panic "{err}" }
    for rows { #assert(starts_with(it.password_hash, "$argon2id$") && !contains(it.password_hash, "horse")) }
    #assert(rows[0].password_hash != rows[1].password_hash)
    assert_eq(users.login(Login{name: "omar", password: "correct horse"}) or -1, 2)
    assert_eq(users.login(Login{name: "omar", password: "correct horsE"}) or -1, 0)
}

test "tasks are still there when the file is opened again" {
    path = fs_temp_dir() + "/task_api_test.db"
    fs_remove(path) or false
    db = open_db(path) or err { panic "{err}" }
    #assert(Users.of(db).register(Login{name: "amina", password: "correct horse"}) or false)
    made = TaskList.of(db, 1).create("Ship") or err { panic "{err}" }
    @db.close()
    again = open_db(path) or err { panic "{err}" }
    assert_eq(TaskList.of(again, 1).every() or [], [made])
    @again.close()
    fs_remove(path) or false
}
```,))

#prose[*The fields that matter are private.* `TaskList` has `-db` and `-owner`. Another file cannot build one with a wrong owner by accident, nor run its own SQL; it calls `TaskList.of(db, owner)`, and from there on every statement carries `owner_id = …`. So "is this task mine?" is not a check that a route could forget.]

#prose[*The hash never leaves.* `Users.login` reads the hash, compares, and answers an id. No struct has a field for it, so no route can send it out.]

#prose[*Numbered parameters.* `$1` is the first value of the array, wherever it stands in the statement. Values are bound, never pasted into the text, so a title such as `'); DROP TABLE tasks; --` is only a title.]

=== 34.3 `auth.sr`

#listing(lang: "super", (```super
//! Who is asking: a signed token says so, for an hour after the login.

use std.core.str
use std.net.http
use std.sec.jwt
use std.sys.time

TOKEN_SECONDS = 3600

+Auth = {
    -secret: str

    /// A short secret can be guessed, and with it anybody signs tokens.
    new(secret: str) : Auth! {
        ensure len(secret) >= 32 else { fail "the secret needs at least 32 characters" }
        Auth.{secret}
    }

    token_for(self, user_id: i64) : str {
        now = DateTime.utc_now().as_unix()
        jwt_make(self.secret, "{user_id}", now, now + TOKEN_SECONDS)
    }

    /// The user id in the request's `Authorization: Bearer …`, or none when it is missing, forged or
    /// too old.
    user_of(self, req: Request) : i64? {
        token = mw_bearer(req) or return none
        checked = jwt_verify(self.secret, token, DateTime.utc_now().as_unix())
        ensure checked.valid else { return none }
        parse_int(checked.sub) or none
    }
}

test "a secret has to be long" {
    #assert_err(Auth.new(""))
    #assert_err(Auth.new("0123456789012345678901234567890"))
    auth = Auth.new("01234567890123456789012345678901") or err { panic "{err}" }
    assert_eq(len(auth.secret), 32)
}

test "a request is from the user that its token names" {
    auth = Auth.new("01234567890123456789012345678901") or err { panic "{err}" }
    req = request("GET", "/", "")
    assert_eq(auth.user_of(req) or 0, 0)
    signed = req_with_header(req, "Authorization", "Bearer " + auth.token_for(42))
    assert_eq(auth.user_of(signed) or 0, 42)
    // Another user in the same token breaks its signature.
    parts, other = split(auth.token_for(42), "."), split(auth.token_for(43), ".")
    mixed = req_with_header(req, "Authorization", "Bearer {parts[0]}.{other[1]}.{parts[2]}")
    assert_eq(auth.user_of(mixed) or 0, 0)
}
```,))

#prose[`Auth.new` refuses a short secret, because with a guessed one anybody signs tokens. `user_of` answers `none` for every kind of bad token; the client learns only that it has to log in.]

=== 34.4 `routes.sr`

#listing(lang: "super", (```super
//! What each route does. Routes turn requests into calls of the models, and their results into answers.

use std.core.str
use std.net.http
use std.db.sqlite
use auth.{Auth}
use models.{CreateTask, Login, TaskList, UpdateTask, Users}

/// What the routes share.
+Api = {
    db: Sqlite
    auth: Auth

    register(self, req: Request) : Response {
        who = req.json(Login) or err { return bad_request({error: err}) }
        who.check() or err { return unprocessable({error: err}) }
        added = Users.of(self.db).register(who) or err { return broken(err) }
        added ? created({name: who.name}) : conflict({error: "this name is taken"})
    }

    login(self, req: Request) : Response {
        who = req.json(Login) or err { return bad_request({error: err}) }
        user_id = Users.of(self.db).login(who) or err { return broken(err) }
        ensure user_id > 0 else { return unauthorized({error: "wrong name or password"}) }
        ok({token: self.auth.token_for(user_id)})
    }

    list(self, req: Request) : Response {
        tasks = self.tasks(req) or return login_first()
        found = tasks.every() or err { return broken(err) }
        ok({tasks: found})
    }

    create(self, req: Request) : Response {
        tasks = self.tasks(req) or return login_first()
        body = req.json(CreateTask) or err { return bad_request({error: err}) }
        ensure trim(body.title) != "" else { return unprocessable({error: "a title is required"}) }
        task = tasks.create(body.title) or err { return broken(err) }
        created(task)
    }

    show(self, req: Request) : Response {
        tasks = self.tasks(req) or return login_first()
        found = tasks.find(req.param_int("id", 0)) or err { return broken(err) }
        first_or_404(found)
    }
```, ```super
    update(self, req: Request) : Response {
        tasks = self.tasks(req) or return login_first()
        body = req.json(UpdateTask) or err { return bad_request({error: err}) }
        ensure trim(body.title) != "" else { return unprocessable({error: "a title is required"}) }
        changed = tasks.change(req.param_int("id", 0), body) or err { return broken(err) }
        first_or_404(changed)
    }

    remove(self, req: Request) : Response {
        tasks = self.tasks(req) or return login_first()
        removed = tasks.remove(req.param_int("id", 0)) or err { return broken(err) }
        first_or_404(removed)
    }

    /// The tasks of the user that the token names.
    -tasks(self, req: Request) : TaskList? {
        user_id = self.auth.user_of(req) or return none
        TaskList.of(self.db, user_id)
    }
}

first_or_404(tasks: _) : Response => len(tasks) > 0 ? ok(tasks[0]) : not_found({error: "no such task"})

login_first() : Response => with_header(unauthorized({error: "log in first"}), "WWW-Authenticate", "Bearer")

/// The reason is for the log, not for the client.
broken(why: str) : Response {
    print("database: {why}")
    unavailable({error: "the database did not answer"})
}
```,))

#prose[Every handler reads from top to bottom, and leaves at the first thing that is wrong: `req.json(CreateTask) or err { return bad_request(…) }`. The type says what the body must look like, so a missing or mistyped field is an error with a text, not a `none` that shows up later. `self.tasks(req) or return login_first()` is the whole access control: without a user there is no `TaskList`, and without a `TaskList` no way to a task.]

=== 34.5 `main.sr`

#listing(lang: "super", (```super
// A task list for many users: SQLite, hashed passwords and signed tokens.
//
// Run:   export TASK_API_SECRET=$(openssl rand -hex 32)
//        super run examples/02_task_api/          (-- --port N, -- --db FILE)
// Test:  super test examples/02_task_api/
//
//   J='Content-Type: application/json'
//   curl -H "$J" -d '{"name":"amina","password":"correct horse"}' localhost:8787/api/register
//   curl -H "$J" -d '{"name":"amina","password":"correct horse"}' localhost:8787/api/login
//   curl -H "$J" -H "Authorization: Bearer $TOKEN" -d '{"title":"Ship"}' localhost:8787/api/tasks

use std.cli.cmd
use std.core.str
use std.fmt.json
use std.net.http
use std.sec.crypto
use std.sec.jwt
use std.sys.env
use std.sys.time
use auth.{Auth}
use models.{open_db}
use routes.{Api}

+build_app(api: Api) : App {
    app = App.new()
    @app
        .use(Mw.RequestId)
        .use(Mw.Security)
        .use(Mw.StripSlash)
        .get("/health", |req| { ok({ok: true}) })
        .group("/api")
        .use(Mw.Json)
        .use_max_body(65536)
        .post("/register", |req| { api.register(req) })
        .post("/login", |req| { api.login(req) })
        .crud("/tasks", CrudHandlers.rest(
            |req| { api.list(req) },
            |req| { api.create(req) },
            |req| { api.show(req) },
            |req| { api.update(req) },
            |req| { api.remove(req) }
        ))
        .end()
}

/// An app on an empty database that is gone afterwards.
throwaway_app(secret: str) : App! {
    auth = Auth.new(secret) or err { fail err }
    db = open_db(":memory:") or err { fail err }
    build_app(Api.{db, auth})
}
```, ```super
/// One user's way through the API, for a quick look at a fresh build: `--self-test`.
self_test() : bool! {
    app = throwaway_app(rand_hex(32)) or err { fail err }
    web = TestClient.new(app)
    amina = sign_up(@web, "amina")
    made = ask(@web, amina, "POST", "/api/tasks", {title: "Ship"})
    ensure made.status == 201 else { fail "creating a task answered {made.status}: {made.body}" }
    listed = ask(@web, amina, "GET", "/api/tasks", "")
    ensure contains(listed.body, "Ship") else { fail "the task is not listed: {listed.body}" }
    true
}

+main() : i64 {
    command = Command.new("task_api")
        .flag("self-test", "", "try the API on an empty database, then exit")
        .opt("port", "p", "PORT", "8787", "listen port", false).as_int()
        .opt("db", "", "FILE", "tasks.db", "the SQLite database", false)
    options = command.parse_cli() or err {
        print("{err}")
        return 2
    }
    if options.help {
        print(command.help())
        return 0
    }
    if options.flag("self-test") {
        self_test() or err {
            print("self-test: {err}")
            return 1
        }
        print("self-test ok")
        return 0
    }
    auth = Auth.new(env_get_or("TASK_API_SECRET", "")) or err {
        print("set TASK_API_SECRET: {err}, for example from `openssl rand -hex 32`")
        return 1
    }
    path = options.get("db")
    db = open_db(path) or err {
        print("cannot open {path}: {err}")
        return 1
    }
    port = options.get_int("port", 8787)
    addr = "127.0.0.1:{port}"
    print("listening on {addr}")
    app = build_app(Api.{db, auth})
    @app.serve(addr) or err {
        print("cannot serve on {addr}: {err}")
        return 1
    }
    0
}
```, ```super
/// Send `body` with the bearer token `token`.
ask(@web: TestClient, token: str, method: str, path: str, body: _) : Response {
    req = req_with_header(request(method, path, json_body(body)), "Content-Type", HTTP_JSON)
    @web.send(req_with_header(req, "Authorization", "Bearer {token}"))
}

/// Register `name` and log in: the token.
sign_up(@web: TestClient, name: str) : str {
    who = {name, password: "correct horse"}
    @web.post("/api/register", who)
    json_get_str(@web.post("/api/login", who).body, "token") or ""
}

// --- integration tests: requests go in, answers come out ---

TEST_SECRET = "only the tests sign with this secret"

test_client() : TestClient {
    app = throwaway_app(TEST_SECRET) or err { panic "{err}" }
    TestClient.new(app)
}

test "register: the name is free, then taken" {
    web = test_client()
    who = {name: "amina", password: "correct horse"}
    made = @web.post("/api/register", who)
    assert_eq([made.status, @web.post("/api/register", who).status], [201, 409])
    // Neither the password nor its hash is in the answer.
    assert_eq(made.body, r#"{"name":"amina"}"#)
}

test "register: what is wrong with the request" {
    web = test_client()
    assert_eq(@web.post("/api/register", r#"{"name":"#).status, 400)
    assert_eq(@web.post("/api/register", {name: "amina"}).status, 400)
    assert_eq(@web.post("/api/register", {name: "amina", password: 12345678901}).status, 400)
    assert_eq(@web.post("/api/register", {name: "amina", password: "too short"}).status, 422)
    assert_eq(@web.post("/api/register", {name: " ", password: "correct horse"}).status, 422)
    assert_eq(@web.send(request("POST", "/api/register", "name=amina")).status, 415)
    // Nobody was registered on the way.
    assert_eq(@web.post("/api/register", {name: "amina", password: "correct horse"}).status, 201)
}
```, ```super
test "login: only the right password gives a token" {
    web = test_client()
    amina = sign_up(@web, "amina")
    #assert(jwt_verify(TEST_SECRET, amina, DateTime.utc_now().as_unix()).valid)
    wrong = @web.post("/api/login", {name: "amina", password: "wrong horses"})
    nobody = @web.post("/api/login", {name: "omar", password: "correct horse"})
    assert_eq([wrong.status, nobody.status], [401, 401])
    // The answer does not tell which of the two was wrong.
    assert_eq(wrong.body, nobody.body)
    assert_eq(@web.post("/api/login", "[]").status, 400)
}

test "tasks: create, list, show, update and delete" {
    web = test_client()
    amina = sign_up(@web, "amina")
    assert_eq(ask(@web, amina, "GET", "/api/tasks", "").body, r#"{"tasks":[]}"#)
    made = ask(@web, amina, "POST", "/api/tasks", {title: "Ship"})
    ship = r#"{"done":false,"id":1,"title":"Ship"}"#
    assert_eq(made.status, 201)
    assert_eq(made.body, ship)
    ask(@web, amina, "POST", "/api/tasks", {title: "Rest"})
    rest = r#"{"done":false,"id":2,"title":"Rest"}"#
    assert_eq(ask(@web, amina, "GET", "/api/tasks", "").body, "\{\"tasks\":[{ship},{rest}]\}")
    assert_eq(ask(@web, amina, "GET", "/api/tasks/2", "").body, rest)

    changed = ask(@web, amina, "PUT", "/api/tasks/1", {title: "Shipped", done: true})
    assert_eq(changed.status, 200)
    shipped = r#"{"done":true,"id":1,"title":"Shipped"}"#
    assert_eq(changed.body, shipped)
    assert_eq(ask(@web, amina, "GET", "/api/tasks/1", "").body, shipped)

    assert_eq(ask(@web, amina, "DELETE", "/api/tasks/1", "").status, 200)
    assert_eq(ask(@web, amina, "GET", "/api/tasks/1", "").status, 404)
    assert_eq(ask(@web, amina, "GET", "/api/tasks", "").body, "\{\"tasks\":[{rest}]\}")
}
```, ```super
test "tasks: what is wrong with the request" {
    web = test_client()
    amina = sign_up(@web, "amina")
    ask(@web, amina, "POST", "/api/tasks", {title: "Ship"})
    for ["", "   "] {
        assert_eq(ask(@web, amina, "POST", "/api/tasks", {title: it}).status, 422)
        assert_eq(ask(@web, amina, "PUT", "/api/tasks/1", {title: it, done: true}).status, 422)
    }
    assert_eq(ask(@web, amina, "POST", "/api/tasks", {name: "Ship"}).status, 400)
    assert_eq(ask(@web, amina, "PUT", "/api/tasks/1", {title: "Ship"}).status, 400)
    assert_eq(ask(@web, amina, "PUT", "/api/tasks/9", {title: "Ship", done: true}).status, 404)
    assert_eq(ask(@web, amina, "DELETE", "/api/tasks/9", "").status, 404)
    assert_eq(ask(@web, amina, "GET", "/api/tasks/one", "").status, 404)
    assert_eq(ask(@web, amina, "GET", "/api/elsewhere", "").status, 404)
    // What looks like SQL is only a title.
    sly = "'); DROP TABLE tasks; --"
    assert_eq(json_get_str(ask(@web, amina, "POST", "/api/tasks", {title: sly}).body, "title") or "", sly)
    assert_eq(json_get_str(ask(@web, amina, "GET", "/api/tasks/1", "").body, "title") or "", "Ship")
}

test "tasks: nobody reaches the tasks of another user" {
    web = test_client()
    amina, omar = sign_up(@web, "amina"), sign_up(@web, "omar")
    ask(@web, amina, "POST", "/api/tasks", {title: "Secret"})
    assert_eq(ask(@web, omar, "GET", "/api/tasks", "").body, r#"{"tasks":[]}"#)
    assert_eq(ask(@web, omar, "GET", "/api/tasks/1", "").status, 404)
    assert_eq(ask(@web, omar, "PUT", "/api/tasks/1", {title: "Mine", done: true}).status, 404)
    assert_eq(ask(@web, omar, "DELETE", "/api/tasks/1", "").status, 404)
    assert_eq(ask(@web, amina, "GET", "/api/tasks/1", "").body, r#"{"done":false,"id":1,"title":"Secret"}"#)
}

test "tasks: every route wants a token that is signed and fresh" {
    web = test_client()
    amina = sign_up(@web, "amina")
    ask(@web, amina, "POST", "/api/tasks", {title: "Ship"})
    now = DateTime.utc_now().as_unix()
    forged = jwt_make("some other secret, also long enough", "1", now, now + 60)
    expired = jwt_make(TEST_SECRET, "1", now - 7200, now - 3600)
    for token in ["", "nonsense", forged, expired] {
        answers = [
            ask(@web, token, "GET", "/api/tasks", ""),
            ask(@web, token, "POST", "/api/tasks", {title: "No"}),
            ask(@web, token, "GET", "/api/tasks/1", ""),
            ask(@web, token, "PUT", "/api/tasks/1", {title: "No", done: true}),
            ask(@web, token, "DELETE", "/api/tasks/1", ""),
        ]
        assert_eq(answers.map(it.status), [401, 401, 401, 401, 401])
        assert_eq(header_of(answers[0], "WWW-Authenticate") or "", "Bearer")
    }
    assert_eq(@web.get("/api/tasks").status, 401)
    assert_eq(ask(@web, amina, "GET", "/api/tasks", "").body, r#"{"tasks":[{"done":false,"id":1,"title":"Ship"}]}"#)
}
```, ```super
test "health needs no login" {
    web = test_client()
    assert_eq(@web.get("/health").status, 200)
}
```,))

#prose[*The secret comes from the environment.* There is no default: without `TASK_API_SECRET` the program says what to do and exits with status 1. A default in the source would work in production too, and everybody could read it.]

#prose[*Tests without a socket.* `TestClient` hands a request to the app, through all its middleware, and gives back the answer. Each test has a database of its own in memory. They compare the exact JSON, and they make bad tokens themselves: one signed with another secret, and one that has expired.]

=== 34.6 Running it

#recipe[#listing(lang: "bash", (```bash
export TASK_API_SECRET=$(openssl rand -hex 32)
super run examples/02_task_api/                       # listens on 127.0.0.1:8787, keeps tasks.db
super run examples/02_task_api/ -- --port 9000 --db /tmp/other.db
super run examples/02_task_api/ -- --self-test        # one user's way through the API, no port
super test examples/02_task_api/
```,))]

#prose[A conversation with it:]

#recipe[#terminal((```text
$ curl -H 'Content-Type: application/json' -d '{"name":"amina","password":"correct horse"}' localhost:8787/api/register
{"name":"amina"}
$ curl -H 'Content-Type: application/json' -H "Authorization: Bearer $TOKEN" -d '{"title":"Ship"}' localhost:8787/api/tasks
{"done":false,"id":1,"title":"Ship"}
$ curl localhost:8787/api/tasks
{"error":"log in first"}
```,))]

#prose[The tests report (paths shortened):]

#recipe[#terminal((```text
Finished  auth.sr: 6 assertion(s) passed
Finished  main.sr: 52 assertion(s) passed
Finished  models.sr: 9 assertion(s) passed
Finished  routes.sr: 0 assertion(s) passed
Finished  super test: 67 passed, 0 file(s) failed
```,))]

#prose[There are 12 test blocks. `routes.sr` has none of its own: the tests in `main.sr` call every route.]

=== 34.7 Make it yours

+ *Pages.* Let `GET /api/tasks` take `?after=ID` and add `AND id > $2 … LIMIT 50` to the query.
+ *Slow down guessing.* Count failed logins of a name in a table, and answer 429 for a while after the fifth.
+ *Change the schema.* `CREATE TABLE IF NOT EXISTS` does not change a table that is there. `examples/32_notes_api` shows migrations, and the same program on PostgreSQL.

=== 34.8 Pitfalls

- A token stays good until it expires, whatever happens to the user meanwhile. That is the price of not asking the database; keep `TOKEN_SECONDS` short.
- With a new secret, all tokens given out before are void and everybody has to log in again.
- The server speaks plain HTTP on the loopback address. Put a proxy with TLS in front of it before a password travels over a network.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 35. Project 3 — The Log Analyzer

#prose[A million log lines: how many failed, why, and how slow was the rest? The program makes its own log, always the same one, or reads yours, and spreads the work over sixteen workers.]

=== 35.1 Architecture

- *`parse`* turns a line into a `Record`, or fails with a reason. What became of the request is a `Status`: `Fine`, `Slow(ms)` or `Failed(code, reason)`.
- *`Tally`* is everything the program counts. `Tally.of(text)` counts some lines, and `join` adds two tallies. Because the order of adding does not matter, neither does which worker counted what.
- *`Chunk`* is work for one worker: lines to make and count (`Made`), or lines from a file (`Read`).
- *`analyze(feed)`* starts the workers, lets `feed` send the chunks, and adds up what the workers answer.

=== 35.2 The complete source

#listing(lang: "super", (```super
// A log analyzer: what went wrong in a million lines, and how slow was it?
//
// Run:  super run examples/03_log_analyzer/        (makes its own million lines; -- --lines N for another number)
//       super run examples/03_log_analyzer/ -- --file server.log
// Test: super test examples/03_log_analyzer/
//
// A line looks like `2026-01-01T00:00:07.123Z ERROR api 503 187ms upstream timeout`.

use std.cli.cmd
use std.core.str
use std.io.fs
use std.math.rand

WORKERS = 16
LINES_PER_CHUNK = 2000
/// Slower answers count as slow, and latencies from `LONGEST` on share the last place of the histogram.
SLOW_MS = 500
LONGEST = 5000

LEVELS = ["INFO", "WARN", "ERROR"]
SERVICES = ["api", "auth", "billing", "search"]
REASONS = ["upstream timeout", "connection reset", "out of memory"]

/// Twelve requests, a broken line and an empty one: few enough to count by hand.
Sample = embed "assets/sample.log"

/// What became of a request.
Status = {
    Fine
    Slow(ms: i64)
    Failed(code: i64, reason: str)

    failed(self) : bool {
        when self {
            Status.Failed => true
            else => false
        }
    }
}

Record = {
    level: str
    service: str
    ms: i64
    status: Status
}
```, ```super
parse(line: str) : Record! {
    parts = split(line, " ")
    ensure len(parts) >= 5 && LEVELS.contains(parts[1]) && ends_with(parts[4], "ms") else { fail "not a log line: {line}" }
    code = parse_int(parts[3]) or err { fail err }
    ms = parse_int(strip_suffix(parts[4], "ms")) or err { fail err }
    status = Status.Fine
    if ms > SLOW_MS { status = Status.Slow(ms) }
    if code >= 500 { status = Status.Failed(code, join(parts[5..len(parts)], " ")) }
    Record.{level: parts[1], service: parts[2], ms, status}
}

/// The counts of some part of a log. Those of two parts add up to those of both.
Tally = {
    lines: i64 = 0
    malformed: i64 = 0
    slow: i64 = 0
    levels: _ = {}
    services: _ = {}
    reasons: _ = {}
    /// How many answers took that many milliseconds.
    latency: _ = [0; LONGEST + 1]

    of(text: str) : Tally {
        rows = lines(text).keep(it != "")
        records = rows.map(parse(it) or none).keep(it != none)
        tally = Tally{lines: len(rows), malformed: len(rows) - len(records)}
        by_level, by_service = records.group_by(it.level), records.group_by(it.service)
        for by_level.keys() { tally.levels[it] = len(by_level[it]) }
        for by_service.keys() { tally.services[it] = len(by_service[it]) }
        for records {
            tally.latency[it.ms < LONGEST ? it.ms : LONGEST] += 1
            when it.status {
                Status.Fine => {}
                Status.Slow => tally.slow += 1
                Status.Failed { reason } => @add(@tally.reasons, reason, 1)
            }
        }
        tally
    }

    join(@self, other: Tally) {
        self.lines += other.lines
        self.malformed += other.malformed
        self.slow += other.slow
        for other.levels.keys() { @add(@self.levels, it, other.levels[it]) }
        for other.services.keys() { @add(@self.services, it, other.services[it]) }
        for other.reasons.keys() { @add(@self.reasons, it, other.reasons[it]) }
        for other.latency { self.latency[index] += it }
    }
```, ```super
    /// The time that `percent` of the answers did not exceed.
    percentile(self, percent: f64) : i64 {
        left = (self.latency.sum() * percent / 100.0).ceil()
        for self.latency {
            left -= it
            if left <= 0 { return index }
        }
        LONGEST
    }

    report(self) {
        print("{self.lines} lines, {self.malformed} malformed")
        table("by level", self.levels)
        table("by service", self.services)
        table("why requests failed", self.reasons)
        print("{self.slow} answers took longer than {SLOW_MS} ms")
        print("latency: p50 {self.percentile(50.0)} ms, p95 {self.percentile(95.0)} ms, p99 {self.percentile(99.0)} ms")
    }
}

/// Add `n` to `counts[key]`.
add(@counts: _, key: str, n: i64) { counts[key] = (counts[key] or 0) + n }

table(title: str, counts: _) {
    print(title)
    names = counts.keys()
    @names.sort()
    for names { print("  " + pad_right(it, 20, " ") + pad_left("{counts[it]}", 9, " ")) }
}

// --- the log ---

/// `count` lines from line `start` on. They depend on nothing else, so it does not matter which
/// worker makes them.
make_lines(start: i64, count: i64) : str {
    rng = Rng.new(start)
    rows = []
    for at in start..start + count {
        seconds = at / 1000
        clock = [seconds / 3600 % 24, seconds / 60 % 60, seconds % 60].map(pad_left("{it}", 2, "0"))
        time = "2026-01-01T" + join(clock, ":") + "." + pad_left("{at % 1000}", 3, "0") + "Z"
        // Most answers are fast, and few take very long.
        ms = (15.0 / @rng.float_range(0.004, 1.0)).to_int()
        level, code, why = ms > SLOW_MS ? "WARN" : "INFO", 200, ""
        if @rng.chance(0.02) { level, code, why = "ERROR", 503, " " + REASONS[@rng.range(0, len(REASONS))] }
        row = "{time} {level} {SERVICES[@rng.range(0, len(SERVICES))]} {code} {ms}ms{why}"
        // Now and then the writer was interrupted.
        @rows.push(@rng.chance(0.001) ? row[0..30] : row)
    }
    join(rows, "\n")
}
```, ```super
// --- the workers ---

/// Work for one worker: lines that it makes, or that came from a file.
Chunk = {
    Made(start: i64, count: i64)
    Read(text: str)
}

count_chunks(chunks: chan[Chunk]) : Tally {
    tally = Tally{}
    for chunk in chunks {
        when chunk {
            Chunk.Made { start, count } => @tally.join(Tally.of(make_lines(start, count)))
            Chunk.Read { text } => @tally.join(Tally.of(text))
        }
    }
    tally
}

/// Add up what the workers count in the chunks that `feed` sends.
analyze(feed: _) : Tally {
    // Few chunks wait at a time, so memory does not grow with the number of lines.
    chunks = chan[Chunk](WORKERS)
    total = Tally{}
    scope {
        workers = []
        for 0..WORKERS { @workers.push(spawn count_chunks(chunks)) }
        feed(chunks)
        chunks.close()
        for workers { @total.join(await it) }
    }
    total
}

analyze_made(count: i64) : Tally {
    analyze(|chunks| {
        for 0..(count + LINES_PER_CHUNK - 1) / LINES_PER_CHUNK {
            start = it * LINES_PER_CHUNK
            chunks.send(Chunk.Made(start, i_min(LINES_PER_CHUNK, count - start)))
        }
    })
}

/// `text` in pieces of at most `size` bytes that end where a line does; a longer line stays whole.
pieces(text: str, size: i64) : _ {
    ensure byte_len(text) > size else { return [text] }
    // Halves of halves: so a long text is copied a few times, not once for every piece.
    newline = byte_find_from(text, "\n", byte_len(text) / 2)
    if newline < 0 || newline + 1 == byte_len(text) { newline = byte_find(text, "\n") }
    ensure newline >= 0 && newline + 1 < byte_len(text) else { return [text] }
    pieces(byte_slice(text, 0, newline + 1), size) + pieces(byte_slice(text, newline + 1, byte_len(text)), size)
}
```, ```super
analyze_text(text: str, size: i64) : Tally {
    analyze(|chunks| { for pieces(text, size) { chunks.send(Chunk.Read(it)) } })
}

+main() {
    command = Command.new("log_analyzer")
        .opt("file", "f", "FILE", "", "the log to read; without it the program makes one", false)
        .opt("lines", "n", "N", "1000000", "how many lines to make", false).as_int()
    options = command.parse_cli() or err { return print("{err}") }
    if options.help { return print(command.help()) }
    path = options.get("file")
    if path == "" { return analyze_made(options.get_int("lines", 1000000)).report() }
    text = io_read_file(path) or err { return print("cannot read {path}: {err}") }
    analyze_text(text, 100000).report()
}

// --- tests ---

test "a line is parsed into what became of the request" {
    fine = parse("2026-01-01T00:00:00.001Z INFO api 200 500ms") or err { panic "{err}" }
    assert_eq(fine, Record{level: "INFO", service: "api", ms: 500, status: Status.Fine})
    slow = parse("2026-01-01T00:00:00.001Z WARN api 200 501ms") or err { panic "{err}" }
    assert_eq(slow.status, Status.Slow(501))
    failed = parse("2026-01-01T00:00:00.001Z ERROR auth 503 9000ms out of memory") or err { panic "{err}" }
    assert_eq(failed.status, Status.Failed(503, "out of memory"))
    for ["", "INFO api 200 5ms", "T DEBUG api 200 5ms", "T INFO api two 5ms", "T INFO api 200 5s", "T INFO api 200 ms"] {
        #assert_err(parse(it))
    }
}

test "the sample has the counts that one gets by hand" {
    for size in [1, 100, 100000] {
        tally = analyze_text(Sample, size)
        assert_eq([tally.lines, tally.malformed, tally.slow], [13, 1, 2])
        assert_eq(tally.levels, {INFO: 7, ERROR: 3, WARN: 2})
        assert_eq(tally.services, {api: 7, auth: 2, billing: 1, search: 2})
        assert_eq(tally.reasons, {"upstream timeout": 2, "out of memory": 1})
        // 10 20 30 40 50 60 | 70 80 500 501 700 and 9000, which counts as 5000.
        assert_eq([tally.percentile(50.0), tally.percentile(75.0), tally.percentile(100.0)], [60, 500, 5000])
    }
}
```, ```super
test "a made log has the counts that searching its text gives" {
    text = join((0..7).map(make_lines(it * LINES_PER_CHUNK, it < 6 ? LINES_PER_CHUNK : 345)), "\n")
    tally = analyze_made(12345)
    assert_eq(tally.lines, 12345)
    #assert(tally.malformed > 0)
    assert_eq(tally.levels["ERROR"], REASONS.map(count(text, it)).sum())
    for name in SERVICES { assert_eq(tally.services[name], count(text, " {name} 200 ") + count(text, " {name} 503 ")) }
    for why in REASONS { assert_eq(tally.reasons[why], count(text, why)) }
    // The same log from a text, in chunks of other sizes.
    assert_eq(analyze_text(text, 50000), tally)
}

test "percentiles are those of the sorted latencies" {
    text = make_lines(0, 10000)
    tally = Tally.of(text)
    all = []
    for line in lines(text) {
        record = parse(line) or { continue }
        @all.push(i_min(record.ms, LONGEST))
    }
    @all.sort()
    for percent in [1, 50, 95, 99, 100] {
        assert_eq(tally.percentile(percent * 1.0), all[(len(all) * percent + 99) / 100 - 1])
    }
}
```,))

=== 35.3 Walkthrough

#prose[*A pipeline that drops what is broken.* `rows.map(parse(it) or none).keep(it != none)` parses every line and keeps the good ones. The number of broken ones is the difference of two lengths. `group_by(it.level)` then answers a map from each level to its records.]

#prose[*The sum type at work.* `when it.status` has one arm for each case, and `Status.Failed { reason }` takes the reason out of the case that has one. A `when` that leaves out a case is a compile error (E0202), so a new kind of status cannot be forgotten here.]

#prose[*Percentiles without sorting.* `latency[ms]` counts the answers that took that long. The 95th percentile is where the running sum passes 95 % of all. Such a histogram has a fixed size, and two of them add up; two sorted lists do not. The last place collects everything from `LONGEST` on, so a percentile up there reads as 5000 ms.]

#prose[*Workers and a channel.* `spawn count_chunks(chunks)` starts a task that takes chunks until the channel is closed, and `await` gets its tally. The channel holds sixteen chunks at most: `feed` waits when the workers are behind, so of a log that the program makes, only a few chunks are in memory at a time. `scope` makes sure that no worker outlives the function.]

#prose[*The same log every time.* `make_lines(start, count)` seeds its random numbers with the number of its first line. So a chunk has the same lines whichever worker makes it, and whenever.]

#prose[*What the tests compare with.* The numbers for `assets/sample.log` were counted by hand; it is embedded into the program, so the test needs no file. For a made log, the tests search its text for ` api 503 ` and the like, and sort all latencies to check the percentiles.]

=== 35.4 Running it

#recipe[#listing(lang: "bash", (```bash
super run examples/03_log_analyzer/                       # a million lines of its own
super run examples/03_log_analyzer/ -- --file server.log
super test examples/03_log_analyzer/
```,))
#terminal((```text
1000000 lines, 1058 malformed
by level
  ERROR                   19973
  INFO                   953317
  WARN                    25652
by service
  api                    249769
  auth                   249215
  billing                250044
  search                 249914
why requests failed
  connection reset         6700
  out of memory            6686
  upstream timeout         6587
25652 answers took longer than 500 ms
latency: p50 29 ms, p95 278 ms, p99 1081 ms
```,))]

#prose[Built with `super build --release`, that took between 4 and 7 seconds and 69 MiB of memory at its peak, on a desktop processor with 32 hardware threads that had other work too. All cores together spent 62 to 70 seconds. A tenth of the lines needed 67 MiB: the memory does not grow with the log. A program that uses channels is built with the VM inside, so the built program is no faster than `super run`, which took 3.5 and 4.6 seconds in the same minute in which the built one took 4.0 and 4.4.]

#prose[With `--file` the whole file is read into memory first.]

#recipe[#terminal((```text
Finished  main.sr: 40 assertion(s) passed
Finished  super test: 40 passed, 0 file(s) failed
```,))]

#prose[There are 4 test blocks.]

=== 35.5 Make it yours

+ *Errors per minute.* Group by `parts[0][0..16]` as well, and print the worst minute.
+ *Your own format.* Only `parse` knows what a line looks like. Change it, and `assets/sample.log` with it.
+ *Percentiles per service.* Give `Tally` a histogram for each service, and add them up in `join`.

=== 35.6 Pitfalls

- A worker that loops over a channel ends when the channel is closed. Without `chunks.close()`, `await` would wait forever.
- The VM copies a text that it hands to a function. That is why `pieces` halves a file again and again instead of cutting one piece after another from its front.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 36. Project 4 — The Roguelike Dungeon

#prose[You wake up in a dark dungeon. There is gold in the rooms, there are potions, and there are rats, which sleep until they see you. Three levels down is the way out. The dungeons are dug from a seed, so number 7 is the same dungeon for everybody.]

=== 36.1 Architecture

- *`Dungeon.dig`* makes the map: solid rock is cut into parts, each part gets a room, and corridors join them.
- *`sees`* decides whether there is a free line between two cells.
- *`Game`* has the map, the rats, the items and you. `turn(dx, dy)` is one turn: you go or hit, then every rat that is awake takes a step.
- *`Grid`* of `std.game.ai` finds the shortest way for the rats (`astar`) and all distances at once for the pilot (`flood`).
- *`draw`* paints into a `Screen` of `std.tui`; `play` shows it in the terminal, `demo` prints it.

=== 36.2 The complete source

#listing(lang: "super", (```super
// A small roguelike: collect the gold of a dark dungeon and get out before the rats get you.
//
// Run:  super run examples/04_roguelike_dungeon/        (arrows or wasd move, r restarts, q quits)
//       super run examples/04_roguelike_dungeon/ -- --demo 80 --seed 7
// Test: super test examples/04_roguelike_dungeon/
//
// `@` is you, `r` a rat, `$` gold, `!` a potion and `>` the stairs. Walk into a rat to hit it.

use std.cli.cmd
use std.core.{collections, str}
use std.game.ai
use std.math.{core, rand}
use std.sys.time
use std.tui

WIDTH = 60
HEIGHT = 20
/// No piece of the map is cut into parts narrower or lower than this.
MIN_WIDTH = 10
MIN_HEIGHT = 6
SIGHT = 9
FULL_HP = 12
LEVELS = 3

/// What can lie on the floor.
Thing = {
    Gold(coins: i64)
    Potion
    Stairs

    glyph(self) : str {
        when self {
            Thing.Gold => "$"
            Thing.Potion => "!"
            Thing.Stairs => ">"
        }
    }
}

Item = {
    x: i64
    y: i64
    thing: Thing
}

Room = {
    x: i64
    y: i64
    w: i64
    h: i64
```, ```super
    mid_x(self) : i64 => self.x + self.w / 2
    mid_y(self) : i64 => self.y + self.h / 2
}

Rat = {
    x: i64
    y: i64
    hp: i64 = 2
    /// It hunts from the first time it sees you.
    awake: bool = false
}

/// The cell of a grid in one number, as `Grid` counts them.
cell(x: i64, y: i64) : i64 => y * WIDTH + x

/// Which of `some` rats or items is on that cell, or -1.
index_at(some: _, x: i64, y: i64) : i64 {
    for some { if it.x == x && it.y == y { return index } }
    -1
}

// --- the map ---

/// Rooms and corridors in solid rock.
Dungeon = {
    grid: Grid
    rooms: _ = []

    dig(@rng: Rng) : Dungeon {
        dungeon = Dungeon{grid: Grid{w: WIDTH, h: HEIGHT, cells: arr_new(WIDTH * HEIGHT, 1)}}
        @dungeon.split(Room{x: 0, y: 0, w: WIDTH, h: HEIGHT}, @rng)
        dungeon
    }
```, ```super
    /// Cut `area` in two until the parts are small, dig a room in each, and join the halves of every cut:
    /// so all rooms are joined. Answers one room of the area, where the next corridor can start.
    split(@self, area: Room, @rng: Rng) : Room {
        wide, high = area.w >= 2 * MIN_WIDTH, area.h >= 2 * MIN_HEIGHT
        if !wide && !high {
            w, h = @rng.range(4, area.w - 1), @rng.range(3, area.h - 1)
            room = Room{x: area.x + @rng.range(1, area.w - w), y: area.y + @rng.range(1, area.h - h), w, h}
            for y in room.y..room.y + h {
                for x in room.x..room.x + w { @self.grid.set(x, y, false) }
            }
            @self.rooms.push(room)
            return room
        }
        one, two = area, area
        if wide && (!high || area.w > 2 * area.h) {
            one.w = @rng.range(MIN_WIDTH, area.w - MIN_WIDTH + 1)
            two.x, two.w = area.x + one.w, area.w - one.w
        } else {
            one.h = @rng.range(MIN_HEIGHT, area.h - MIN_HEIGHT + 1)
            two.y, two.h = area.y + one.h, area.h - one.h
        }
        a = @self.split(one, @rng)
        b = @self.split(two, @rng)
        for x in i_min(a.mid_x(), b.mid_x())..i_max(a.mid_x(), b.mid_x()) + 1 { @self.grid.set(x, a.mid_y(), false) }
        for y in i_min(a.mid_y(), b.mid_y())..i_max(a.mid_y(), b.mid_y()) + 1 { @self.grid.set(b.mid_x(), y, false) }
        @rng.chance(0.5) ? a : b
    }
}

/// Is there no rock on the straight line between the middles of two cells? A line that runs exactly
/// between two cells may keep to either side, but not change it. So it is the same in both directions.
sees(grid: Grid, x: i64, y: i64, to_x: i64, to_y: i64) : bool {
    dx, dy = to_x - x, to_y - y
    steps = i_max(i_abs(dx), i_abs(dy))
    for side in [0, 1] {
        clear = true
        for i in 1..steps {
            // The nearest cell; `side` decides when two are equally near.
            clear = grid.free(nearest(x * steps + dx * i, steps, side), nearest(y * steps + dy * i, steps, side))
            break if !clear
        }
        if clear { return true }
    }
    false
}

/// `a / b` rounded; a half goes down for side 0 and up for side 1.
nearest(a: i64, b: i64, side: i64) : i64 => (2 * a + b - 1 + side) / (2 * b)

// --- the game ---
```, ```super
Game = {
    rng: Rng
    dungeon: Dungeon
    items: _ = []
    rats: _ = []
    x: i64 = 0
    y: i64 = 0
    hp: i64 = FULL_HP
    gold: i64 = 0
    level: i64 = 0
    /// Cells in sight now, and all that ever were.
    seen: _ = []
    known: _ = []

    new(seed: i64) : Game {
        rng = Rng.new(seed)
        game = Game{rng, dungeon: Dungeon.dig(@rng)}
        @game.descend()
        game
    }

    over(self) : bool => self.hp <= 0 || self.level > LEVELS

    /// A new level: you start in the first room, the stairs are in the last, and all others have
    /// gold and a rat.
    descend(@self) {
        self.level += 1
        self.dungeon = Dungeon.dig(@self.rng)
        self.known = [false; WIDTH * HEIGHT]
        self.items = []
        self.rats = []
        rooms = self.dungeon.rooms
        self.x, self.y = rooms[0].mid_x(), rooms[0].mid_y()
        for room in rooms[1..len(rooms) - 1] {
            thing = @self.rng.chance(0.3) ? Thing.Potion : Thing.Gold(@self.rng.range(5, 20))
            @self.items.push(Item{x: room.x, y: room.y, thing})
            @self.rats.push(Rat{x: room.x + room.w - 1, y: room.y + room.h - 1})
        }
        exit = rooms[len(rooms) - 1]
        @self.items.push(Item{x: exit.mid_x(), y: exit.mid_y(), thing: Thing.Stairs})
        @self.look()
    }
```, ```super
    look(@self) {
        self.seen = [false; WIDTH * HEIGHT]
        for y in i_max(self.y - SIGHT, 0)..i_min(self.y + SIGHT + 1, HEIGHT) {
            for x in i_max(self.x - SIGHT, 0)..i_min(self.x + SIGHT + 1, WIDTH) {
                if sees(self.dungeon.grid, self.x, self.y, x, y) {
                    self.seen[cell(x, y)] = true
                    self.known[cell(x, y)] = true
                }
            }
        }
    }

    /// One turn: you go or hit, then the rats do.
    turn(@self, dx: i64, dy: i64) {
        x, y = self.x + dx, self.y + dy
        rat = index_at(self.rats, x, y)
        if rat >= 0 {
            self.rats[rat].hp -= 1
            if self.rats[rat].hp <= 0 { @self.rats.remove(rat) }
        } else if self.dungeon.grid.free(x, y) {
            self.x, self.y = x, y
            // On a new level the rats sleep.
            if @self.take() { return }
        }
        @self.look()
        @self.hunt()
    }

    press(@self, key: Key) {
        ensure !self.over() else { return }
        if key.kind == "left" || key.ch == "a" { return @self.turn(-1, 0) }
        if key.kind == "right" || key.ch == "d" { return @self.turn(1, 0) }
        if key.kind == "up" || key.ch == "w" { return @self.turn(0, -1) }
        if key.kind == "down" || key.ch == "s" { return @self.turn(0, 1) }
    }

    /// Take what lies here; true after going down the stairs.
    take(@self) : bool {
        here = index_at(self.items, self.x, self.y)
        ensure here >= 0 else { return false }
        when self.items[here].thing {
            Thing.Gold { coins } => self.gold += coins
            Thing.Potion => self.hp = i_min(self.hp + 5, FULL_HP)
            Thing.Stairs => {
                @self.descend()
                return true
            }
        }
        @self.items.remove(here)
        false
    }
```, ```super
    /// Every rat that has seen you goes one step on the shortest way to you, or snaps at you.
    hunt(@self) {
        for i in 0..len(self.rats) {
            rat = self.rats[i]
            // Lines of sight go both ways.
            if self.seen[cell(rat.x, rat.y)] { self.rats[i].awake = true }
            continue if !self.rats[i].awake
            next = self.dungeon.grid.astar(rat.x, rat.y, self.x, self.y, false)[1]
            x, y = next % WIDTH, next / WIDTH
            if x == self.x && y == self.y {
                if @self.rng.chance(0.5) { self.hp -= 1 }
            } else if index_at(self.rats, x, y) < 0 {
                self.rats[i].x, self.rats[i].y = x, y
            }
        }
    }

    /// The next step of a player who knows the map: hit a rat that is near, then take everything, the
    /// nearest first, and the stairs last.
    pilot(self) : _ {
        for self.rats { if i_abs(it.x - self.x) + i_abs(it.y - self.y) == 1 { return [it.x - self.x, it.y - self.y] } }
        far = self.dungeon.grid.flood(self.x, self.y)
        // The stairs are the last item of a level.
        goal = self.items[len(self.items) - 1]
        best = WIDTH * HEIGHT
        for self.items[0..len(self.items) - 1] {
            steps = far[cell(it.x, it.y)]
            if steps < best { goal, best = it, steps }
        }
        way = self.dungeon.grid.astar(self.x, self.y, goal.x, goal.y, false)
        [way[1] % WIDTH - self.x, way[1] / WIDTH - self.y]
    }

    draw(self, @view: Screen) {
        @view.clear(7, 0)
        @view.print_at(0, 0, "HP={self.hp} GOLD={self.gold} LEVEL={i_min(self.level, LEVELS)}", 15, 0, 1)
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                at = cell(x, y)
                continue if !self.known[at]
                glyph = self.dungeon.grid.free(x, y) ? "." : "#"
                @view.print_at(x, y + 1, glyph, self.seen[at] ? 15 : 8, 0, 0)
            }
        }
        for self.items { if self.known[cell(it.x, it.y)] { @view.print_at(it.x, it.y + 1, it.thing.glyph(), 14, 0, 1) } }
        for self.rats { if self.seen[cell(it.x, it.y)] { @view.print_at(it.x, it.y + 1, "r", 9, 0, 1) } }
        @view.print_at(self.x, self.y + 1, "@", 11, 0, 1)
        if self.over() { @view.print_at(WIDTH / 2 - 8, HEIGHT / 2, self.hp > 0 ? " YOU GOT OUT! " : " YOU DIED ", 15, 1, 1) }
    }
}

// --- playing ---
```, ```super
new_view() : Screen => Screen.new(WIDTH, HEIGHT + 1)

/// Let the pilot play, and print the last picture.
demo(seed: i64, turns: i64) {
    game, view = Game.new(seed), new_view()
    for 0..turns {
        break if game.over()
        way = game.pilot()
        @game.turn(way[0], way[1])
    }
    game.draw(@view)
    print(view.plain())
}

play(@term: Term, seed: i64) {
    game, view = Game.new(seed), new_view()
    while true {
        game.draw(@view)
        term.draw(@view)
        key = @term.poll()
        if key.kind == "none" {
            sleep_ms(10)
            continue
        }
        break if key.ch == "q" || key.kind == "esc" || (key.kind == "ctrl" && key.ch == "c")
        if key.ch == "r" {
            seed += 1
            game = Game.new(seed)
        }
        @game.press(key)
    }
}

+main() {
    command = Command.new("roguelike")
        .opt("demo", "", "TURNS", "0", "let a pilot play that many turns", false).as_int()
        .opt("seed", "", "N", "1", "which dungeon", false).as_int()
    options = command.parse_cli() or err { return print("{err}") }
    if options.help { return print(command.help()) }
    seed, turns = options.get_int("seed", 1), options.get_int("demo", 0)
    if turns > 0 { return demo(seed, turns) }
    term = Term.open()
    if term.raw { play(@term, seed) } else { demo(seed, 200) }
    @term.close()
}

// --- tests ---
```, ```super
/// A game in a hand-drawn map, `#` for rock, without rats and items.
game_in(rows: _, my_x: i64, my_y: i64) : Game {
    game = Game.new(1)
    game.dungeon.grid = Grid{w: WIDTH, h: HEIGHT, cells: arr_new(WIDTH * HEIGHT, 1)}
    for y in 0..len(rows) {
        for x in 0..len(rows[y]) { @game.dungeon.grid.set(x, y, rows[y][x] == "#") }
    }
    game.rats, game.items = [], []
    game.x, game.y = my_x, my_y
    @game.look()
    game
}

/// The cells in sight, drawn like the map; `?` for those that are not.
sight_of(game: Game, w: i64, h: i64) : _ {
    out = []
    for y in 0..h {
        row = ""
        for x in 0..w { row = row + (game.seen[cell(x, y)] ? (game.dungeon.grid.free(x, y) ? "." : "#") : "?") }
        @out.push(row)
    }
    out
}

test "every floor cell of a dungeon can be reached from every other" {
    for seed in 0..60 {
        rng = Rng.new(seed)
        dungeon = Dungeon.dig(@rng)
        #assert(len(dungeon.rooms) >= 6)
        // Spread from the first room until nothing changes.
        start = dungeon.rooms[0]
        reached = [false; WIDTH * HEIGHT]
        reached[cell(start.x, start.y)] = true
        todo = [cell(start.x, start.y)]
        count = 0
        while len(todo) > 0 {
            at = @todo.pop() or break
            count += 1
            for step in [1, -1, WIDTH, -WIDTH] {
                next = at + step
                if !reached[next] && dungeon.grid.free(next % WIDTH, next / WIDTH) {
                    reached[next] = true
                    @todo.push(next)
                }
            }
        }
        assert_eq(count, len(dungeon.grid.cells.keep(it == 0)))
    }
}
```, ```super
test "rock is all around, and rooms do not touch" {
    for seed in 0..50 {
        rng = Rng.new(seed)
        dungeon = Dungeon.dig(@rng)
        for x in 0..WIDTH { #assert(!dungeon.grid.free(x, 0) && !dungeon.grid.free(x, HEIGHT - 1)) }
        for y in 0..HEIGHT { #assert(!dungeon.grid.free(0, y) && !dungeon.grid.free(WIDTH - 1, y)) }
        for i in 0..len(dungeon.rooms) {
            for j in 0..i {
                a, b = dungeon.rooms[i], dungeon.rooms[j]
                #assert(a.x > b.x + b.w || b.x > a.x + a.w || a.y > b.y + b.h || b.y > a.y + a.h)
            }
        }
    }
}

test "a pillar throws a shadow" {
    rows = [
        "#########",
        "#.......#",
        "#.......#",
        "#..#....#",
        "#.......#",
        "#.......#",
        "#########",
    ]
    // The line to (5, 2) passes exactly between two cells, the one to (6, 2) through the pillar.
    // The corners lie behind the walls beside them.
    assert_eq(sight_of(game_in(rows, 1, 3), 9, 7), [
        "?#######?",
        "#.......#",
        "#.....???",
        "#..#?????",
        "#.....???",
        "#.......#",
        "?#######?",
    ])
}
```, ```super
test "a door shows only a part of the next room" {
    rows = [
        "#########",
        "#...#...#",
        "#.......#",
        "#...#...#",
        "#########",
    ]
    assert_eq(sight_of(game_in(rows, 1, 2), 9, 5), [
        "#####????",
        "#...#??.#",
        "#.......#",
        "#...#??.#",
        "#####????",
    ])
}

test "who sees is seen" {
    rng = Rng.new(5)
    grid = Dungeon.dig(@rng).grid
    both = 0
    for 0..5000 {
        x, y, to_x, to_y = @rng.range(0, WIDTH), @rng.range(0, HEIGHT), @rng.range(0, WIDTH), @rng.range(0, HEIGHT)
        continue if !grid.free(x, y) || !grid.free(to_x, to_y)
        assert_eq(sees(grid, x, y, to_x, to_y), sees(grid, to_x, to_y, x, y))
        if sees(grid, x, y, to_x, to_y) { both += 1 }
    }
    #assert(both > 50)
}
```, ```super
test "a rat sleeps until it sees you, then comes the shortest way" {
    rows = [
        "###########",
        "#.........#",
        "#.#######.#",
        "#.#.....#.#",
        "#...###...#",
        "###########",
    ]
    game = game_in(rows, 1, 1)
    @game.rats.push(Rat{x: 5, y: 3})
    @game.hunt()
    assert_eq(game.rats[0], Rat{x: 5, y: 3})
    game.rats[0].awake = true
    way = game.dungeon.grid.flood(1, 1)
    while way[cell(game.rats[0].x, game.rats[0].y)] > 1 {
        before = way[cell(game.rats[0].x, game.rats[0].y)]
        @game.hunt()
        assert_eq(way[cell(game.rats[0].x, game.rats[0].y)], before - 1)
    }
    assert_eq(game.hp, FULL_HP)
    for 0..200 { @game.hunt() }
    #assert(game.hp < -50 && game.hp > FULL_HP - 200)
}

test "a rat in sight wakes up, two blows kill it, and two rats never share a cell" {
    game = game_in(["########", "#......#", "########"], 1, 1)
    game.rats = [Rat{x: 3, y: 1}, Rat{x: 4, y: 1}]
    @game.look()
    @game.hunt()
    assert_eq(game.rats.map(it.x), [2, 3])
    @game.turn(1, 0)
    assert_eq(game.x, 1)
    assert_eq(game.rats.map(it.hp), [1, 2])
    @game.turn(1, 0)
    assert_eq(game.rats.map(it.x), [2])
    assert_eq(game.rats[0].hp, 2)
}

test "gold, a potion and the stairs do what they say" {
    game = game_in(["########", "#......#", "########"], 1, 1)
    game.hp = 4
    game.items = [Item{x: 2, y: 1, thing: Thing.Gold(9)}, Item{x: 3, y: 1, thing: Thing.Potion}, Item{x: 4, y: 1, thing: Thing.Stairs}]
    @game.turn(0, 1)
    assert_eq("{game.x} {game.y}", "1 1")
    @game.turn(1, 0)
    @game.turn(1, 0)
    assert_eq("{game.gold} {game.hp} {len(game.items)}", "9 9 1")
    @game.turn(1, 0)
    assert_eq(game.level, 2)
    #assert(len(game.items) > 1)
}
```, ```super
test "arrows and letters move, other keys do not, and a game that is over stands still" {
    game = game_in(["#####", "#...#", "#...#", "#...#", "#####"], 2, 2)
    places = []
    for ["right", "down", "left", "up"] {
        @game.press(Key{kind: it, ch: ""})
        @places.push("{game.x}{game.y}")
    }
    for ["d", "s", "a", "w", "x"] {
        @game.press(Key{kind: "char", ch: it})
        @places.push("{game.x}{game.y}")
    }
    assert_eq(places, ["32", "33", "23", "22", "32", "33", "23", "22", "22"])
    game.hp = 0
    @game.press(Key{kind: "right", ch: ""})
    assert_eq(game.x, 2)
}

test "a pilot plays the same game twice, and gets out" {
    out = 0
    for seed in 1..4 {
        ends = []
        for 0..2 {
            game = Game.new(seed)
            for 0..2000 {
                break if game.over()
                way = game.pilot()
                @game.turn(way[0], way[1])
            }
            #assert(game.over())
            @ends.push("{game.hp} {game.gold} {game.level} {game.x} {game.y}")
            if game.hp > 0 { out += 1 }
        }
        assert_eq(ends[0], ends[1])
    }
    assert_eq(out, 6)
}
```,))

=== 36.3 Walkthrough

#prose[*Cutting the rock (BSP).* `split` cuts an area in two, calls itself for both halves, and stops when a part is too small to cut. Then it digs a room somewhere inside. On the way back it joins the two halves with a corridor from a room of one to a room of the other. So after every cut the two sides are joined, and in the end every room is reachable. A room leaves at least one cell of rock at the edge of its part, so two rooms never touch.]

#prose[*Lines of sight.* `sees` walks along the straight line between two cells and asks whether each cell on it is free. Sometimes the line runs exactly between two cells; then it may keep to one side, but not change it. The point of this rule is that it is the same from both ends: a rat sees you exactly when you see it. `hunt` relies on that, and looks up `self.seen` instead of drawing the line again from every rat.]

#prose[*What you know and what you see.* `known` are the cells that you have ever seen; they stay on the map in gray. `seen` are those in sight now, and only there do you see rats.]

#prose[*Rats.* `astar(…)[1]` is the next cell on the shortest way. If you stand there, the rat snaps at you, and half the time it bites; if another rat does, it waits.]

#prose[*The pilot.* `flood` counts the steps from you to every cell, so the nearest item is one comparison each. The pilot knows the whole map, which you do not. It takes everything, hits what is next to it, and leaves the stairs for last.]

#prose[*What the tests compare with.* Sixty dungeons are flooded by a search written in the test itself, and it has to reach every floor cell. The shadow of a pillar and the view through a door are drawn by hand. A rat that hunts must come exactly one step closer each turn, as `flood` counts them.]

=== 36.4 Running it

#recipe[#listing(lang: "bash", (```bash
super run examples/04_roguelike_dungeon/                         # arrows or wasd, r restarts, q quits
super run examples/04_roguelike_dungeon/ -- --seed 7             # another dungeon
super run examples/04_roguelike_dungeon/ -- --demo 200           # 200 turns of the pilot
super test examples/04_roguelike_dungeon/
```,))]

#prose[After 200 turns in dungeon 1:]

#terminal((```text
HP=11 GOLD=43 LEVEL=1
           ######                     ##########
           #....#                     #........#
           #....# ##################  #........#
           #....###........##......#  #........#  ######
           #...............##......#  #........####........#
           #....###........##......#  #....................#
           #....# #................#  #....................#
           #....# #........#######.#  #........####........#
           ###### #........#     #.#  #........#   ####.####
                  #........#     #.#  ######.###        #
                  ##########     #.#       #.#
                               ###.##  #####.####
         ################      #....#  #........#
         #.......##.....#      #....#  #........#
         #.......##.....########....####........#
         #...................................@........>
         #.......##.....########....####........###
         ##########.....#      #....#  #........#
                  #######      #....#  ##########
                               ######
```,))

#listing-gap()
#terminal((```text
Finished  main.sr: 8497 assertion(s) passed
Finished  super test: 8497 passed, 0 file(s) failed
```,))

#prose[There are 10 test blocks. Most of the assertions ask about the rock around the map and about pairs of rooms.]

=== 36.5 Make it yours

+ *Another monster.* Give `Rat` a `kind` that is a sum type: a bat that moves at random, a snake that never leaves its room.
+ *Doors.* Put one where a corridor enters a room. A closed door blocks the sight but not the way.
+ *A torch that burns down.* Make `SIGHT` a field of `Game` that shrinks, and let an item fill it up.

=== 36.6 Pitfalls

- `grid.set(x, y, false)` \*frees\* a cell: the flag says "blocked". A new dungeon starts with all cells at 1.
- `astar` answers an empty list when there is no way. Here every cell is reachable, and the tests say so; in another map, ask before you take `[1]`.
- A `for` inside a `for` hides the outer `it`. Name the variable, as in `for y in …`, when you need both.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 37. Project 5 — Tower Defense at 50 000 Creeps

#prose[Fifty thousand creeps walk a winding road in five waves. Towers beside it shoot shells at whoever has come farthest, a kill earns gold, and gold buys the next tower. The question is how a tower finds its target without looking at fifty thousand creeps.]

=== 37.1 Architecture

- *`Road`* is a list of points, a tenth of a unit apart. A creep has only come some way along it; where that is, is a lookup.
- *`Game`* holds the creeps as \*columns\*: one array of ways, one of speeds, one of hit points. A tick runs through plain numbers, and creep 17 is index 17 in each.
- *`CreepGrid`* sorts the creeps into square cells, anew in every tick.
- *`Tower`* and *`Shell`* are few, so they are ordinary structs in lists.
- *`step`* is one tick: creeps march, shells fly, towers fire, gold is spent.

=== 37.2 The complete source

#listing(lang: "super", (```super
// Tower defense with 50,000 creeps: they walk one road in waves, and towers shell them from its sides.
//
// Run:   super run examples/05_tower_defense/ -- --creeps 5000
// Build: super build --release examples/05_tower_defense/     (all 50,000 take the VM most of a minute)
// Test:  super test examples/05_tower_defense/
//
// There is no chance in it: a game always ends the same.

use std.cli.cmd
use std.math.{core, noise, rand}

CELL = 4.0
COLS = 32
/// Road points per unit of way.
FINE = 10
WAVES = 5
/// Ticks from one wave to the next, and until all of a wave have entered.
WAVE_GAP = 100.0
WAVE_LENGTH = 60.0
TOWER_RANGE = 10.0
/// The first tower costs this, and each further one that much more.
TOWER_COST = 100
COST_RISE = 5
RELOAD = 8
SHELL_SPEED = 4.0
SHELL_DAMAGE = 2
BLAST = 2.5

CORNERS = [[0.0, 12.0], [112.0, 12.0], [112.0, 44.0], [16.0, 44.0], [16.0, 76.0], [112.0, 76.0], [112.0, 108.0], [0.0, 108.0]]

/// The road as points `1 / FINE` apart: a creep's place is a lookup by the way it has come.
Road = {
    xs: _ = []
    ys: _ = []

    pave() : Road {
        road = Road{}
        for leg in 1..len(CORNERS) {
            a, b = CORNERS[leg - 1], CORNERS[leg]
            steps = (hypot(b[0] - a[0], b[1] - a[1]) * FINE).to_int()
            for 0..steps {
                part = it / (steps * 1.0)
                @road.xs.push(m_lerp(a[0], b[0], part))
                @road.ys.push(m_lerp(a[1], b[1], part))
            }
        }
        road
    }

    length(self) : f64 => len(self.xs) / (FINE * 1.0)
}
```, ```super
/// Creeps by the square cell they are in. `members[first[c]..first[c + 1]]` are those of cell `c`.
CreepGrid = {
    first: _ = []
    members: _ = []

    cell(x: f64, y: f64) : i64 {
        i_clamp((y / CELL).to_int(), 0, COLS - 1) * COLS + i_clamp((x / CELL).to_int(), 0, COLS - 1)
    }

    /// Two passes over `ids`: count what each cell gets, then put every creep in its place.
    build(ids: _, xs: _, ys: _) : CreepGrid {
        first = [0; COLS * COLS + 1]
        for ids { first[CreepGrid.cell(xs[it], ys[it]) + 1] += 1 }
        for 1..len(first) { first[it] += first[it - 1] }
        next = first
        members = arr_new(len(ids), 0)
        for id in ids {
            cell = CreepGrid.cell(xs[id], ys[id])
            members[next[cell]] = id
            next[cell] += 1
        }
        CreepGrid.{first, members}
    }
}

Tower = {
    x: f64
    y: f64
    ready_at: i64 = 0
}

Shell = {
    x: f64
    y: f64
    target: i64
}
```, ```super
/// The creeps are columns, so a tick runs over plain numbers. `way` is how far a creep has come; it is
/// negative while the creep waits for its wave. `hp` is 0 once it is dead or through.
Game = {
    road: Road
    way: _ = []
    speed: _ = []
    side: _ = []
    hp: _ = []
    x: _ = []
    y: _ = []
    walking: _ = []
    grid: CreepGrid = CreepGrid{}
    towers: _ = []
    shells: _ = []
    tick: i64 = 0
    gold: i64 = 600
    killed: i64 = 0
    leaked: i64 = 0

    new(creeps: i64) : Game {
        game = Game{road: Road.pave()}
        per_wave = i_max((creeps + WAVES - 1) / WAVES, 1)
        for i in 0..creeps {
            wave = i / per_wave
            wait = wave * WAVE_GAP + (i % per_wave) * WAVE_LENGTH / per_wave
            @game.add(-wait, 1.4 + 0.2 * value1(i / 40.0, 1), 3.0 * nz_unit2(i, 0, 2) - 1.5, 1 + 3 * wave * wave)
        }
        game
    }

    add(@self, way: f64, speed: f64, side: f64, hp: i64) {
        @self.way.push(way)
        @self.speed.push(speed)
        @self.side.push(side)
        @self.hp.push(hp)
        @self.x.push(0.0)
        @self.y.push(0.0)
    }
```, ```super
    /// Every living creep goes on; one at the end of the road is through.
    march(@self) {
        end = self.road.length()
        @self.walking.clear()
        for i in 0..len(self.hp) {
            continue if self.hp[i] <= 0
            self.way[i] += self.speed[i]
            way = self.way[i]
            if way >= end {
                self.hp[i] = 0
                self.leaked += 1
            }
            if way >= 0.0 && way < end {
                at = (way * FINE).to_int()
                self.x[i] = self.road.xs[at] + self.side[i]
                self.y[i] = self.road.ys[at] + self.side[i]
                @self.walking.push(i)
            }
        }
        self.grid = CreepGrid.build(self.walking, self.x, self.y)
    }

    /// The living creeps at most `reach` away, from the cells that the circle touches.
    near(self, x: f64, y: f64, reach: f64) : _ {
        found = []
        left, right = CreepGrid.cell(x - reach, y) % COLS, CreepGrid.cell(x + reach, y) % COLS
        for row in CreepGrid.cell(0.0, y - reach) / COLS..CreepGrid.cell(0.0, y + reach) / COLS + 1 {
            for at in self.grid.first[row * COLS + left]..self.grid.first[row * COLS + right + 1] {
                id = self.grid.members[at]
                dx, dy = self.x[id] - x, self.y[id] - y
                if self.hp[id] > 0 && dx * dx + dy * dy <= reach * reach { @found.push(id) }
            }
        }
        found
    }

    /// The creep in range that is closest to the end of the road, or -1.
    target(self, tower: Tower) : i64 {
        best = -1
        for self.near(tower.x, tower.y, TOWER_RANGE) {
            if best < 0 || self.way[it] > self.way[best] { best = it }
        }
        best
    }
```, ```super
    fire(@self) {
        for i in 0..len(self.towers) {
            tower = self.towers[i]
            continue if tower.ready_at > self.tick
            target = self.target(tower)
            continue if target < 0
            @self.shells.push(Shell{x: tower.x, y: tower.y, target})
            self.towers[i].ready_at = self.tick + RELOAD
        }
    }

    /// Shells follow their target, or fly to where it fell, and burst there.
    fly(@self) {
        flying = []
        for shell in self.shells {
            dx, dy = self.x[shell.target] - shell.x, self.y[shell.target] - shell.y
            left = hypot(dx, dy)
            if left <= SHELL_SPEED {
                @self.burst(shell.x + dx, shell.y + dy)
            } else {
                @flying.push(Shell{x: shell.x + dx / left * SHELL_SPEED, y: shell.y + dy / left * SHELL_SPEED, target: shell.target})
            }
        }
        self.shells = flying
    }

    burst(@self, x: f64, y: f64) {
        for self.near(x, y, BLAST) {
            self.hp[it] -= SHELL_DAMAGE
            if self.hp[it] <= 0 {
                self.killed += 1
                self.gold += 1
            }
        }
    }

    /// All gold goes into towers: spread along the road, 6 units from its middle, on alternating sides.
    build(@self) {
        while true {
            n = len(self.towers)
            cost = TOWER_COST + COST_RISE * n
            break if self.gold < cost
            at = (n * 37 + 20) * FINE % len(self.road.xs)
            side = n % 2 == 0 ? 6.0 : -6.0
            @self.towers.push(Tower{x: self.road.xs[at] + side, y: self.road.ys[at] + side})
            self.gold -= cost
        }
    }
```, ```super
    step(@self) {
        self.tick += 1
        @self.march()
        @self.fly()
        @self.fire()
        @self.build()
    }

    over(self) : bool => self.killed + self.leaked == len(self.hp)
}

report(game: Game) {
    print("tick {game.tick}: {len(game.walking)} on the road, {game.killed} killed, {game.leaked} through, {len(game.towers)} towers")
}

+main() {
    command = Command.new("tower_defense").opt("creeps", "", "N", "50000", "how many creeps come", false).as_int()
    options = command.parse_cli() or err { return print("{err}") }
    if options.help { return print(command.help()) }
    game = Game.new(options.get_int("creeps", 50000))
    while !game.over() {
        if game.tick % 100 == 0 { report(game) }
        @game.step()
    }
    report(game)
}

// --- tests ---

/// `count` creeps strewn over the map; every fifth is dead.
strewn(count: i64) : Game {
    rng = Rng.new(5)
    game = Game{road: Road{}}
    for 0..count {
        @game.add(@rng.float_range(0.0, 500.0), 1.0, 0.0, it % 5 == 0 ? 0 : 1)
        game.x[it] = @rng.float_range(0.0, 127.9)
        game.y[it] = @rng.float_range(0.0, 127.9)
    }
    game.grid = CreepGrid.build((0..count).map(it), game.x, game.y)
    game
}
```, ```super
test "the road visits every corner and never jumps" {
    road = Road.pave()
    // 112 + 32 + 96 + 32 + 96 + 32 + 112 units.
    assert_eq(road.length(), 512.0)
    for 1..len(road.xs) {
        #assert(hypot(road.xs[it] - road.xs[it - 1], road.ys[it] - road.ys[it - 1]) <= 0.1001)
    }
    for corner in CORNERS[0..7] {
        met = (0..len(road.xs)).keep(road.xs[it] == corner[0] && road.ys[it] == corner[1])
        assert_eq(len(met), 1)
    }
}

test "the grid finds what measuring to every creep finds" {
    game = strewn(3000)
    rng = Rng.new(6)
    met = 0
    for 0..200 {
        x, y, reach = @rng.float_range(-5.0, 135.0), @rng.float_range(-5.0, 135.0), @rng.float_range(0.0, 20.0)
        found = game.near(x, y, reach)
        @found.sort()
        all = (0..3000).keep(it % 5 != 0 && hypot(game.x[it] - x, game.y[it] - y) <= reach)
        assert_eq(found, all)
        met += len(all)
    }
    #assert(met > 1000)
}

test "a tower takes the creep in range that has come the farthest" {
    game = strewn(3000)
    for cx in 0..8 {
        tower = Tower{x: cx * 16.0, y: 64.0}
        best = -1
        for 0..3000 {
            near = hypot(game.x[it] - tower.x, game.y[it] - tower.y) <= TOWER_RANGE
            if near && game.hp[it] > 0 && (best < 0 || game.way[it] > game.way[best]) { best = it }
        }
        assert_eq(game.target(tower), best)
    }
    assert_eq(game.target(Tower{x: 1000.0, y: 1000.0}), -1)
}
```, ```super
test "creeps wait for their turn, walk, and are through at the end" {
    game = Game{road: Road.pave()}
    @game.add(-1.0, 1.0, 0.5, 1)
    @game.add(510.5, 1.0, 0.0, 1)
    @game.march()
    assert_eq(game.walking, [0, 1])
    assert_eq([game.x[0], game.y[0]], [0.5, 12.5])
    @game.march()
    assert_eq(game.walking, [0])
    assert_eq([game.x[0], game.y[0]], [1.5, 12.5])
    assert_eq([game.leaked, game.killed], [1, 0])
}

test "a shell flies to its target and hurts all around it once" {
    game = Game{road: Road.pave(), gold: 0}
    // Two stand together and one apart; the first has more hp than one shell takes.
    @game.add(100.0, 0.0, 0.0, 3)
    @game.add(101.0, 0.0, 0.0, 2)
    @game.add(110.0, 0.0, 0.0, 2)
    @game.march()
    @game.shells.push(Shell{x: 100.0, y: 22.0, target: 0})
    // 10 units at 4 a tick: it bursts in the third.
    @game.fly()
    @game.fly()
    assert_eq(game.hp, [3, 2, 2])
    @game.fly()
    assert_eq(game.hp, [1, 0, 2])
    assert_eq(len(game.shells), 0)
    assert_eq([game.killed, game.gold], [1, 1])
}

test "a tower needs time to reload" {
    game = Game{road: Road.pave()}
    @game.add(100.0, 0.0, 0.0, 1000)
    @game.towers.push(Tower{x: 100.0, y: 18.0})
    @game.march()
    for 0..17 {
        game.tick += 1
        @game.fire()
    }
    // In ticks 1, 9 and 17.
    assert_eq(len(game.shells), 3)
}
```, ```super
test "gold buys towers until the next one costs too much" {
    game = Game{road: Road.pave(), gold: 330}
    @game.build()
    // 100 + 105 + 110.
    assert_eq([len(game.towers), game.gold], [3, 15])
    for tower in game.towers {
        nearest = (0..len(game.road.xs)).map(hypot(game.road.xs[it] - tower.x, game.road.ys[it] - tower.y)).min()
        // Beside the road, with the road in range.
        #assert(nearest >= 5.0 && nearest < TOWER_RANGE)
    }
}

test "no creep is lost, and a game always ends the same" {
    ends = []
    for 0..2 {
        game = Game.new(2000)
        while !game.over() {
            @game.step()
            alive = game.hp.keep(it > 0)
            assert_eq(len(alive) + game.killed + game.leaked, 2000)
        }
        @ends.push([game.tick, game.killed, game.leaked, game.gold, len(game.towers)])
    }
    assert_eq(ends[0], ends[1])
    #assert(ends[0][1] > 0)
}
```,))

=== 37.3 Walkthrough

#prose[*Two passes build the grid.* `CreepGrid.build` first counts how many creeps each cell gets. Running sums turn the counts into the place where each cell starts, and the second pass puts every creep there. The result is two flat arrays, `first` and `members`, instead of a thousand small lists, and it costs two short loops over the creeps.]

#prose[*Asking the grid.* `near(x, y, reach)` looks only into the cells that the circle can touch, and then measures the real distance. The cells of one row lie side by side in `members`, so each row is one loop. Towers ask with their range and shells with the radius of their blast.]

#prose[*Whom to shoot.* `target` takes the creep in range that has come the farthest, as it is the first to get through. The shell remembers its index and follows it. If the creep dies on the way, its last place is still in `x` and `y`, and the shell bursts there.]

#prose[*No chance at all.* The speeds come from `value1` and the places across the road from `nz_unit2`: noise functions that answer the same number for the same input. So a game is a function of the number of creeps.]

#prose[*What the tests compare with.* The grid has to find exactly what measuring the distance to every one of 3000 creeps finds, for 200 random circles, some of them beyond the edge of the map. The target of a tower is checked the same way. And in every tick of a whole game, the living, the killed and those who got through add up to all.]

=== 37.4 Running it

#recipe[#listing(lang: "bash", (```bash
super run examples/05_tower_defense/ -- --creeps 5000
super build --release examples/05_tower_defense/
examples/05_tower_defense/target/release/05_tower_defense
super test examples/05_tower_defense/
```,))]

#prose[All 50 000:]

#recipe[#terminal((```text
tick 0: 0 on the road, 0 killed, 0 through, 0 towers
tick 100: 9225 on the road, 9160 killed, 0 through, 45 towers
tick 200: 9588 on the road, 21087 killed, 0 through, 75 towers
tick 300: 18769 on the road, 29303 killed, 0 through, 91 towers
tick 400: 14127 on the road, 35950 killed, 0 through, 102 towers
tick 500: 8125 on the road, 41963 killed, 0 through, 112 towers
tick 600: 2587 on the road, 47254 killed, 216 through, 120 towers
tick 691: 0 on the road, 48290 killed, 1710 through, 121 towers
```,))]

#prose[As a release build this took 0.09 seconds in a quiet moment of the same computer and 0.23 in a busy one; the VM needed about 50 seconds for the same output. Loops over numbers are what native code is for.]

#recipe[#terminal((```text
Finished  main.sr: 6715 assertion(s) passed
Finished  super test: 6715 passed, 0 file(s) failed
```,))]

#prose[There are 8 test blocks.]

=== 37.5 Make it yours

+ *Another kind of tower.* One that hits everything near it at once, with `near` and no shell; one that slows creeps down for a while.
+ *Better places.* The towers go wherever the formula in `build` puts them. Let them go where the most creeps got through.
+ *Watch it.* Draw the road, the creeps per cell and the towers into a `Screen` of `std.tui`, as in chapter 36.

=== 37.6 Pitfalls

- The grid is a picture of one moment. `march` moves the creeps and builds it again, and everything after that in the tick may use it.
- `near` must skip the dead: they stay in the grid until the next tick. Without `hp > 0`, one kill would pay twice.
- Columns are more to write than a list of structs, and they pay off only when there are many. The towers and shells of this game are structs for that reason.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 38. Project 6 — The Physics Sandbox

#prose[Discs fall into a box, bounce off its walls and off each other, start to spin where they rub, and come to rest in a pile. A program like this has four parts: move the discs, find the pairs that could touch, resolve the contacts, and draw a picture. Each part here is the real method in its shortest form.]

=== 38.1 Architecture

- *`Disc`* has a place, a speed, a spin, a radius and a mass. Its methods move it, bounce it off the walls and compute its energy.
- *`collide`* resolves the contact of two discs with one impulse: a push along the line between the centres, and friction along the rim.
- *`Quadtree`* holds each disc in the smallest square that is as wide as the disc, and finds the discs near another one.
- *`integrate`* splits the discs among tasks and joins the shares in order.
- *`World.step`* puts these together, and `World.draw` turns the discs into text.

=== 38.2 The complete source

#listing(lang: "super", (```super
// Rigid discs in a box: impulses with bounce and friction, a quadtree, parallel integration
//
// Run:  super run examples/06_physics_sandbox/src/main.sr
// Test: super test examples/06_physics_sandbox/

use std.math.core
use std.math.rand

+Disc = {
    x: f64
    y: f64
    vx: f64 = 0.0
    vy: f64 = 0.0
    spin: f64 = 0.0
    r: f64 = 1.0
    mass: f64 = 1.0

    /// How hard a solid disc is to turn.
    inertia(self) : f64 => self.mass * self.r * self.r / 2.0

    energy(self) : f64 => (self.mass * (self.vx * self.vx + self.vy * self.vy) + self.inertia() * self.spin * self.spin) / 2.0

    overlaps(self, other: Disc) : bool {
        dx, dy, reach = other.x - self.x, other.y - self.y, self.r + other.r
        dx * dx + dy * dy < reach * reach
    }

    // The speed first, then the place with the new speed: this order keeps orbits and piles stable.
    move(@self, gravity: f64, dt: f64) {
        self.vy -= gravity * dt
        self.x += self.vx * dt
        self.y += self.vy * dt
    }

    /// Bounce off the walls of a box that starts at the origin.
    contain(@self, w: f64, h: f64, bounce: f64) {
        if self.x < self.r { self.x, self.vx = self.r, abs(self.vx) * bounce }
        if self.x > w - self.r { self.x, self.vx = w - self.r, -abs(self.vx) * bounce }
        if self.y < self.r { self.y, self.vy = self.r, abs(self.vy) * bounce }
        if self.y > h - self.r { self.y, self.vy = h - self.r, -abs(self.vy) * bounce }
    }
}

/// Resolve the contact of two discs. False when they do not touch.
+collide(@a: Disc, @b: Disc, bounce: f64, friction: f64) : bool {
    ensure a.overlaps(b) else { return false }
    dx, dy = b.x - a.x, b.y - a.y
    dist = sqrt(dx * dx + dy * dy)
    // The normal points from `a` to `b`. Discs on one spot are pushed apart sideways.
    nx, ny = 1.0, 0.0
    if dist > 0.0 { nx, ny = dx / dist, dy / dist }
```, ```super
    // Push them apart, the lighter one further: their centre of mass stays where it is.
    ia, ib = 1.0 / a.mass, 1.0 / b.mass
    push = (a.r + b.r - dist) / (ia + ib)
    a.x, a.y = a.x - nx * push * ia, a.y - ny * push * ia
    b.x, b.y = b.x + nx * push * ib, b.y + ny * push * ib

    // Speed of `b` seen from `a` at the point of contact, along the normal and along the rim.
    vx, vy = b.vx - a.vx, b.vy - a.vy
    closing = vx * nx + vy * ny
    if closing >= 0.0 { return true }
    sliding = vy * nx - vx * ny - a.spin * a.r - b.spin * b.r

    hit = -(1.0 + bounce) * closing / (ia + ib)
    // Friction stops the sliding if it can, and is never stronger than its share of the hit.
    stop = -sliding / (ia + ib + a.r * a.r / a.inertia() + b.r * b.r / b.inertia())
    rub = clamp(stop, -friction * hit, friction * hit)

    // The same impulse on both, in opposite directions.
    jx, jy = hit * nx - rub * ny, hit * ny + rub * nx
    a.vx, a.vy = a.vx - jx * ia, a.vy - jy * ia
    b.vx, b.vy = b.vx + jx * ib, b.vy + jy * ib
    a.spin -= rub * a.r / a.inertia()
    b.spin -= rub * b.r / b.inertia()
    true
}

Node = {
    x: f64
    y: f64
    half: f64
    kids: i64 = -1
    items: _ = []

    /// The quarter around the centre of `d`, or -1 when `d` is wider than that or outside.
    quarter(self, d: Disc) : i64 {
        ensure abs(d.x - self.x) <= self.half && abs(d.y - self.y) <= self.half && d.r * 2.0 <= self.half else { return -1 }
        (d.x > self.x ? 1 : 0) + (d.y > self.y ? 2 : 0)
    }

    /// Discs may stick out of their square, by up to half its width.
    near(self, d: Disc) : bool => abs(d.x - self.x) <= 2.0 * self.half + d.r && abs(d.y - self.y) <= 2.0 * self.half + d.r
}

/// Every disc lives in the smallest square around its centre that is as wide as the disc.
/// Discs outside the area stay in the root, which every search visits.
+Quadtree = {
    nodes: _ = []

    new(size: f64) : Quadtree => Quadtree{nodes: [Node{x: size / 2.0, y: size / 2.0, half: size / 2.0}]}
```, ```super
    insert(@self, id: i64, d: Disc) {
        at = 0
        loop {
            quarter = self.nodes[at].quarter(d)
            break if quarter < 0
            if self.nodes[at].kids < 0 { @self.split(at) }
            at = self.nodes[at].kids + quarter
        }
        @self.nodes[at].items.push(id)
    }

    -split(@self, at: i64) {
        node = self.nodes[at]
        self.nodes[at].kids = len(self.nodes)
        h = node.half / 2.0
        for 0..4 {
            @self.nodes.push(Node{x: node.x + (it % 2 == 0 ? -h : h), y: node.y + (it < 2 ? -h : h), half: h})
        }
    }

    /// Add to `found` the discs below node `at` that could touch `d`.
    query(self, at: i64, d: Disc, @found: _) {
        node = self.nodes[at]
        for node.items { @found.push(it) }
        if node.kids < 0 { return }
        for kid in node.kids..(node.kids + 4) {
            if self.nodes[kid].near(d) { self.query(kid, d, @found) }
        }
    }
}

/// Pairs `[i, j]` with `i < j` that could touch, each once: a disc asks for those before it.
+broad_phase(discs: _, size: f64) : _ {
    tree = Quadtree.new(size)
    pairs = []
    for j in 0..len(discs) {
        found = []
        tree.query(0, discs[j], @found)
        @found.sort()
        for i in found { @pairs.push([i, j]) }
        @tree.insert(j, discs[j])
    }
    pairs
}
```, ```super
/// Move every disc by `dt`. Each task works on its own share, and the shares are joined in order,
/// so the number of tasks does not show in the result.
+integrate(discs: _, gravity: f64, dt: f64, tasks: i64) : _ {
    share = (len(discs) + tasks - 1) / tasks
    moving = (0..tasks).map(spawn moved(discs.skip(it * share).take(share), gravity, dt))
    out = []
    for moving { @out.extend(await it) }
    out
}

moved(discs: _, gravity: f64, dt: f64) : _ {
    for @discs { @it.move(gravity, dt) }
    discs
}

+World = {
    discs: _ = []
    w: f64 = 32.0
    h: f64 = 16.0
    gravity: f64 = 9.81
    bounce: f64 = 0.6
    friction: f64 = 0.4

    /// Advance by `dt` and count the contacts.
    step(@self, dt: f64) : i64 {
        self.discs = integrate(self.discs, self.gravity, dt, 4)
        hits = 0
        for pair in broad_phase(self.discs, max(self.w, self.h)) {
            a, b = self.discs[pair[0]], self.discs[pair[1]]
            if collide(@a, @b, self.bounce, self.friction) {
                self.discs[pair[0]], self.discs[pair[1]] = a, b
                hits += 1
            }
        }
        for @self.discs { @it.contain(self.w, self.h, self.bounce) }
        hits
    }

    energy(self) : f64 => self.discs.map(it.energy() + it.mass * self.gravity * it.y).sum()
```, ```super
    /// Two characters per metre across and one per metre up, since a character is twice as high as wide.
    draw(self) : str {
        out = ""
        for row in 0..self.h.to_int() {
            for col in 0..(self.w * 2.0).to_int() {
                dot = Disc{x: (col + 0.5) / 2.0, y: self.h - row - 0.5, r: 0.0}
                out += self.discs.any(it.overlaps(dot)) ? "o" : "."
            }
            out += "\n"
        }
        out
    }
}

scatter(n: i64, seed: i64) : World {
    rng = Rng.new(seed)
    world = World{}
    for 0..n {
        r = 0.6 + @rng.float() * 0.9
        @world.discs.push(Disc{
            x: 2.0 + @rng.float() * 28.0, y: 2.0 + @rng.float() * 12.0
            vx: @rng.float() * 8.0 - 4.0, vy: @rng.float() * 8.0 - 4.0
            r, mass: r * r
        })
    }
    world
}

+main() {
    world = scatter(14, 7)
    contacts = 0
    for frame in 0..3 {
        print("t = {frame} s, energy {world.energy().round()}, {contacts} contacts so far")
        print(world.draw())
        for 0..120 { contacts += @world.step(1.0 / 120.0) }
    }
}

/// Pairs that touch, found by looking at every pair.
touching(discs: _) : _ {
    pairs = []
    for j in 0..len(discs) {
        for i in 0..j {
            if discs[i].overlaps(discs[j]) { @pairs.push([i, j]) }
        }
    }
    pairs
}
```, ```super
test "a head-on hit gives the speeds of the textbook" {
    for bounce in [0.0, 0.5, 1.0] {
        a, b = Disc{x: 0.0, y: 0.0, vx: 3.0, mass: 1.0}, Disc{x: 1.9, y: 0.0, vx: -1.0, mass: 2.0}
        #assert(collide(@a, @b, bounce, 0.4))
        // Momentum is 1 * 3 + 2 * -1 = 1, and they part with `bounce` times the speed they met with, 4.
        #assert(m_close(a.vx, (1.0 - 2.0 * bounce * 4.0) / 3.0))
        #assert(m_close(b.vx - a.vx, bounce * 4.0))
        #assert(a.spin == 0.0 && b.spin == 0.0)
    }
}

test "glancing hits keep both momenta and never add energy" {
    rng = Rng.new(3)
    for 0..200 {
        a = Disc{x: 5.0, y: 5.0, vx: @rng.float() * 6.0, vy: @rng.float(), spin: @rng.float() * 9.0 - 4.5, r: 1.5, mass: 2.0}
        b = Disc{x: 6.0 + @rng.float(), y: 4.0 + @rng.float() * 2.0, vx: @rng.float() * -6.0, spin: @rng.float() * 9.0}
        was_a, was_b = a, b
        #assert(collide(@a, @b, 0.7, 0.5))
        #assert(m_close(a.mass * a.vx + b.mass * b.vx, a.mass * was_a.vx + b.mass * was_b.vx))
        #assert(m_close(a.mass * a.vy + b.mass * b.vy, a.mass * was_a.vy + b.mass * was_b.vy))
        #assert(m_close(a.mass * a.x + b.mass * b.x, a.mass * was_a.x + b.mass * was_b.x))
        turn = |d, v| { d.mass * (d.x * v.vy - d.y * v.vx) + d.inertia() * v.spin }
        #assert(m_close(turn(a, a) + turn(b, b), turn(a, was_a) + turn(b, was_b)))
        #assert(a.energy() + b.energy() <= was_a.energy() + was_b.energy() + 0.000000001)
    }
}

test "the quadtree misses no pair and spares most of them" {
    for seed in 0..20 {
        discs = scatter(60, seed).discs
        // Two far outside, one on the middle lines, one twice on the same spot.
        @discs.extend([Disc{x: -5.0, y: 40.0}, Disc{x: -5.5, y: 40.0}, Disc{x: 16.0, y: 16.0}, discs[0]])
        found = broad_phase(discs, 32.0)
        assert_eq(found.keep(discs[it[0]].overlaps(discs[it[1]])), touching(discs))
        #assert(len(found) < 64 * 63 / 2 / 5)
    }
}

test "any number of tasks gives the result of a plain loop" {
    discs = scatter(50, 1).discs
    plain = discs
    for @plain { @it.move(9.81, 0.01) }
    for [1, 3, 7, 50, 64] { assert_eq(integrate(discs, 9.81, 0.01, it), plain) }
}

test "a fall follows the closed form of the integrator" {
    d = Disc{x: 0.0, y: 100.0}
    for 0..100 { @d.move(10.0, 0.01) }
    #assert(m_close(d.vy, -10.0) && m_close(d.y, 100.0 - 10.0 * 0.01 * 0.01 * 100.0 * 101.0 / 2.0))
}
```, ```super
test "without gravity, loss and friction the energy stays for ten seconds" {
    world = scatter(20, 5)
    world.gravity, world.bounce, world.friction = 0.0, 1.0, 0.0
    before, hits = world.energy(), 0
    for 0..1200 { hits += @world.step(1.0 / 120.0) }
    #assert(hits > 50 && abs(world.energy() / before - 1.0) < 0.000000001)
}

test "a pile stays in the box and calms down" {
    world = scatter(30, 2)
    before = world.energy()
    for 0..1200 { @world.step(1.0 / 120.0) }
    #assert(world.discs.all(it.x >= it.r && it.x <= world.w - it.r && it.y >= it.r && it.y <= world.h - it.r))
    #assert(world.energy() < before / 2.0)
}

test "a frame shows a disc where it is" {
    world = World{discs: [Disc{x: 2.0, y: 1.0}], w: 4.0, h: 3.0}
    assert_eq(world.draw(), "........\n..oooo..\n..oooo..\n")
}
```,))

=== 38.3 Walkthrough

#prose[*Speed first, then place.* `move` changes the speed and then uses the new speed to change the place. The other order looks the same on paper and adds a little energy at every step, until a pile of discs begins to jump. The test `a fall follows the closed form of the integrator` compares 100 steps with a formula.]

#prose[*One impulse, two directions.* `collide` takes both discs with `@`, because it changes both. It first pushes them apart, the lighter one further. Then it works out one impulse and gives it to `b`, and the opposite to `a`. So the sum of all momenta stays what it was, whatever the numbers are. The test with 200 random hits checks this for the momentum, for the angular momentum and for the centre of mass, and it checks that no hit adds energy.]

#prose[*Friction has a limit.* `stop` is the impulse that would end the sliding at once. `clamp` cuts it to `friction` times the hit: a hard hit can turn a disc a lot, a light touch only a little.]

#prose[*A tree in an array.* The nodes of the quadtree are elements of one array, and a node names its first child by position. There are no pointers to manage, and a copy of the tree is a copy of a value. A disc may stick out of its square, which is why `near` looks further than the square itself. The test compares the pairs with a double loop over all discs, and also wants fewer than a fifth of all pairs, because a tree that returns everything would find every contact too.]

#prose[*Tasks that cannot disturb each other.* `integrate` gives each task a part of the array. A part is a value, so a task changes its own discs and returns them. The shares are joined in order, and the result is the same for 1 task and for 64. The test compares it with a plain loop.]

#prose[*Copies in `step`.* `a, b = self.discs[pair[0]], self.discs[pair[1]]` takes two copies, `collide` changes them, and the next line stores them again. Discs that do not touch are not written back.]

=== 38.4 Running it

#recipe[#terminal((```text
$ super run examples/06_physics_sandbox/src/main.sr
t = 0 s, energy 1451, 0 contacts so far
................................................................
...............................oo...............................
..............................oooo.............oooo.............
.......oooo...................................ooooo.............
................................................................
................................................................
.........................oooo...................................
................ooooo....oooo...................................
....o...........ooooo.........o............oo...........oooo....
...ooo......................ooooo........oooooo........ooooo....
.........o...................ooo.........ooooo.....ooo..........
........ooo......................ooooo.............oo...........
.......o.........................ooooo..........................
.....oooo.......................................................
.......o........................................................
................................................................
```,))]

#prose[The program goes on with the pictures after one and two seconds. The last line says `t = 2 s, energy 540, 40 contacts so far`, above a picture in which all discs are in the lowest six rows.]

#recipe[#terminal((```text
$ super test examples/06_physics_sandbox
Finished  examples/06_physics_sandbox/src/main.sr: 1262 assertion(s) passed
Finished  super test: 1262 passed, 0 file(s) failed
```,))]

#prose[There are eight tests. Most of the assertions are in the one with the random hits. Each test compares with something that does not use the code under test: a formula, a double loop, or a law of physics.]

=== 38.5 Make it yours

+ *Other shapes.* Make the body a sum type of discs and boxes, and choose the contact test with `when`.
+ *Quieter piles.* Resolve the contacts of a step several times instead of once, and compare how deep the discs sink into each other.
+ *A window.* Give the discs to a drawing as chapter 43 does, instead of drawing with characters.
+ *More at once.* Let the search for pairs run in tasks too. The tree does not change while it is searched if you first insert all discs.

=== 38.6 Pitfalls

- Keep `dt` a parameter with a fixed value. With the time since the last picture as `dt`, the result depends on how busy the machine is, and no test can say what it must be.
- Compare floats from a simulation with `m_close` or a bound. `assert_eq` accepts a difference of 0.000000001, which a sum of many steps can exceed.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 39. Project 7 — The Realtime Chat Broker

#prose[This is a chat server that programs can connect to: rooms over WebSocket, a list of who is there over plain HTTP, and pings that find dead connections. All of it stands on one idea. Only one task ever touches the rooms, and everybody else sends it messages.]

=== 39.1 Architecture

- *The hub* is a task that owns a map from room to members. It receives events from a channel: somebody joins, says something, leaves, or asks who is there.
- *Each connection* has two tasks. The reader turns what arrives into events. The writer sends what the hub has put into the member's queue.
- *Heartbeats*: the writer sends a ping at fixed times, and the reader gives up when nothing has come back for three of them.
- *Backpressure*: at most `Backlog` messages wait for one member. Whoever is further behind leaves the room.
- *The app* has two routes: `/rooms/:room` lists the members, and `/rooms/:room/chat` becomes a WebSocket.

=== 39.2 The complete source

#listing(lang: "super", (```super
// Chat server: rooms over WebSocket, one task that owns all rooms, heartbeats, presence
//
// Run:   super run examples/07_realtime_chat_broker/src/main.sr
// Serve: super run examples/07_realtime_chat_broker/src/main.sr -- --serve 127.0.0.1:8080
//        A client connects to ws://127.0.0.1:8080/rooms/lobby/chat?user=amina and sends lines.
// Test:  super test examples/07_realtime_chat_broker/

use std.fmt.json
use std.net.http
use std.net.ws
use std.sys.cli
use std.sys.signal
use std.sys.time

/// Messages that may wait for one client. Whoever falls behind further is dropped, so that a
/// stuck client never holds up the room.
+Backlog = 100

Member = {
    room: str
    user: str
    out: chan[str]
    waiting: _
}

/// What the connections ask of the hub.
Event = {
    /// Answered with false when the name is taken.
    Join(who: Member, answer: chan[bool])
    Say(who: Member, text: str)
    Part(who: Member)
    List(room: str, answer: chan[_])
}

/// One message to a client, sent as JSON.
Note = {
    kind: str
    user: str
    text: str = ""
}
```, ```super
/// The only task that touches the rooms: room name, then user name, to member.
hub(events: chan[Event]) {
    rooms = {}
    for event in events {
        when event {
            Event.Join { who, answer } => {
                room = rooms[who.room] or {}
                free = !room.has(who.user)
                if free {
                    room[who.user] = who
                    rooms[who.room] = told(room, Note{kind: "join", user: who.user})
                }
                answer.send(free)
            }
            Event.Say { who, text } => {
                rooms[who.room] = told(rooms[who.room] or {}, Note{kind: "chat", user: who.user, text})
            }
            Event.Part { who } => {
                room = rooms[who.room] or {}
                // Somebody else may have the name by now, if this one fell behind.
                if room.has(who.user) && room[who.user].out == who.out {
                    @room.remove(who.user)
                    rooms[who.room] = told(room, Note{kind: "part", user: who.user})
                }
                who.out.close()
            }
            Event.List { room, answer } => { answer.send((rooms[room] or {}).keys()) }
        }
    }
}

/// Queue `note` for everyone in the room, and return the room without those who fell behind.
told(room: _, note: Note) : _ {
    text = json_encode(note)
    for who in room.values() {
        waiting = who.waiting
        if waiting.load() < Backlog {
            @waiting += 1
            who.out.send(text)
        } else {
            @room.remove(who.user)
            who.out.close()
        }
    }
    room
}
```, ```super
/// One client from handshake to goodbye. The reader runs here, the writer in a task beside it.
chat(conn: _, req: Request, events: chan[Event], beat_ms: i64) {
    ws = WsConn.accept(conn, req) or err { return }
    who = Member{
        room: req.param("room"), user: query_value(req.path, "user") or ""
        out: chan[str](Backlog), waiting: shared 0
    }
    if who.user == "" {
        @ws.close(1008, "say who you are: ?user=name")
        return
    }
    answer = chan[bool](1)
    events.send(Event.Join(who, answer))
    if !(answer.recv() or false) {
        @ws.close(1008, "that name is taken")
        return
    }
    writer = spawn deliver(@ws, who, beat_ms)
    // Answers to pings count as signs of life. Without any, `recv` gives up.
    ws.set_timeout(beat_ms * 3)
    loop {
        msg = @ws.recv() or err { break }
        events.send(Event.Say(who, msg.text))
    }
    events.send(Event.Part(who))
    await writer
}

/// Send what waits for the client, and a ping every `beat_ms`, until the hub closes the queue.
deliver(@ws: WsConn, who: Member, beat_ms: i64) {
    due, waiting = monotonic_ms() + beat_ms, who.waiting
    loop {
        select {
            next = who.out.recv() => {
                text = next or { break }
                @waiting -= 1
                @ws.send_text(text) or err { break }
            }
            after due - monotonic_ms() => {
                @ws.ping() or err { break }
                due += beat_ms
            }
        }
    }
    @ws.close(1001, "bye")
}
```, ```super
/// The chat as an app: `GET /rooms/:room` lists who is there, `/rooms/:room/chat` joins.
+chat_app(events: chan[Event], beat_ms: i64) : App {
    app = App.new()
    @app.get("/rooms/:room", |req| {
        answer = chan[_](1)
        events.send(Event.List(req.param("room"), answer))
        ok(answer.recv())
    })
    @app.get("/rooms/:room/chat", |req| { takeover(|conn| { chat(conn, req, events, beat_ms) }) })
    app
}

/// A server on a free local port while `visit` runs, given the address.
with_server(beat_ms: i64, visit: _) {
    events = chan[Event](256)
    srv = Server.listen("127.0.0.1:0") or err { panic err }
    stop = Notify.graceful() or err { panic err }
    rooms = spawn hub(events)
    app = chat_app(events, beat_ms)
    server = spawn { Server.serve(@srv, @app, stop) }
    visit("127.0.0.1:{srv.port()}")
    stop.inject(SIGTERM) or err { panic err }
    await server or err { panic err }
    @stop.close()
    events.close()
    await rooms
}

join(addr: str, room: str, user: str) : WsConn {
    ws = WsConn.connect("ws://{addr}/rooms/{room}/chat?user={user}") or err { panic err }
    ws.set_timeout(5000)
    ws
}

/// The next note for this client, as "kind user text", or why there is none.
heard(@ws: WsConn) : str {
    msg = @ws.recv() or err { return "closed {ws.close_code}" }
    note = json_decode(Note, msg.text) or err { return err }
    "{note.kind} {note.user} {note.text}".trim()
}
```, ```super
/// Two people talk over real connections; print what each of them reads.
demo(addr: str) {
    amina = join(addr, "lobby", "amina")
    print("amina: {heard(@amina)}")
    omar = join(addr, "lobby", "omar")
    @amina.send_text("welcome, omar") or err { panic err }
    for 0..2 { print("amina: {heard(@amina)}") }
    for 0..2 { print("omar:  {heard(@omar)}") }
    @omar.close(1000, "bye")
    print("amina: {heard(@amina)}")
    @amina.close(1000, "bye")
}

+main() {
    args = cli_args().skip(1)
    if len(args) == 2 && args[0] == "--serve" {
        events = chan[Event](256)
        _rooms = spawn hub(events)
        app = chat_app(events, 10000)
        @app.serve(args[1]) or err { panic err }
    } else {
        with_server(10000, |addr| { demo(addr) })
    }
}

test "everyone in a room reads everything, in one order, and nobody else does" {
    with_server(10000, |addr| {
        amina = join(addr, "a", "amina")
        assert_eq(heard(@amina), "join amina")
        omar = join(addr, "a", "omar")
        lina = join(addr, "b", "lina")
        assert_eq([heard(@amina), heard(@omar), heard(@lina)], ["join omar", "join omar", "join lina"])
        for 0..20 {
            @amina.send_text("a{it}") or err { panic err }
            @omar.send_text("o{it}") or err { panic err }
        }
        seen = (0..40).map(heard(@amina))
        assert_eq((0..40).map(heard(@omar)), seen)
        // Each sender's lines arrive complete and in the order they were sent.
        assert_eq(seen.keep(it.starts_with("chat amina")), (0..20).map("chat amina a{it}"))
        assert_eq(seen.keep(it.starts_with("chat omar")), (0..20).map("chat omar o{it}"))
        @lina.send_text("hello?") or err { panic err }
        assert_eq(heard(@lina), "chat lina hello?")
        for [amina, omar, lina] { @it.close(1000, "") }
    })
}
```, ```super
test "presence follows joining and leaving" {
    with_server(10000, |addr| {
        amina = join(addr, "a", "amina")
        assert_eq(heard(@amina), "join amina")
        omar = join(addr, "a", "omar")
        assert_eq(heard(@amina), "join omar")
        assert_eq(there(addr, "a"), ["amina", "omar"])
        @omar.close(1000, "bye")
        assert_eq(heard(@amina), "part omar")
        assert_eq([there(addr, "a"), there(addr, "empty")], [["amina"], []])
        @amina.close(1000, "bye")
    })
}

test "a name is used once per room, and one is needed" {
    with_server(10000, |addr| {
        first = join(addr, "a", "amina")
        assert_eq(heard(@first), "join amina")
        second, nobody = join(addr, "a", "amina"), join(addr, "a", "")
        assert_eq([heard(@second), heard(@nobody)], ["closed 1008", "closed 1008"])
        assert_eq(there(addr, "a"), ["amina"])
        @first.close(1000, "")
    })
}

test "who does not answer pings is gone, who does stays" {
    with_server(200, |addr| {
        amina = join(addr, "a", "amina")
        assert_eq(heard(@amina), "join amina")
        // `dead` never reads, so its pings stay unanswered. Reading is what answers them.
        dead = join(addr, "a", "dead")
        assert_eq([heard(@amina), heard(@amina)], ["join dead", "part dead"])
        assert_eq(there(addr, "a"), ["amina"])
        @amina.close(1000, "")
        @dead.abort()
    })
}

test "who does not read falls out of the room without holding it up" {
    room = {}
    out = chan[str](Backlog)
    room["slow"] = Member{room: "a", user: "slow", out, waiting: shared 0}
    for 0..Backlog { room = told(room, Note{kind: "chat", user: "x", text: "{it}"}) }
    assert_eq(room.keys(), ["slow"])
    assert_eq(told(room, Note{kind: "chat", user: "x"}).keys(), [])
}
```, ```super
test "the late goodbye of a dropped client leaves the next one with that name alone" {
    events = chan[Event](8)
    rooms = spawn hub(events)
    slow = Member{room: "a", user: "amina", out: chan[str](Backlog), waiting: shared 0}
    next = Member{room: "a", user: "amina", out: chan[str](Backlog), waiting: shared 0}
    joined, names = chan[bool](1), chan[_](1)
    events.send(Event.Join(slow, joined))
    #assert(joined.recv() or false)
    for 0..Backlog { events.send(Event.Say(slow, "{it}")) }
    events.send(Event.Join(next, joined))
    #assert(joined.recv() or false)
    events.send(Event.Part(slow))
    events.send(Event.List("a", names))
    assert_eq(names.recv() or [], ["amina"])
    events.close()
    await rooms
}

/// Who is in the room, asked over plain HTTP.
there(addr: str, room: str) : _ {
    client = Client.new()
    res = @client.get("http://{addr}/rooms/{room}") or err { panic err }
    @client.close_idle()
    json_parse(res.body) or err { panic err }
}
```,))

=== 39.3 Walkthrough

#prose[*An owner instead of a lock.* `hub` is a loop over a channel with a `when` for the kind of event. The rooms are a local variable of that function. Two people who join at the same moment do so one after the other, because the channel has an order. That same order is why everyone in a room reads the messages in the same sequence, which the first test checks with 40 messages from two senders.]

#prose[*Answers.* An event that needs an answer brings a channel for it: `Event.Join(who, answer)`. The connection sends the event and waits on `answer.recv()`.]

#prose[*Two tasks for one connection.* `chat` reads and `deliver` writes, both on the same `WsConn`. `deliver` waits for two things at once: the next message in the queue, or the time of the next ping. `after due - monotonic_ms()` takes a number of milliseconds that is computed anew in each round, so a busy room cannot push the ping further and further away.]

#prose[*How a connection ends.* The reader stops when the client leaves, when the connection breaks, or when `recv` has waited for three heartbeats. It sends `Event.Part`, the hub closes the member's queue, the closed queue ends the writer, and `await writer` returns. Nobody has to stop a task from outside.]

#prose[*A slow client.* Before the hub queues a message, it looks at how many wait there already. It never waits for a member, because then one stuck telephone would stop every room. A test fills a queue that nobody reads and looks at who is left in the room. Such a client still says goodbye later, when somebody else may already use the name. So `Event.Part` compares the queues: two channels are equal only when they are the same channel.]

#prose[*Taking over a connection.* `takeover(|conn| { … })` tells the web server that the handler wants the connection for itself. The server goes on with other requests while `chat` runs.]

=== 39.4 Running it

#prose[Without arguments, the program starts a server on a free local port, lets two clients talk, and prints what each of them reads:]

#recipe[#terminal((```text
$ super run examples/07_realtime_chat_broker/src/main.sr
amina: join amina
amina: join omar
amina: chat amina welcome, omar
omar:  join omar
omar:  chat amina welcome, omar
amina: part omar
```,))]

#prose[With `-- --serve 127.0.0.1:8080` it stays, and any WebSocket client can connect to `ws://127.0.0.1:8080/rooms/lobby/chat?user=amina`.]

#recipe[#terminal((```text
$ super test examples/07_realtime_chat_broker
Finished  examples/07_realtime_chat_broker/src/main.sr: 22 assertion(s) passed
Finished  super test: 22 passed, 0 file(s) failed
```,))]

#prose[Four of the six tests start the server and connect to it. Each waits until it has read that one client joined before the next one joins, because a finished handshake does not mean that the hub has heard of the client yet. The test of the heartbeat has a client that never reads and so never answers a ping, and waits until the others see it leave.]

=== 39.5 Make it yours

+ *History.* Let the hub remember the last messages of a room and send them to whoever joins. Example 19 does this, with numbered messages.
+ *Private messages.* Add an event with the name of the receiver, and decide what the sender hears when nobody has that name.
+ *Who are you?* Take the user from a signed token, as chapter 34 does, instead of from the address.
+ *Several rooms on one connection.* Example 19 shows a message format for it.

=== 39.6 Pitfalls

- A message of a chat is not a request. If the handler of `/chat` did its work without `takeover`, it would hold up every other request.
- Do not send on a channel from its only reader. The hub never sends events to itself; if the channel were full, it would wait for itself.
- A test that waits for a server needs a limit. `join` sets a timeout of five seconds on the client, so a message that never comes is a failed test and not a test that hangs.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 40. Project 8 — The Sharded KV Cache Engine

#prose[A cache keeps values in memory, forgets them when their time is over, and never grows beyond a bound. When many tasks use it, the usual answer is a lock. This one divides the keys among a few tasks instead. Each of them owns its part, and nobody else can reach it.]

=== 40.1 Architecture

- *`Shard`* is the cache itself, without tasks and without a clock: entries in an array, a map from key to position, and a rule for what to throw out.
- *`serve_shard`* is the task that owns one shard. It takes `Command` values from its inbox.
- *`Store`* is the handle that callers use. It picks the inbox by the hash of the key.
- *`write_behind`* collects changes and hands them on in batches, for example to a Redis server.

=== 40.2 The complete source

#listing(lang: "super", (```super
// Key-value cache: one task per shard, time to live, a size bound, write-behind
//
// Run:  super run examples/08_kv_cache_engine/src/main.sr
// Test: super test examples/08_kv_cache_engine/
// The live test needs a Redis: SUPER_TEST_REDIS_URL=redis://localhost:6379

use std.db.redis
use std.math.rand
use std.sec.hash
use std.sys.env
use std.sys.time

/// The time of an entry that does not expire.
Never = 9223372036854775807

Entry = {
    key: str
    value: str
    until: i64 = Never
    /// Read since the hand last passed.
    read: bool = false
}

/// The entries of one shard, at most `limit`. Time is an argument, in milliseconds.
+Shard = {
    limit: i64
    entries: _ = []
    /// Key to position in `entries`.
    at: _ = {}
    hand: i64 = 0

    get(@self, key: str, now: i64) : str? {
        i = @self.position(key, now)
        ensure i >= 0 else { return none }
        self.entries[i].read = true
        self.entries[i].value
    }

    set(@self, key: str, value: str, until: i64, now: i64) {
        i = @self.position(key, now)
        if i < 0 { i = len(self.entries) < self.limit ? len(self.entries) : @self.victim(now) }
        if i == len(self.entries) {
            @self.entries.push(Entry{key, value, until})
        } else {
            @self.at.remove(self.entries[i].key)
            self.entries[i] = Entry{key, value, until}
        }
        self.at[key] = i
    }
```, ```super
    /// Change when `key` expires. False when it is not there.
    expire(@self, key: str, until: i64, now: i64) : bool {
        i = @self.position(key, now)
        ensure i >= 0 else { return false }
        self.entries[i].until = until
        true
    }

    delete(@self, key: str, now: i64) : bool {
        i = @self.position(key, now)
        ensure i >= 0 else { return false }
        @self.drop(i)
        true
    }

    sweep(@self, now: i64) {
        i = 0
        while i < len(self.entries) {
            if self.entries[i].until <= now { @self.drop(i) } else { i += 1 }
        }
    }

    /// Where `key` is, or -1. An entry past its time goes when it is asked for.
    -position(@self, key: str, now: i64) : i64 {
        i = self.at[key] or -1
        ensure i >= 0 && self.entries[i].until <= now else { return i }
        @self.drop(i)
        -1
    }

    /// The entry to replace. The hand goes around and stops at the first that expired or was not
    /// read since its last visit. That is nearly the least recently used one, without a list to
    /// keep in order on every read.
    -victim(@self, now: i64) : i64 {
        loop {
            i = self.hand % len(self.entries)
            self.hand = i + 1
            if !self.entries[i].read || self.entries[i].until <= now { return i }
            self.entries[i].read = false
        }
    }

    /// The last entry takes the free place, so nothing else moves.
    -drop(@self, i: i64) {
        @self.at.remove(self.entries[i].key)
        last = @self.entries.pop()
        if i < len(self.entries) {
            self.entries[i] = last
            self.at[last.key] = i
        }
    }
}
```, ```super
Command = {
    Get(key: str, answer: chan[_])
    Set(key: str, value: str, ttl_ms: i64)
    Expire(key: str, ttl_ms: i64, answer: chan[_])
    Delete(key: str, answer: chan[_])
    Count(answer: chan[_])
}

/// The only task that touches this shard: commands wait in its inbox, so there is no lock.
serve_shard(inbox: chan[Command], limit: i64) {
    shard = Shard{limit}
    for command in inbox {
        now = monotonic_ms()
        when command {
            Command.Get { key, answer } => { answer.send(@shard.get(key, now)) }
            Command.Set { key, value, ttl_ms } => { @shard.set(key, value, deadline(now, ttl_ms), now) }
            Command.Expire { key, ttl_ms, answer } => { answer.send(@shard.expire(key, deadline(now, ttl_ms), now)) }
            Command.Delete { key, answer } => { answer.send(@shard.delete(key, now)) }
            Command.Count { answer } => {
                @shard.sweep(now)
                answer.send(len(shard.entries))
            }
        }
    }
}

/// 0 milliseconds to live means forever.
deadline(now: i64, ttl_ms: i64) : i64 => ttl_ms == 0 ? Never : now + ttl_ms

/// A handle that any number of tasks may copy and use.
+Store = {
    inboxes: _ = []
    /// Gets every change as a Redis command when there is a write-behind. That includes changes
    /// to keys this store has given up, as Redis may still have them.
    changes: _ = none

    open(shards: i64, limit: i64) : Store {
        inboxes = (0..shards).map(chan[Command](256))
        for inboxes { _task = spawn serve_shard(it, limit) }
        Store{inboxes}
    }

    -inbox(self, key: str) : chan[Command] => self.inboxes[fnv1a32(key) % len(self.inboxes)]

    get(self, key: str) : str? {
        answer = chan[_](1)
        self.inbox(key).send(Command.Get(key, answer))
        answer.recv()
    }
```, ```super
    /// Keep `value` for `ttl_ms` milliseconds, or for good with 0.
    set(self, key: str, value: str, ttl_ms: i64) {
        self.inbox(key).send(Command.Set(key, value, ttl_ms))
        self.changed(ttl_ms == 0 ? ["SET", key, value] : ["SET", key, value, "PX", "{ttl_ms}"])
    }

    expire(self, key: str, ttl_ms: i64) : bool {
        answer = chan[_](1)
        self.inbox(key).send(Command.Expire(key, ttl_ms, answer))
        self.changed(ttl_ms == 0 ? ["PERSIST", key] : ["PEXPIRE", key, "{ttl_ms}"])
        answer.recv()
    }

    delete(self, key: str) : bool {
        answer = chan[_](1)
        self.inbox(key).send(Command.Delete(key, answer))
        self.changed(["DEL", key])
        answer.recv()
    }

    count(self) : i64 {
        answer = chan[_](1)
        for self.inboxes { it.send(Command.Count(answer)) }
        self.inboxes.map(answer.recv()).sum()
    }

    -changed(self, command: _) {
        if self.changes != none { self.changes.send(command) }
    }

    close(self) {
        for self.inboxes { it.close() }
        if self.changes != none { self.changes.close() }
    }
}
```, ```super
/// Hand the changes to `flush`, up to 100 at once, until the channel is closed. Under load one
/// round trip carries many of them; the caller of `set` waits for none.
+write_behind(changes: chan[_], flush: _) {
    for first in changes {
        batch = [first]
        while len(batch) < 100 {
            select {
                next = changes.recv() => {
                    if next == none { break }
                    @batch.push(next)
                }
                after 2.ms => break
            }
        }
        flush(batch)
    }
}

+main() {
    store = Store.open(4, 100)
    scope {
        for w in 0..4 {
            spawn { for 0..50 { store.set("user:{w}:{it}", "name {w * 50 + it}", 0) } }
        }
    }
    found = store.get("user:3:7") or "gone"
    print("stored {store.count()}, user:3:7 is {found}")

    store.set("session", "token", 20)
    before = store.get("session") or "gone"
    sleep_ms(30)
    after_it = store.get("session") or "gone"
    print("session: {before}, 30 ms later: {after_it}")

    first, again = store.delete("user:0:0"), store.delete("user:0:0")
    print("deleted: {first}, again: {again}")

    for 0..5000 { store.set("item:{it}", "x", 0) }
    print("after 5000 more: {store.count()}, the bound is 400")
    store.close()
}
```, ```super
test "a shard answers like a list of what was written" {
    rng = Rng.new(11)
    shard = Shard{limit: 1000}
    written = []
    for now in 0..3000 {
        key = "k{@rng.range(0, 40)}"
        // The list keeps everything; what counts is the last line about a key.
        known = none
        for written { if it.key == key { known = it } }
        alive = known != none && known.until > now
        when @rng.range(0, 4) {
            0 => {
                until = now + @rng.range(1, 90)
                @shard.set(key, "v{now}", until, now)
                @written.push({key, value: "v{now}", until})
            }
            1 => {
                assert_eq(@shard.delete(key, now), alive)
                @written.push({key, value: "", until: 0})
            }
            2 => {
                until = now + 25
                assert_eq(@shard.expire(key, until, now), alive)
                if alive { @written.push({key, value: known.value, until}) }
            }
            else => assert_eq(@shard.get(key, now) or "gone", alive ? known.value : "gone")
        }
    }
}

test "a full shard keeps what is in use" {
    shard = Shard{limit: 10}
    for 0..500 {
        @shard.set("k{it}", "v{it}", Never, it)
        assert_eq(@shard.get("k0", it) or "gone", "v0")
        #assert(len(shard.entries) <= 10)
    }
    // Everything the index names is where it says.
    for shard.at.keys() { assert_eq(shard.entries[shard.at[it]].key, it) }
    assert_eq(len(shard.at.keys()), 10)
}
```, ```super
test "expired entries make room first" {
    shard = Shard{limit: 3}
    @shard.set("short", "1", 5, 0)
    @shard.set("a", "2", Never, 0)
    @shard.set("b", "3", Never, 0)
    @shard.set("c", "4", Never, 5)
    assert_eq(["short", "a", "b", "c"].map(@shard.get(it, 5) or "gone"), ["gone", "2", "3", "4"])
    @shard.set("d", "5", 9, 5)
    @shard.sweep(9)
    assert_eq(len(shard.entries), 2)
}

test "many tasks share one store" {
    store = Store.open(4, 1000)
    scope {
        for w in 0..8 {
            spawn { for 0..50 { store.set("{w}/{it}", "{w * it}", 0) } }
        }
    }
    assert_eq(store.count(), 400)
    for w in 0..8 {
        #assert((0..50).all((store.get("{w}/{it}") or "") == "{w * it}"))
    }
    assert_eq([store.delete("3/4"), store.delete("3/4"), store.expire("3/4", 10)], [true, false, false])
    assert_eq(store.count(), 399)
    store.close()
}

test "time to live ends on the clock" {
    store = Store.open(2, 10)
    store.set("a", "1", 30)
    store.set("b", "2", 60000)
    #assert(store.expire("b", 30))
    store.set("c", "3", 30)
    #assert(store.expire("c", 0))
    sleep_ms(60)
    assert_eq(["a", "b", "c"].map(store.get(it) or "gone"), ["gone", "gone", "3"])
    store.close()
}
```, ```super
test "write-behind passes on every change, in order and in batches" {
    batches = chan[_](100)
    store = Store.open(2, 100)
    store.changes = chan[_](500)
    // The writer starts late, so the changes have piled up.
    for 0..250 { store.set("k{it}", "{it}", 0) }
    store.expire("k1", 500)
    store.delete("k2")
    store.close()
    write_behind(store.changes, |batch| { batches.send(batch) })
    batches.close()
    seen = []
    for batch in batches {
        #assert(len(batch) <= 100)
        @seen.extend(batch)
    }
    wanted = (0..250).map(["SET", "k{it}", "{it}"])
    @wanted.push(["PEXPIRE", "k1", "500"])
    @wanted.push(["DEL", "k2"])
    assert_eq(seen, wanted)
}

test "live: write-behind to Redis" {
    url = env_get_or("SUPER_TEST_REDIS_URL", "")
    ensure url != "" else { return print("skipped (set SUPER_TEST_REDIS_URL): write-behind") }
    redis = Redis.open(url, 2) or err { panic err }
    store = Store.open(2, 100)
    store.changes = chan[_](100)
    writer = spawn write_behind(store.changes, |batch| { redis.pipeline(batch) or err { panic err } })
    store.set("super:kv:1", "10", 0)
    store.set("super:kv:2", "20", 60000)
    store.delete("super:kv:1")
    store.close()
    await writer
    assert_eq(redis.get("super:kv:1") or "gone", "gone")
    assert_eq(redis.get("super:kv:2") or "", "20")
    #assert((redis.ttl("super:kv:2") or 0) > 50000)
    redis.del("super:kv:2") or err { panic err }
    @redis.close()
}
```,))

=== 40.3 Walkthrough

#prose[*Time is an argument.* Every method of `Shard` gets `now`. The tests pass whatever time they like, so they check expiry to the millisecond without waiting. Only `serve_shard` reads a clock.]

#prose[*Three ways to expire.* An entry whose time is over is dropped when somebody asks for its key. When room is needed, it may go whether or not it was read. And `count` sweeps the whole shard before it answers, so it never counts the dead.]

#prose[*The hand of the clock.* A full shard has to choose a victim. To find the least recently used entry exactly, each read would have to move an entry in a list. `victim` does almost as well with one flag per entry: `get` sets it, and a hand that goes around the array clears it. The first entry that was not read since the last visit has to go. Example 16 does it the exact way, so you can compare the two.]

#prose[*Deleting without moving everything.* `drop` puts the last entry into the free place and corrects its position in the map. The order of the entries changes, and nothing depends on it.]

#prose[*The same key, the same task.* `inbox` takes the hash of the key modulo the number of shards. Two commands for one key therefore always wait in the same inbox and are carried out in the order in which they came. This is what the lock would have been for.]

#prose[*Commands with answers.* `Get`, `Expire`, `Delete` and `Count` carry a channel for the answer; `Set` does not, so the caller of `set` goes on at once, unless 256 commands wait in that inbox already. `count` sends one command to each shard and adds up as many answers.]

#prose[*Batches.* `write_behind` waits for the first change as long as it takes, and then takes more as long as each comes within 2 milliseconds, up to 100 in all. When a lot is going on, one round trip carries many changes. The function that writes a batch is a parameter, so one test can collect the batches in a channel and compare every change with the list it expects.]

=== 40.4 Running it

#recipe[#terminal((```text
$ super run examples/08_kv_cache_engine/src/main.sr
stored 200, user:3:7 is name 157
session: token, 30 ms later: gone
deleted: true, again: false
after 5000 more: 400, the bound is 400
```,))
#terminal((```text
$ super test examples/08_kv_cache_engine
skipped (set SUPER_TEST_REDIS_URL): write-behind
Finished  examples/08_kv_cache_engine/src/main.sr: 3296 assertion(s) passed
Finished  super test: 3296 passed, 0 file(s) failed
```,))]

#prose[The first of the seven tests runs 3000 random commands and compares each answer with a list of everything that was ever written, in which the last line about a key counts. The list is slow and too simple to be wrong. The last test needs a real server and says so when `SUPER_TEST_REDIS_URL` names none.]

=== 40.5 Make it yours

+ *Numbers.* Add a command that adds to a number and gives the new one. Because the shard has one owner, it needs nothing else to be safe.
+ *Hits and misses.* Count both in the shard, and let `Count` return them.
+ *Read through.* On a miss, let `get` ask the Redis server and keep the answer.
+ *A bound in bytes.* Limit the size of keys and values instead of their number. `victim` may then have to be called more than once.

=== 40.6 Pitfalls

- `store.get(key)` returns `str?`. A missing key and an expired key look the same, and both need the `or`.
- `set` does not wait for the shard, but a `get` from the same task still sees the value: both commands are in the same inbox, one after the other. Between two different keys there is no such promise.
- Write-behind means that the last changes are lost if the program is killed. `close` and then `await` of the writer brings them all to the server.
- When two tasks set one key at the same moment, the shard may see them in one order and Redis in the other. If that matters, let the shard pass on the changes, since it knows the order.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 41. Project 9 — The HTTP Load Tester

#prose[How many requests does a server answer in a second, and how long does the slowest user wait? This program sends requests from many tasks at once, measures each of them, and prints how the times are spread. Without an address it starts a server of its own and tests that one.]

=== 41.1 Architecture

- *`load`* puts a ticket for each request into a channel, starts the workers and joins their reports.
- *`worker`* has a client with its own connection. It takes a ticket, sends a request, measures the time, and takes the next.
- *`Report`* has the time of every answer, and how often each status and each failure occurred.
- *`percentile`, `buckets` and `show`* turn sorted times into the text you read.
- *`main`* reads the options with `std.cli.cmd`.

=== 41.2 The complete source

#listing(lang: "super", (```super
// HTTP load tester: concurrent workers, measured latencies, percentiles, a histogram
//
// Run:  super run examples/09_http_load_tester/src/main.sr                 (tests a server of its own)
//       super run examples/09_http_load_tester/src/main.sr -- -n 5000 -c 20 http://127.0.0.1:8080/
// Test: super test examples/09_http_load_tester/

use std.cli.cmd
use std.core.str
use std.io.stdio
use std.math.core
use std.math.rand
use std.net.http
use std.sys.signal
use std.sys.time

/// What one worker, or all of them, saw.
+Report = {
    /// Time of each answer in nanoseconds, whatever its status.
    times: _ = []
    /// How often each status or failure occurred.
    outcomes: _ = {}

    add(@self, outcome: str) { self.outcomes[outcome] = (self.outcomes[outcome] or 0) + 1 }

    include(@self, other: Report) {
        @self.times.extend(other.times)
        for name in other.outcomes.keys() {
            self.outcomes[name] = (self.outcomes[name] or 0) + other.outcomes[name]
        }
    }

    /// Everything but answers with a status below 400.
    errors(self) : i64 {
        bad = self.outcomes.keys().keep(!it.starts_with("2") && !it.starts_with("3"))
        bad.map(self.outcomes[it]).sum()
    }
}

/// Send `requests` GETs to `url` from `workers` tasks. Each worker has its own connection and
/// sends its next request when the last answer is in.
+load(url: str, workers: i64, requests: i64, timeout_ms: i64) : Report {
    tickets = chan[i64](requests)
    for 0..requests { tickets.send(it) }
    tickets.close()
    tasks = (0..workers).map(spawn worker(url, tickets, timeout_ms))
    report = Report{}
    for tasks { @report.include(await it) }
    @report.times.sort()
    report
}
```, ```super
worker(url: str, tickets: chan[i64], timeout_ms: i64) : Report {
    client = Client.new()
    client.timeout_ms = timeout_ms
    report = Report{}
    for _ticket in tickets {
        start = monotonic_ns()
        res = @client.get(url) or err {
            @report.add(err)
            continue
        }
        @report.times.push(monotonic_ns() - start)
        @report.add("{res.status}")
    }
    @client.close_idle()
    report
}

/// The smallest of the sorted `times` that at least `p` percent of them do not exceed.
+percentile(times: _, p: f64) : i64 {
    ensure len(times) > 0 else { return 0 }
    rank = ceil(p * len(times) / 100.0).to_int()
    times[rank < 1 ? 0 : rank - 1]
}

/// `[limit, count]` for each power of two microseconds: how many of the sorted `times` are below
/// it and not below the one before.
+buckets(times: _) : _ {
    out = []
    limit, seen = 1, 0
    while seen < len(times) {
        below = len(times.keep(it < limit * 1000))
        if below > 0 { @out.push([limit, below - seen]) }
        limit, seen = limit * 2, below
    }
    out
}

+show(report: Report, elapsed_ns: i64) : str {
    n = len(report.times)
    ensure n > 0 else { return "no answers\n" }
    out = "{n} answers in {elapsed_ns / 1000000} ms\n"
    for p in [50.0, 90.0, 99.0, 100.0] { out += "{p}% within {percentile(report.times, p) / 1000} us\n" }
    for pair in buckets(report.times) {
        out += "{column(pair[0])} us {column(pair[1])} {bar(pair[1] * 40 / n)}\n"
    }
    out
}

column(n: i64) : str => "{n}".pad_left(9, " ")
bar(n: i64) : str => "#".repeat(n)
```, ```super
/// A server on a free local port while `visit` runs, given its URL.
with_server(app: App, visit: _) {
    srv = Server.listen("127.0.0.1:0") or err { panic err }
    stop = Notify.graceful() or err { panic err }
    server = spawn { Server.serve(@srv, @app, stop) }
    visit("http://127.0.0.1:{srv.port()}")
    stop.inject(SIGTERM) or err { panic err }
    await server or err { panic err }
    @stop.close()
}

/// The counts go to stdout. Times differ from run to run and go to stderr.
measure(url: str, workers: i64, requests: i64) {
    start = monotonic_ns()
    report = load(url, workers, requests, 10000)
    elapsed = monotonic_ns() - start
    print("{requests} requests, {report.errors()} errors, by outcome {report.outcomes}")
    eprint(show(report, elapsed))
}

+main() {
    cmd = Command.new("load")
        .opt("requests", "n", "N", "1000", "requests in total", false).as_int()
        .opt("concurrency", "c", "N", "8", "workers at a time", false).as_int()
        .pos("url", false, "what to GET; without it, a server of its own")
    m = cmd.parse_env() or err { return print(err) }
    workers, requests = m.get_int("concurrency", 8), m.get_int("requests", 1000)
    url = m.pos(0, "")
    if url != "" { return measure(url, workers, requests) }
    app = App.new()
    @app.get("/", |_req| { ok("hello") })
    with_server(app, |own| { measure("{own}/", workers, requests) })
}

test "a percentile is the smallest time that covers enough of the others" {
    rng = Rng.new(5)
    for n in [1, 2, 7, 100, 333] {
        times = (0..n).map(@rng.range(0, 50))
        @times.sort()
        for p in [1.0, 25.0, 50.0, 90.0, 99.0, 100.0] {
            value = percentile(times, p)
            #assert(times.contains(value))
            #assert(len(times.keep(it <= value)) * 100.0 >= p * n)
            #assert(len(times.keep(it < value)) * 100.0 < p * n)
        }
    }
    assert_eq(percentile((1..101).map(it), 99.0), 99)
    assert_eq(percentile([], 50.0), 0)
}
```, ```super
test "buckets hold every time once" {
    assert_eq(buckets([500, 1000, 1999, 2000, 9000]), [[1, 1], [2, 2], [4, 1], [8, 0], [16, 1]])
}

test "the report agrees with what the server counted" {
    hits = shared 0
    app = App.new()
    @app.get("/busy", |_req| {
        @hits += 1
        hits.load() % 4 == 0 ? response(503, "busy", "text/plain") : ok("fine")
    })
    with_server(app, |url| {
        report = load("{url}/busy", 5, 200, 5000)
        assert_eq(hits.load(), 200)
        assert_eq(report.outcomes, {"200": 150, "503": 50})
        assert_eq(report.errors(), 50)
        assert_eq(len(report.times), 200)
        assert_eq(load("{url}/nowhere", 2, 10, 5000).outcomes, {"404": 10})
    })
}

test "workers overlap, and times include the wait" {
    busy, seen = shared 0, chan[i64](100)
    app = App.new()
    @app.get("/slow", |req| {
        takeover(|conn| {
            @busy += 1
            seen.send(busy.load())
            sleep_ms(20)
            @busy -= 1
            @conn.write_response(req, ok("done")) or -1
        })
    })
    with_server(app, |url| {
        report = load("{url}/slow", 6, 30, 5000)
        assert_eq(report.outcomes, {"200": 30})
        #assert(report.times[0] >= 20 * 1000000)
    })
    seen.close()
    peak = 0
    for seen { if it > peak { peak = it } }
    #assert(peak > 1 && peak <= 6)
}
```, ```super
test "no answer is an error, not a time" {
    app = App.new()
    @app.get("/stuck", |_req| { takeover(|_conn| { sleep_ms(300) }) })
    with_server(app, |url| {
        report = load("{url}/stuck", 2, 4, 50)
        assert_eq([report.errors(), len(report.times)], [4, 0])
    })
    srv = Server.listen("127.0.0.1:0") or err { panic err }
    port = srv.port()
    @srv.shutdown()
    report = load("http://127.0.0.1:{port}/", 2, 6, 1000)
    assert_eq([report.errors(), len(report.times)], [6, 0])
}
```,))

=== 41.3 Walkthrough

#prose[*Tickets.* `load` sends the numbers `0..requests` into a channel that is large enough for all of them and closes it. The loop `for _ticket in tickets` ends for each worker when none are left. Nobody has to divide the work beforehand, and a worker with slow answers takes fewer tickets.]

#prose[*Each worker has its own report.* The workers share nothing but the channel. `await` brings the reports back, and `include` adds them up. That way the measuring itself has no lock that could slow it down.]

#prose[*What counts as an error.* `@client.get(url)` returns a response or an error. A status such as 503 is a response: it has a time, and it is counted under `"503"`. A refused connection or a timeout is an error. It is counted under its message and has no time, because adding the length of a timeout to the times of the answers would say nothing about the server. The number of errors in the first line counts both the failures and the answers with a status of 400 or more.]

#prose[*Percentiles.* `percentile(times, 99.0)` is the smallest time that at least 99 percent of all times do not exceed. The test does not repeat the formula. It checks the definition: enough times are at or below the value, and too few are below it.]

#prose[*Doubling buckets.* The histogram has one line for each power of two microseconds. A few lines cover everything from a microsecond to a minute, and the interesting part, the long tail, does not disappear in one large bucket.]

#prose[*Two streams.* `print` writes the counts, which are the same in each run, to standard output. `eprint` writes the times to standard error. A script can check the first and ignore the second.]

=== 41.4 Running it

#recipe[#terminal((```text
$ super run examples/09_http_load_tester/src/main.sr
1000 requests, 0 errors, by outcome {200: 1000}
1000 answers in 292 ms
50% within 2206 us
90% within 3038 us
99% within 4176 us
100% within 6204 us
     1024 us        11 
     2048 us       400 ################
     4096 us       575 #######################
     8192 us        14 
```,))]

#prose[The first line is always the same; the times are from one run and will be different on your machine. A line of the histogram counts the answers below its limit and not below the limit before. For a server of your own, give the options and the address after `--`:]

#recipe[#listing(lang: "bash", (```bash
super run examples/09_http_load_tester/src/main.sr -- -n 5000 -c 20 http://127.0.0.1:8080/
```,))
#terminal((```text
$ super test examples/09_http_load_tester
Finished  examples/09_http_load_tester/src/main.sr: 103 assertion(s) passed
Finished  super test: 103 passed, 0 file(s) failed
```,))]

#prose[Three of the five tests start a server that knows better than the load tester: it counts the requests it gets, it notes how many it has at the same time, or it does not answer at all. The report has to agree with it.]

=== 41.5 Make it yours

+ *A fixed rate.* Send a request every so many milliseconds, whether or not the last answer is in, and measure from the time when the request was due.
+ *Other requests.* Add options for the method and for a body.
+ *By time.* Stop after ten seconds instead of after a number of requests.
+ *Requests per second.* Print it, and compare the numbers for 1, 8 and 64 workers.

=== 41.6 Pitfalls

- A worker that waits for its answer sends less when the server is slow. The times then look better than what users with a fixed rhythm would see. Item 1 above is the cure.
- Do not test a server and draw conclusions while both run on one busy machine. The numbers above are an example of the output and no measurement of the web server.
- An average hides the slow answers. Look at the 99 percent line first.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 42. Project 10 — The Map-Reduce Engine

#prose[Map-reduce is a way to count something in more text than one task should read. Some tasks each count a part of the text (map). The counts are sorted by key, so that all counts of one word end up together (shuffle). Other tasks add them up (reduce). This program counts words and sequences of words in a short story from `assets/`, or in a file of yours.]

=== 42.1 Architecture

- *`words`* cuts a line into words, and *`sequences`* makes every run of `n` words of them.
- *`map_lines`* counts the sequences in its lines and puts each count into the map of the reducer that is responsible for it.
- *`add_up`* adds the maps that belong to one reducer.
- *`count`* starts the tasks and passes the maps around.
- *`top`* sorts the result.

=== 42.2 The complete source

#listing(lang: "super", (```super
// Map-reduce: words and word sequences of a text, counted by parallel tasks
//
// Run:  super run examples/10_mapreduce_kv/src/main.sr              (the story in assets/)
//       super run examples/10_mapreduce_kv/src/main.sr -- FILE
// Test: super test examples/10_mapreduce_kv/

use std.core.str
use std.sec.hash
use std.sys.cli
use std.sys.fs

Story = embed "assets/lighthouse.txt"

/// The words of a line in lower case: runs of letters, digits and apostrophes.
/// Whatever is not ASCII counts as a letter.
+words(line: str) : _ {
    out, word = [], ""
    for c in line.to_lower() + " " {
        if is_ascii_alnum(c) || c == "'" || byte_len(c) > 1 {
            word += c
        } else if word != "" {
            @out.push(word)
            word = ""
        }
    }
    out
}

/// Every `n` words that follow each other in a line.
+sequences(line: str, n: i64) : _ {
    all = words(line)
    (0..len(all) - n + 1).map(all.skip(it).take(n).join(" "))
}

/// Map: count what is in these lines, and sort the counts into one map per reducer. The hash of
/// a key decides, so all mappers send a key to the same reducer.
map_lines(lines: _, n: i64, reducers: i64) : _ {
    shares = (0..reducers).map({})
    for line in lines {
        for key in sequences(line, n) {
            to = fnv1a32(key) % reducers
            shares[to][key] = (shares[to][key] or 0) + 1
        }
    }
    shares
}
```, ```super
/// Reduce: add up what the mappers found for the keys of one reducer.
add_up(shares: _) : _ {
    total = {}
    for share in shares {
        for key in share.keys() { total[key] = (total[key] or 0) + share[key] }
    }
    total
}

/// How often each sequence of `n` words occurs in `text`.
+count(text: str, n: i64, mappers: i64, reducers: i64) : _ {
    all = text.lines()
    size = (len(all) + mappers - 1) / mappers
    mapping = (0..mappers).map(spawn map_lines(all.skip(it * size).take(size), n, reducers))
    mapped = mapping.map(await it)
    // The shuffle: reducer `r` gets share `r` of every mapper.
    reducing = (0..reducers).map(|r| { spawn add_up(mapped.map(it[r])) })
    // No key is in two shares, so nothing is left to add.
    counts = {}
    for task in reducing {
        share = await task
        for key in share.keys() { counts[key] = share[key] }
    }
    counts
}

/// The `k` most frequent, as `[key, count]`; equal counts in alphabetical order.
+top(counts: _, k: i64) : _ {
    pairs = counts.keys().map([it, counts[it]])
    @pairs.sort_by(|a, b| { a[1] == b[1] ? a[0] < b[0] : a[1] > b[1] })
    pairs.take(k)
}

+main() {
    args = cli_args().skip(1)
    text = Story
    if len(args) == 1 { text = fs_read_str(args[0]) or err { return print(err) } }
    for n in 1..4 {
        counts = count(text, n, 4, 3)
        print("sequences of {n}: {counts.values().sum()}, {len(counts.keys())} different")
        for top(counts, 5) { print("  {it[1]}  {it[0]}") }
    }
}

/// The same counts from one loop, one map and no tasks.
plain_count(text: str, n: i64) : _ {
    counts = {}
    for line in text.lines() {
        for key in sequences(line, n) { counts[key] = (counts[key] or 0) + 1 }
    }
    counts
}
```, ```super
test "words are cut and lowered" {
    assert_eq(words("  \"It's 9 o'clock,\" SAID the cat--twice.  "), ["it's", "9", "o'clock", "said", "the", "cat", "twice"])
    assert_eq(words("Déjà vu"), ["déjà", "vu"])
    assert_eq(words(" ... "), [])
}

test "sequences stay inside their line" {
    assert_eq(sequences("a b, c", 2), ["a b", "b c"])
    assert_eq([sequences("a b c", 3), sequences("a b", 3)], [["a b c"], []])
    assert_eq(count("a b\nc d", 2, 2, 2), {"a b": 1, "c d": 1})
}

test "counts of a text put together from known numbers of words" {
    wanted = {the: 40, lamp: 25, sea: 7, one: 1}
    pile = []
    for word in wanted.keys() { for 0..wanted[word] { @pile.push(word) } }
    // Deal them out over seven lines.
    text = (0..7).map(|row| { (row..len(pile)).keep((it - row) % 7 == 0).map(pile[it]).join(" ") }).join("\n")
    assert_eq(count(text, 1, 3, 4), wanted)
}

test "any number of mappers and reducers counts like one loop" {
    for n in 1..4 {
        wanted = plain_count(Story, n)
        for mappers in [1, 2, 7, 40] {
            for reducers in [1, 3, 16] { assert_eq(count(Story, n, mappers, reducers), wanted) }
        }
    }
}

test "a key belongs to one reducer" {
    shares = map_lines(Story.lines(), 1, 5)
    keys = []
    for shares { @keys.extend(it.keys()) }
    different = {}
    for keys { different[it] = true }
    assert_eq(len(keys), len(different.keys()))
    #assert(shares.all(len(it.keys()) > 0))
}

test "the most frequent come first" {
    assert_eq(top({b: 2, a: 2, c: 5, d: 1}, 3), [["c", 5], ["a", 2], ["b", 2]])
    assert_eq(count("", 1, 4, 4), {})
}
```,))

=== 42.3 Walkthrough

#prose[*The text is part of the program.* `embed "assets/lighthouse.txt"` puts the file into the program when it is compiled. The program can run anywhere, and its output is always the same.]

#prose[*What a word is.* `words` goes through the characters of the line and collects letters, digits and apostrophes, so `o'clock` is one word and `cat--twice` is two. The added space at the end closes the last word. A character that takes more than one byte counts as a letter. That is right for `é` and wrong for a long dash.]

#prose[*The hash decides.* `fnv1a32(key) % reducers` gives the number of the reducer. Every mapper computes the same number for the same word without asking anyone. This is what makes the reducers independent: no key is ever in the hands of two of them, and at the end their results only have to be put side by side.]

#prose[*Tasks return values.* There is no shared map and no lock. `spawn map_lines(…)` returns a task, and `await` returns the array of maps. `mapped.map(it[r])` is the shuffle: share `r` of every mapper.]

#prose[*A fixed order for equal counts.* How many mappers and reducers there are decides the order in which the keys arrive in `counts`. `top` sorts equal counts by the alphabet, so the output does not depend on it.]

=== 42.4 Running it

#recipe[#terminal((```text
$ super run examples/10_mapreduce_kv/src/main.sr
sequences of 1: 316, 94 different
  65  the
  17  keeper
  16  and
  11  was
  9  a
sequences of 2: 298, 177 different
  9  old keeper
  9  the old
  8  the young
  8  young keeper
  6  for the
sequences of 3: 280, 218 different
  9  the old keeper
  8  the young keeper
  6  line for the
  5  climbed the stairs
  4  keeper climbed the
```,))]

#prose[Give a file after `--` to count another text.]

#recipe[#terminal((```text
$ super test examples/10_mapreduce_kv
Finished  examples/10_mapreduce_kv/src/main.sr: 47 assertion(s) passed
Finished  super test: 47 passed, 0 file(s) failed
```,))]

#prose[One of the six tests makes a text from known numbers of words, deals them out over seven lines, and wants the numbers back. Another compares 36 combinations of sequence length, mappers and reducers with `plain_count`, a function with one loop, one map and no tasks.]

=== 42.5 Make it yours

+ *A long text.* Count a book, and measure with `std.sys.time` how many mappers are worth it on your machine.
+ *Other keys.* Count the first letters, or the lengths of the words. Only `sequences` has to change.
+ *Sentences.* Let sequences go on over the end of a line, and stop at a full stop. Think about what a mapper does with the first line of its part.
+ *Skip the small words.* Leave out sequences that consist only of `the`, `a` and `of`.

=== 42.6 Pitfalls

- Two tasks must agree about the key. If one mapper kept capital letters, `The` and `the` would go to different reducers and stay two words.
- Splitting by lines is safe here because a sequence never crosses a line. If it could, the parts would have to overlap.
- More tasks than processor cores do not count faster. They only make more maps to add up.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== 43. Four windows that declare `Widget`

#prose[Examples 27 to 30 are programs with a window: a list of todos and three small games. Each window is a struct that declares the trait `Widget`, which has three methods. `paint` returns a drawing as text, one shape per line. `hit` tells whether a point is inside. `measure` tells how wide the thing wants to be. Because a drawing is text, the tests can look at it without opening a window.]

=== 43.1 `examples/27_gui_todo`

#prose[`TodoApp` keeps its list in a SQLite file: `todos.db`, or the file named by the environment variable `TODO_DB`. The first test uses `":memory:"`, a database that is gone when the program ends. `open` creates the table if there is none. `add` refuses an empty title and puts `Title required` into `notice`. `toggle` and `remove` say whether there was such a todo. `set_filter` takes `all`, `open` or `done`, and `shown` asks the database for the matching lines.]

#prose[`screen` builds a tree of `std.gui` controls: a title bar, buttons for the filters, a field, an Add button, a badge with the number of todos, one button for each todo, and a message when `notice` is set. `paint` returns the drawing of this tree. The second test closes the file, opens it again and finds the same list, including a title that contains SQL: the title goes to the database as a parameter, so it stays a title.]

#recipe[#terminal((```text
$ super test examples/27_gui_todo/src/main.sr
Finished  examples/27_gui_todo/src/main.sr: 19 assertion(s) passed
Finished  super test: 19 passed, 0 file(s) failed
```,))]

=== 43.2 `examples/28_gui_breakout`

#prose[`Breakout` has the position of the paddle, the position and speed of the ball, the number of bricks left, and the name of the last sound. `tick` moves the ball. A wall or the paddle turns it around and sets the sound `bounce`. At the top it takes away one brick and sets `break`. `paint` draws the ball and the row of bricks as `Sprite` values, and adds a line such as `sound bounce 80` when there is a sound.]

#recipe[#terminal((```text
$ super test examples/28_gui_breakout/src/main.sr
Finished  examples/28_gui_breakout/src/main.sr: 11 assertion(s) passed
Finished  super test: 11 passed, 0 file(s) failed
```,))]

=== 43.3 `examples/29_gui_invaders`

#prose[`Invaders` has a row of aliens that moves to the right and starts over, a player, and one shot. `fire` starts the shot with the sound `shot`. Each `tick` moves it up, and when it reaches the row, one alien is gone and the sound is `hit`. The row is one sprite, 14 units wide for each alien.]

#recipe[#terminal((```text
$ super test examples/29_gui_invaders/src/main.sr
Finished  examples/29_gui_invaders/src/main.sr: 10 assertion(s) passed
Finished  super test: 10 passed, 0 file(s) failed
```,))]

=== 43.4 `examples/30_gui_snake`

#prose[`Snake` moves its head by `dir_x` and `dir_y` at each `tick`. On the food, `body` grows by one and the sound is `eat`. Outside the field, `alive` becomes false and the sound is `dead`; after that, `tick` changes nothing and returns `dead`.]

#recipe[#terminal((```text
$ super test examples/30_gui_snake/src/main.sr
Finished  examples/30_gui_snake/src/main.sr: 14 assertion(s) passed
Finished  super test: 14 passed, 0 file(s) failed
```,))]

=== 43.5 What the four have in common

#prose[`+Snake: Widget = { … }` makes the compiler check the three methods, as chapter 9 shows for other traits. Everything else, such as `add`, `tick` or `fire`, is an ordinary method, and that is where the rules of the program are. `main` only opens the window, passes on keys and clicks, and shows the drawing until the window closes. So the rules can be tested without a window, and the loop has little in it that could be wrong.]

#prose[The games give their drawing to the window, which paints it. The todo program gives it the description of its controls, and the system shows its own buttons and fields: GTK 4 on Linux, Win32 on Windows, Cocoa on macOS. "Interfaces" in Part III has the details, and the values of `SUPER_GUI`.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

#part-end(5)

= Part VI — Reference

== The example cross-index

#prose[The table lists thirty-two programs from `examples/`. The first ten are the flagship projects of Part V. Of the next ten, 14, 15, 16, 19 and 20 are servers that `main` starts and talks to over a local connection, 17 is a pipeline over log text, and 11, 12, 13 and 18 are short simulations. Programs 21 through 26 are interface programs: two command-line tools, two terminal screens, and two desktop layouts. Programs 27 through 30, walked in Chapter 43, are a sqlite todo desk and three desktop games. Program 32 is a small backend that keeps its data in a database. Program 43 is a compiler for Super, written in Super, that compiles itself. Each one is a *Pod*, described by its `Pod.toml`. Source lives in `src/`, files you embed live in `assets/`, and `super build` writes `target/<profile>/`. `super test examples/21_cli_ledger` and `super run examples/21_cli_ledger` both find `src/main.sr` from the Pod manifest. A type declares a trait inline, in the same place a binding declares its type: `+TodoApp: Widget = { … }`. The compiler checks that declaration with `E0203`.]

#book-table(
  columns: (1fr, 1fr, 1fr, 1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [\#],
  [Directory],
  [What it builds],
  [Library modules],
  [Test blocks],
  [Assertions],
  [01],
  [`01_space_shooter`],
  [Terminal arcade shooter on an ECS world that survives hot reload],
  [`std.game.ecs`, `std.math.rand`, `std.tui`, `std.cli.cmd`],
  [8],
  [274],
  [02],
  [`02_task_api`],
  [Four-module task API: SQLite, Argon2id hashes, signed tokens],
  [`std.net.http`, `std.db.sqlite`, `std.sec.jwt`, `std.sec.crypto`, `std.cli.cmd`],
  [12],
  [67],
  [03],
  [`03_log_analyzer`],
  [A million log lines counted by sixteen workers],
  [`std.core.str`, `std.math.rand`, `std.io.fs`, `std.cli.cmd`],
  [4],
  [40],
  [04],
  [`04_roguelike_dungeon`],
  [BSP rooms, lines of sight, rats that hunt with A\\\*],
  [`std.game.ai`, `std.math.rand`, `std.tui`, `std.cli.cmd`],
  [10],
  [8497],
  [05],
  [`05_tower_defense`],
  [50 000 creeps, towers that aim through a spatial grid, shells, gold],
  [`std.math.noise`, `std.math.rand`, `std.cli.cmd`],
  [8],
  [6715],
  [06],
  [`06_physics_sandbox`],
  [Discs with bounce, friction and spin, a quadtree, parallel integration],
  [`std.math.core`, `std.math.rand`],
  [8],
  [1262],
  [07],
  [`07_realtime_chat_broker`],
  [Chat server: rooms over WebSocket, presence, heartbeats, a limit for slow clients],
  [`std.net.http`, `std.net.ws`, `std.fmt.json`, `std.sys.cli`, `std.sys.signal`, `std.sys.time`],
  [6],
  [22],
  [08],
  [`08_kv_cache_engine`],
  [Cache with one task per shard, expiry, a size bound and write-behind to Redis],
  [`std.db.redis`, `std.sec.hash`, `std.math.rand`, `std.sys.env`, `std.sys.time`],
  [7],
  [3296 (3299 with a Redis)],
  [09],
  [`09_http_load_tester`],
  [HTTP load tester with measured latencies, percentiles and a histogram],
  [`std.net.http`, `std.cli.cmd`, `std.core.str`, `std.io.stdio`, `std.math.core`, `std.math.rand`, `std.sys.signal`, `std.sys.time`],
  [5],
  [103],
  [10],
  [`10_mapreduce_kv`],
  [Counts words and word sequences of a text with mappers and reducers],
  [`std.core.str`, `std.sec.hash`, `std.sys.cli`, `std.sys.fs`],
  [6],
  [47],
  [11],
  [`11_voxel_raycast`],
  [Rays that walk through a voxel grid in short steps, scan lines in parallel],
  [`std.math.core`],
  [1],
  [2],
  [12],
  [`12_boids_flocking`],
  [Fixed-capacity flocking with speed limiting],
  [`std.math.core`],
  [1],
  [1],
  [13],
  [`13_multiplayer_tick`],
  [Authoritative 60 Hz fixed-timestep server skeleton],
  [`std.math.core`],
  [3],
  [8],
  [14],
  [`14_tcp_message_broker`],
  [Message broker over TCP: length-prefixed binary frames, topics],
  [`std.net.tcp`, `std.io.socket`, `std.core.bytes`, `std.core.str`, `std.sys.cli`, `std.sys.signal`],
  [5],
  [40],
  [15],
  [`15_http_radix_framework`],
  [HTTP router on a radix tree with parameters, wildcards, 404 and 405],
  [`std.net.http`, `std.core.str`, `std.math.rand`, `std.sys.cli`, `std.sys.signal`],
  [4],
  [1854],
  [16],
  [`16_resp_lru_cache`],
  [Cache server that speaks RESP, with a hash index and a linked list for O(1) eviction],
  [`std.net.tcp`, `std.db.redis`, `std.core.bytes`, `std.core.str`, `std.math.rand`, `std.sys.cli`, `std.sys.signal`, `std.sys.time`],
  [5],
  [3183],
  [17],
  [`17_log_ingest_pipeline`],
  [Log pipeline: blocks of text, workers that parse and count, bounded memory],
  [`std.core.str`, `std.io.stdio`, `std.sys.cli`],
  [3],
  [25],
  [18],
  [`18_rigidbody_sandbox`],
  [Fixed-timestep structure-of-arrays rigid bodies and contacts],
  [`std.game.physics2d`, `std.math.core`],
  [4],
  [7],
  [19],
  [`19_ws_multiroom_chat`],
  [Chat in many rooms over one WebSocket, with numbered messages and replay],
  [`std.net.http`, `std.net.ws`, `std.core.bytes`, `std.sys.cli`, `std.sys.signal`],
  [4],
  [145],
  [20],
  [`20_game_server_ws_sync`],
  [Game server: 60 steps a second, snapshots over WebSocket, prediction in the client],
  [`std.net.http`, `std.net.ws`, `std.core.bytes`, `std.core.str`, `std.math.rand`, `std.sys.cli`, `std.sys.signal`, `std.sys.time`],
  [5],
  [628],
  [21],
  [`21_cli_ledger`],
  [Account ledger. `discount` is a method; the book parses the command],
  [`std.cli.cmd`],
  [3],
  [9],
  [22],
  [`22_cli_ship`],
  [Release planner. `Release.tag` and `Ship.plan` read flags and a subcommand],
  [`std.cli.cmd`],
  [3],
  [10],
  [23],
  [`23_tui_ops`],
  [Operations board. Each service names its status; the board only draws],
  [`std.tui`],
  [2],
  [8],
  [24],
  [`24_tui_inbox`],
  [Inbox. A note builds its title; the screen shows the selected note],
  [`std.tui`],
  [2],
  [6],
  [25],
  [`25_gui_studio`],
  [Recording desk. A take captions itself; the window paints the controls],
  [`std.gui`],
  [4],
  [10],
  [26],
  [`26_gui_atlas`],
  [Coastal atlas. A pin captions itself and knows which pins are near],
  [`std.gui`],
  [2],
  [7],
  [27],
  [`27_gui_todo`],
  [Todo desk. Rows live in a SQLite file; the window declares `Widget`],
  [`std.gui`, `std.db.sqlite`],
  [3],
  [19],
  [28],
  [`28_gui_breakout`],
  [Breakout. A sprite ball, bricks, and bounce cues],
  [`std.game.fx`],
  [2],
  [11],
  [29],
  [`29_gui_invaders`],
  [Invaders. Stepping aliens, a shot, and a hit cue],
  [`std.game.fx`],
  [2],
  [10],
  [30],
  [`30_gui_snake`],
  [Snake. Eating grows the body; a wall ends the run],
  [`std.game.fx`],
  [2],
  [14],
  [32],
  [`32_notes_api`],
  [Notes API on a SQLite file, or on PostgreSQL through `DATABASE_URL`, with migrations],
  [`std.net.http`, `std.db.sqlite`, `std.db.postgres`, `std.db.migrate`],
  [2],
  [12 (22 with a PostgreSQL)],
  [43],
  [`43_super_in_super`],
  [A compiler from Super to C, written in Super, that compiles itself],
  [`std.core.str`, `std.sys.fs`, `std.sys.proc`],
  [19],
  [326],
)

#prose[Every program in the table passes `super test`. The interface programs call methods on the value (`@acct.discount(10.0)`, `api.status()`, `rel.tag()`), and the command, screen, or window is another value that asks them.]

=== How to choose where to start

- *Learning the language:* read 11 (one function, one test), then 12 and 13.
- *Backend work:* 02 first, then 32 (migrations and PostgreSQL), 15 (routing) and 16 (caching), and 09 for load.
- *Game work:* 01, then 13 (fixed timestep), 18 (physics), 20 (netcode), and 28–30 for a window, sprites, and sound cues.
- *Protocols:* 14 (binary frames over TCP), 16 (RESP), and 07, 19 and 20 (WebSocket).
- *Data pipelines:* 03 and 17, then 10.
- *Interfaces:* 21 and 22 for the command line, 23 and 24 for the terminal, 25 and 26 for a window, and 27 for a sqlite desk that declares `Widget`.

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== Laws and proofs

#prose[A test says what one call returns. A *law* says what every call returns, and `super verify` tries to show that this is so. Take a program `bank.sr`:]

#recipe[#listing(lang: "super", (```super
// bank.sr
+Account = {
    id: i64
    balance: i64
}

+transfer(@src: Account, @dst: Account, amount: i64) : bool {
    if amount < 0 || src.balance < amount { return false }
    src.balance -= amount
    dst.balance += amount
    true
}
```,))]

#prose[Its laws are in `bank.law.sr` beside it. `super verify` finds that file by itself, and the laws can use everything in the program without a `use`:]

#recipe[#listing(lang: "super", (```super
// bank.law.sr, next to bank.sr
#law("a transfer neither creates nor destroys money")
transfer_keeps_total(src: Account, dst: Account, amount: i64) {
    from, to = src, dst
    transfer(@from, @to, amount)
    #assert(from.balance + to.balance == src.balance + dst.balance)
}

#law("an empty account cannot pay")
empty_cannot_pay() {
    from, to = Account{id: 1, balance: 0}, Account{id: 2, balance: 5}
    #assert(!transfer(@from, @to, 1))
}

#law("a text in brackets is two bytes longer")
brackets_add_two(s: str) {
    #assert(len("[{s}]") == len(s) + 2)
}
```,))]

#prose[A law is a function whose parameters stand for all values of their types. Every `#assert` that it reaches must hold.]

#recipe[#terminal((```text
proved    transfer_keeps_total — holds for all inputs: the negation is unsatisfiable
checked   empty_cannot_pay — executed; 1 assertion(s) held
bounded   brackets_add_two — holds for all inputs with ASCII texts of up to 4 characters; beyond that, held on 256 of 256 samples (s: str); not proved because it depends on text built from an input, which has no bitvector encoding
super verify: 1 proved, 1 checked, 1 bounded, 0 tested, 0 falsified, 0 unproved (3 laws, 0 proofs, solver auto)
```,))]

=== The six outcomes

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Outcome],
  [What it tells you],
  [`proved`],
  [The law holds for all inputs],
  [`checked`],
  [The law has no parameters. It ran once, and its assertions held. If it asks the clock or for random bytes, it is `tested`],
  [`bounded`],
  [The law holds for all inputs whose arrays and ASCII texts have at most the length that is shown. Longer ones were only tried],
  [`tested`],
  [The law held for the inputs that were tried. This is evidence, not a proof],
  [`falsified`],
  [It does not hold. The report prints inputs that break it (*E0502*)],
  [`unproved`],
  [Nothing is known, and the report says why (*E0503*)],
)

#prose[With one of the last two, the command ends with status 1. With `--require-proved`, `bounded` and `tested` are not enough either.]

#prose[Say somebody writes `src.balance + 1 < amount` in `transfer`, so that an account can go below zero. The total is still right, but the second law notices:]

#recipe[#terminal((```text
falsified empty_cannot_pay — law `empty_cannot_pay` falsified (E0502); assertion failed: 12:5; #assert(!transfer(@from, @to, 1)); !transfer(@from, @to, 1) = false
```,))]

#prose[`super verify` first runs the law with unknown inputs and tries to show that no input breaks an assertion. This works for integers, floats, `bool`, and structs, sum types and arrays of a known length made of them. Arrays and texts can have any length, so it does the same for all of them up to four elements or ASCII characters. Most mistakes show with short ones. Beyond that, and for calls of the runtime that it cannot look into, the law runs in the VM with inputs made up for the purpose: 256 that meet its conditions. They can be of every type that holds data, also lists, maps and trees. In all cases the law runs the code of your program, with the same rules: integers wrap around, and a division by zero or an index out of range is a failure.]

#prose[A condition narrows a law down. Inputs that do not meet it are not part of the law:]

#recipe[#listing(lang: "super", (```super
#law("halving and doubling an even number gives it back")
half_twice(n: i64) {
    ensure n % 2 == 0 else { return }
    #assert((n / 2) * 2 == n)
}
```,))]

#prose[A parameter whose type has a condition (chapter 15) brings it along. A law about a `Month` is a law about the numbers from 1 to 12, and needs no `ensure` for that.]

=== Contracts

#prose[Often the law is about one function: what it expects, and what it promises. Then you can write it on the function itself:]

#listing(lang: "super", (```super
+Account = {
    id: i64
    balance: i64 = 0

    #requires(amount > 0 && amount <= self.balance)
    #ensures(self.balance == old_self.balance - amount)
    #ensures(result == self.balance)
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

#ensures(result >= 0 && result <= 100)
percent(part: i64, whole: i64) : i64 {
    if whole == 0 { return 0 }
    limit(part * 100 / whole, 0, 100)
}
```,))

#prose[`result` is what the function returns. For a parameter with `@`, its name is the value after the call, and `old_` in front of it gives the value before.]

#prose[`super verify` turns every `#ensures` into a law:]

#recipe[#terminal((```text
proved    Account.withdraw.contract — holds for all inputs, by rewriting
proved    limit.contract — holds for all inputs: the negation is unsatisfiable
proved    percent.contract — holds for all inputs: the negation is unsatisfiable
```,))]

#prose[`#requires` is a duty of the caller. It is checked at every call, also in a release build:]

#recipe[#terminal((```text
error: panic: withdraw: requires(amount > 0 && amount <= self.balance) is false
```,))]

#prose[A panic is a failure in a law as well. If `percent` could call `limit` with its limits the wrong way round, `percent.contract` would be `falsified`, with the numbers that lead there. So the checks at run time stay as a safety net, and the contracts of the callers show that they never strike.]

#prose[`#ensures` costs nothing when the program runs. It is not checked then.]

#prose[On a function with type parameters, `#ensures` is decided for `i64`. For another type, write a law about it.]

=== Laws that can fail

#prose[A law guards only the functions that it calls. A law that repeats the code, or says `x == x`, passes whatever happens to the program. Useful laws are]

- round trips: reading what was written gives the same value;
- sums and limits that must not change;
- known results, such as the published test values of a hash function;
- what happens with wrong input.

#prose[To see whether a law is any good, break the program on purpose, as above, and run it again.]

=== Proofs

#prose[When a law is too hard to decide in one step, a `#proof` gives intermediate steps. This one belongs to a law in `sums.law.sr`:]

#recipe[#listing(lang: "super", (```super
// sums.law.sr
#law("the order of two numbers does not matter")
add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}
```,))
#listing(lang: "super", (```super
// sums.proof.sr, next to sums.law.sr
#proof(add_comm)
prove_add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}
```,))
#terminal((```text
$ super verify sums.law.sr
proved    add_comm — holds for all inputs, by rewriting [1 lemma(s)]
```,))]

#prose[Every `#assert` in a proof must be proved itself. Then the law may use it. The law is still checked, so a wrong proof cannot make a false law pass.]

#prose[Laws are in files that end in `.law.sr`, proofs in files that end in `.proof.sr`. The idea behind the two files is that people decide what must hold, and an assistant may write the proofs and the code. If `super verify` finds a counterexample, the code is wrong until a person decides that the law is.]

=== Every day

#recipe[#listing(lang: "bash", (```bash
super verify                   # or: super v
super verify --require-proved
super verify --locked-laws     # on the build server
super verify --json            # for other programs
```,))]

#prose[In a Pod, `super verify` writes a fingerprint of every law into `laws.lock`. With `--locked-laws` it writes nothing and fails when a law, or a helper function in the same law file, no longer matches. So nobody can weaken a law unnoticed.]

#prose[`--timeout MS` limits the time for one law; without it, 10 seconds. In `Pod.toml`:]

#recipe[#listing(lang: "toml", (```toml
[verify]
require-on-release = true
```,))]

#prose[makes `super build --release` and `super install` stop when a law fails.]

#prose[Laws and proofs are only for `super verify`. They are not part of any program that you build.]

=== What a proof does not cover

#prose[`proved` relies on the compiler to bytecode, on the VM and on the verifier itself. `checked`, `bounded` and `tested` rely on the runtime functions that the law calls as well. No outcome says anything about the C compiler, or about floats in the `fast` profile. `SPECIFICATION.md`, section 7.1, has the full list.]

== Appendix A — The `super` Command-Line Reference

#prose[`super` is one program that creates packages, checks, runs, tests, builds, formats and documents them. `super help` lists the commands, and `super help build` explains one of them with all its options.]

=== A.1 The command map

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Command],
  [What it does],
  [`super new NAME`],
  [Creates a Pod in a new directory (`--bin`, `--lib` or `--macro`)],
  [`super init`],
  [Makes the current directory a Pod],
  [`super run [FILE] [-- ARGS]` (`r`)],
  [Runs a program in the VM. `--watch` reloads it on every change, `--jit` runs a native build of it],
  [`super check [FILE]` (`c`)],
  [Reports mistakes without running anything],
  [`super test [PATH]`],
  [Runs the `test` blocks of a file or directory. `--native` compiles them to C first; `-f`, `--failed`, `--list` and `--slowest` choose and measure tests],
  [`super verify [FILE]` (`v`)],
  [Checks the laws (see "Laws and proofs")],
  [`super build [FILE]` (`b`)],
  [Builds a native program],
  [`super emit-c [FILE]`],
  [Writes the C of a program and does not compile it],
  [`super targets` (`triples`)],
  [Lists the systems for which `super build` can build],
  [`super fmt [PATHS]`],
  [Formats source files. `--check` only lists the files that would change],
  [`super lint [PATHS]`],
  [Looks for names and habits that make code harder to read],
  [`super doc [PATH]`],
  [Prints the `///` comments as Markdown],
  [`super add`, `super remove`],
  [Adds or removes a dependency in `Pod.toml`],
  [`super fetch`, `super update`],
  [Gets the dependencies and writes `Pod.lock`],
  [`super vendor`],
  [Copies the dependencies into `vendor/`],
  [`super pod pack`, `extract`, `verify`],
  [Writes and reads a `.pod` archive],
  [`super publish`],
  [Copies the Pod into the registry on your disk (`~/.super/registry`)],
  [`super install [PATH]` (`i`)],
  [Builds for release and puts the program on your `PATH`],
  [`super uninstall [NAME]` (`u`)],
  [Removes a program that `super install` put there],
  [`super list` (`installed`), `super which [NAME]`],
  [Shows the installed programs, or where one is],
  [`super clean [PATH]`],
  [Removes what was built],
  [`super disasm FILE`],
  [Prints the bytecode. `--jit` adds the machine code of the JIT],
  [`super bindgen FILE --out HEADER`],
  [Writes a C header for the exported functions],
  [`super completions SHELL`],
  [Prints a completion script for `bash`, `elvish`, `fish`, `powershell` or `zsh`],
  [`super lsp`],
  [The language server for editors],
  [`super mcp`],
  [A knowledge server for coding agents],
  [`super bench`],
  [Times two programs, in the VM and as native code],
)

#prose[`super --version` prints `super 0.1.0`.]

#prose[`run`, `check`, `verify`, `build` and `emit-c` work without a file name inside a Pod: they look for `Pod.toml` in this directory and those above it, get the dependencies, and take the entry file of the Pod.]

=== A.2 `new` and `init`

#recipe[#listing(lang: "bash", (```bash
super new hello
cd hello
super run
```,))]

#prose[This prints `Hello from Super!`. `super new` has created:]

#recipe[#terminal((```text
hello/
  Pod.toml
  .gitignore
  assets/
  src/
    main.sr
```,))]

#prose[A library (`--lib`) has `src/lib.sr` instead of `src/main.sr`, and a library of compile-time code (`--macro`) has `src/macros.sr`. `assets/` is for files that the program includes with `embed`. `.gitignore` excludes `target/` and `vendor/`.]

#prose[`super init` does the same in the current directory, with the same options.]

#prose[`Pod.toml` starts like this:]

#recipe[#listing(lang: "toml", (```toml
[pod]
name = "hello"
version = "0.1.0"
kind = "bin"

[build]
profile = "dev"
backend = "c23"
mode = "aot"
```,))]

#prose[After that come the settings of the five profiles (A.4), and sections for laws, features and dependencies.]

=== A.3 `check`, `test` and `run`

#prose[`super check` finds all mistakes that the compiler can find without running the program. Then it hands the C that `super build` would compile to the C compiler for a syntax check. Editors show the same messages through `super lsp`.]

#prose[`super test` takes a file or a directory; without either it takes the current directory. It runs every `test` block it finds and prints a line for each file and one at the end:]

#recipe[#terminal((```text
Finished  ./main.sr: 19 assertion(s) passed
Finished  super test: 19 passed, 0 file(s) failed
```,))]

#prose[The first number counts assertions, the second one files. When an assertion fails, its test ends with the values, the place and the name of the test, and the next one runs. A file that does not compile counts as failed. The exit status is 0 only when no file failed.]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Option],
  [Runs],
  [`-f TEXT`, `--filter TEXT`],
  [the tests whose name contains the text],
  [`--failed`],
  [the tests that failed the last time under this path],
  [`--list`],
  [none, and names them],
  [`--slowest N`],
  [all, and shows the N that took the longest],
)

#prose[`super test --native` compiles the tests to C with the `test` profile and runs that, which is worth doing before you ship a native program.]

#prose[`super run` runs the program in the VM, which compiles hot code while it runs (chapter 15). What follows `--` goes to the program:]

#recipe[#listing(lang: "bash", (```bash
super run src/main.sr -- report --month 5
```,))]

#prose[With `--watch` the command stays, and gives the running program its new code whenever a source file changes; `state` keeps its values. With `--jit` it builds a native program through C, keeps it for the next time, and runs it. In spite of the name, this has nothing to do with the JIT of the VM, which needs no option. The rows called "SuperJit" in the benchmark tables were measured with `super run --jit`.]

=== A.4 `build`

#recipe[#listing(lang: "bash", (```bash
super build                                  # the Pod, profile dev
super build -r                               # the Pod, profile release
super build -r src/main.sr -o dist/app       # one file, and where to put the result
super build --target aarch64-unknown-linux-gnu
```,))]

#prose[`super build` translates the program to C and calls the C compiler, `cc` unless you choose another one. GCC works from version 13 on and Clang from version 18 on, which includes the one of Xcode 16.3; Super asks the compiler which of the two it is and picks the options that it knows. The result of a Pod goes to `target/<profile>/<name>`, that of a file outside a Pod to `target/<file name>`, unless `-o` says otherwise. With `--target` it goes to `target/<triple>/<profile>/`.]

#prose[The last line of the output names the form of the program:]

- `[aot c23]`: C, linked with the runtime library where the program needs it, for example for a database or HTTPS;
- `[vm: …]`: the program uses channels, `shared` cells or tasks that wait for input or output. These need the scheduler of the VM, so the file contains the VM and the bytecode. The line gives the reason. The program is still one file that runs without `super`.

#prose[A profile is a set of compiler options:]

#book-table(
  columns: (1fr, 1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Profile],
  [How to ask for it],
  [Options for the C compiler],
  [Tests],
  [`dev`],
  [nothing, or `-d`],
  [`-O0 -g`],
  [kept],
  [`test`],
  [`super test --native`, `--profile test`],
  [`-O2 -g -march=native`],
  [kept],
  [`release`],
  [`-r`],
  [`-O3 -flto -march=native -funroll-loops -fomit-frame-pointer -s` and a few more],
  [removed],
  [`size`],
  [`--profile size`],
  [`-Os -flto -s`, and unused sections are removed],
  [removed],
  [`fast`],
  [`--profile fast`],
  [`release` plus `-ffast-math`],
  [removed],
)

#prose[`release` is the fastest profile whose floats give the same results as the VM. In `fast`, the C compiler may reorder additions and assume that there is no NaN and no infinity.]

#prose[`-march=native` means: for the processor of this machine. For a program that runs on other machines, add `--target-cpu generic`.]

#prose[`[build] profile` in `Pod.toml` changes the default, `[profile.release]` changes the settings of one profile, and an option on the command line wins over both. `-r` cannot be combined with `-d` or `--profile`.]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Option],
  [Meaning],
  [`-r`, `--release`; `-d`, `--debug`, `--dev`],
  [The profile `release` or `dev`],
  [`--profile NAME`],
  [`dev`, `test`, `release`, `size` or `fast`],
  [`-O LEVEL`, `--opt LEVEL`],
  [`0`, `1`, `2`, `3`, `s`, `z`, `g` or `fast`],
  [`--lto MODE`],
  [`off`, `thin` or `fat`; without a mode, `thin`],
  [`-s`, `--strip`; `--no-strip`],
  [Remove or keep the symbols],
  [`-g`, `--debug-info`],
  [Debug information for the C compiler],
  [`--fast-math`, `--no-fast-math`],
  [Floats without or with the exact rules],
  [`--target TRIPLE`],
  [Another system; `super targets` lists them],
  [`--target-cpu CPU`, `--march CPU`],
  [`native`, `generic` or the name of a processor],
  [`--static`, `--no-static`],
  [Link the C library into the program, or not],
  [`--shared`],
  [Build a shared library],
  [`--link-arg ARG`],
  [One more argument for the linker; can be repeated],
  [`--features LIST`, `--all-features`, `--no-default-features`],
  [Which features of the Pod are on],
  [`-o PATH`, `--out PATH`],
  [Where the result goes],
  [`--cc-bin BIN`],
  [The C compiler to call],
  [`--std STD`],
  [The C standard (`c23` unless you change it)],
  [`--emit-c`, `--out-c PATH`],
  [Write the C and stop; the path for the C file],
  [`--keep-c`, `--no-keep-c`],
  [Keep the C files next to the result, or delete them],
  [`--codegen-units MODE`],
  [`incremental` (several C files) or `single` (one)],
  [`--outline-stmt-threshold N`],
  [Split C functions longer than `N` statements; `0` never does],
  [`--mode MODE`],
  [`aot` for a native program, `bytecode` for a file that `super run` can run],
  [`--backend NAME`],
  [`c23` or `vm`],
  [`--c`, `--c23`, `--cc`],
  [Ask for what `super build` does anyway; kept for older scripts],
)

#prose[`jit` is accepted for `--mode` and `--backend` too, and means a native program.]

#prose[\> *Compare the two.* The VM and the native program are meant to print the same thing. Before you ship, run both on the same input and compare. If they differ and the profile is not `fast`, you have found a bug in Super: please report it with the program.]

=== A.5 `install`, `uninstall`, `list`, `which` and `clean`

#prose[`super install` builds the Pod in the `release` profile and copies the program to a directory of yours:]

#recipe[#listing(lang: "bash", (```bash
super install
hello
super which
super uninstall
```,))]

#prose[It takes the first of these: `--bin-dir DIR`; the environment variable `SUPER_INSTALL_DIR`; whichever of `~/.local/bin`, `~/bin` and `~/.cargo/bin` is on your `PATH`; and otherwise `~/.local/bin`, which it creates and adds to the `PATH` for new terminals. Installing again replaces the old version. A file that Super did not put there is replaced only with `--force`.]

#prose[`super list` prints name, version, program and Pod of everything installed. `super which hello` prints the path and nothing else. `super uninstall` removes the program.]

#prose[`super clean` removes `target/`. `-d` removes only the debug builds and `-r` only the release builds.]

#prose[In a workspace, `install`, `test` and `clean` work on all members. Libraries are not installed.]

#recipe[#listing(lang: "toml", (```toml
[workspace]
members = ["app", "tool"]
```,))]

=== A.6 `fmt` and `lint`

#prose[`super fmt` indents by four spaces for each open brace and removes extra blank lines. Formatting a file twice changes nothing the second time. In a build on a server, use `super fmt --check .`, which changes nothing and ends with status 1 when a file needs formatting. `super fmt -` reads a program from standard input and writes it to standard output.]

#prose[`super lint` knows eight rules:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Rule],
  [What it reports],
  [S001 naming],
  [types and variants are UpperCamelCase; functions, fields, and params are snake\_case],
  [S002 stutter],
  [an exported name repeats its module name],
  [S003 unused],
  [a private item is never referenced in its module],
  [S004 shadowing],
  [a closure parameter or loop/pattern binding hides an enclosing local],
  [S005 missing-law],
  [a public stdlib module declares no `#law`],
  [S006 needless-mut],
  [an `@` parameter or receiver is never mutated],
  [S007 redundant-plus],
  [`+` on a struct member is redundant (members are public by default)],
  [S008 redundant-pun],
  [`name: name` in a struct or record literal can be punned to `name`],
)

#prose[`super lint --fix` corrects S007 and S008 by itself. A `[lint]` table in `Pod.toml`, or in the file after `--config`, changes the rules for a project.]

=== A.7 `doc`

#prose[`super doc` prints the comments that start with `///` above exported declarations. From this file, `numbers.sr`:]

#recipe[#listing(lang: "super", (```super
/// Doubles a number.
+twice(x: i64) : i64 => x * 2

test "twice" {
    assert_eq(twice(4), 8)
}
```,))]

#prose[it makes:]

#recipe[#listing(lang: "markdown", (```markdown
# API documentation

## `numbers.sr`

### `twice(x: i64) : i64 => x * 2`

Doubles a number.
```,))]

=== A.8 Dependencies

#prose[A dependency is a directory, a Git repository, or a version from the registry on your disk.]

#recipe[#listing(lang: "bash", (```bash
super add ../textkit
super add github:acme/router@v1.4.0
super add https://github.com/acme/codec.git
```,))]

#prose[The first command writes this into `Pod.toml`:]

#recipe[#listing(lang: "toml", (```toml
[dependencies.textkit]
path = "../textkit"
```,))]

#prose[For a version from the registry, write `textkit = "0.1.0"` under `[dependencies]`.]

#prose[`super add` and `super remove` write `Pod.toml` anew, and comments in it are lost. If you want to keep them, edit the file by hand.]

#prose[`super fetch` gets the dependencies, and their dependencies, and writes `Pod.lock`:]

#recipe[#listing(lang: "toml", (```toml
version = 1

[[package]]
name = "textkit"
source = "path+../textkit"
```,))]

#prose[For a Git repository the entry has the commit too, and later calls use exactly that commit. `super update` looks for newer ones. Commit `Pod.lock` for a program. `super vendor` copies all dependencies into `vendor/`.]

#prose[`super pod pack` writes the Pod into one compressed file, `target/<name>-<version>.pod`, after it has tested the unpacked copy. `super publish` copies the Pod into `~/.super/registry`, from where your other projects can use it by version. There is no registry on the internet yet.]

=== A.9 `disasm`, `bindgen` and `bench`

#prose[`super disasm FILE` prints the bytecode after optimization, one function after another. With `--jit` it adds the machine code and says for each remaining function what keeps it in the VM. It is the quickest way to learn why a loop is not compiled.]

#prose[`super bindgen FILE --out numbers.h` writes a C header for a C or C++ program that contains the Super engine (`super.h`); see `examples/interop_c`. It has the exported constants, the structs and sums as C types, and a typed function for each exported function:]

#recipe[#listing(lang: "c", (```c
int64_t half = 0;
if (super_numbers_half(engine, 7, &half) != 0) {
    puts(super_last_error(engine)); /* 7 is odd */
}
```,))]

#prose[Numbers, bools, texts, structs and sums cross by value. A text that Super returns is valid until the next call of that engine, and `none` is `NULL`. A function with a list, a map or a function value in its signature gets a comment instead; share numbers in bulk with `super_bind_slice_ex`. A number that does not fit the C type, such as 300 for a `u8`, is an error of the call. A host function may call Super functions itself.]

#prose[`super bench` compiles and times two Super programs, a loop over 100,000 moving entities and orders sent to an HTTP server as JSON, in the VM and as native code. It tells you nothing about your own program; for that, measure a release build.]

=== A.10 Shells, editors and agents

#recipe[#listing(lang: "bash", (```bash
super completions bash > ~/.local/share/bash-completion/completions/super
super completions zsh  > ~/.zfunc/_super
super completions fish > ~/.config/fish/completions/super.fish
```,))]

#prose[`super lsp` talks to an editor over standard input and output. It shows mistakes while you type, types and documentation under the pointer, completion, parameter help and inlay hints; it formats, and colors names by their meaning. It finds the definition and all uses of a name in every file of the Pod, and renames them together, inside texts and in the files with laws too. When a new name would break the program, it refuses and says why. Fields, methods and variants cannot be renamed yet. `editors/README.md` shows the setup for VS Code, Zed, Neovim and Helix.]

#prose[`super mcp` is for coding agents that speak the Model Context Protocol. Register the command `super` with the argument `mcp`. The agent can then search the language features, the examples and the standard library, and run `super verify`.]

=== A.11 Environment variables

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Variable],
  [Effect],
  [`SUPER_HOME`],
  [Where Super keeps its library, cache and registry (`~/.super`)],
  [`SUPER_STD`, `SUPER_STDLIB`],
  [Use the standard library in this directory],
  [`SUPER_JIT=off`],
  [The VM compiles nothing],
  [`SUPER_JIT_THRESHOLD=N`],
  [The VM compiles after `N` calls or rounds],
  [`SUPER_DENY_UNUSED=1`],
  [Unused variables and parameters are errors in every command],
  [`SUPER_INSTALL_DIR`],
  [Where `super install` puts programs],
  [`SUPER_DATA_DIR`],
  [Where the list of installed programs is],
  [`SUPER_GUI`],
  [Which kind of window a program opens (Part III)],
  [`NO_COLOR`, `FORCE_COLOR`],
  [Messages without or with colors],
)

=== A.12 A release script

#prose[This script stops at the first failure:]

#recipe[#listing(lang: "bash", (```bash
#!/usr/bin/env bash
set -euo pipefail

super fmt --check .
super check
super verify
super test .
super test --native .
super build --release -o dist/app

diff <(super run) <(./dist/app)
```,))]

#prose[The last line compares what the VM and the native program print.]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== Appendix B — Diagnostic Codes E0001 to E0505

#prose[Every message of the compiler has a code that never changes its meaning, so you can search for it. A message has five parts: the code and the text, the file with line and column, the source line, carets under the place, and often a `help:` line with a suggestion. Fix the first message first; later ones are often consequences of it.]

#book-table(
  columns: (1fr, 1fr, 1fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Code],
  [About],
  [Meaning],
  [E0001],
  [Syntax],
  [The text is not a Super program at this place; also a `use` of a module that does not exist],
  [E0101],
  [Name],
  [Undefined name or type, or a method that the type of the value does not have],
  [E0102],
  [Module],
  [`module.name` without the `use` for the module, or a bare name that two imported modules export],
  [E0103],
  [Member],
  [Unknown field],
  [E0104],
  [Visibility],
  [A private field, function, constant or type is used outside its module],
  [E0201],
  [Type],
  [Two known types that do not fit; a wrong number of arguments; a missing field; a path without the declared result; a constant that breaks the condition of its type],
  [E0202],
  [Type],
  [A value that may be absent (`T?`, `T!`) where a `T` is needed; a `when` that does not cover all variants],
  [E0203],
  [Trait],
  [A type declares a trait and does not satisfy it; a generic function or type is used, and nothing shows for which type],
  [E0204],
  [Trait],
  [A method looks like that of a language trait, but the type does not declare the trait],
  [E0205],
  [Functions],
  [The argument types do not decide which of several functions of one name is meant],
  [E0206],
  [Name],
  [A name is defined twice: two functions with the same parameter types, two types, values, fields, variants, parameters, or entries of a literal],
  [E0301],
  [Mutation],
  [`@` is missing where a value is changed in place],
  [E0302],
  [Tasks],
  [Two tasks of one `scope` get `@` access to the same variable, or a task changes a `state`],
  [E0303],
  [Unused],
  [A local variable is never read],
  [E0304],
  [Unused],
  [A parameter is never read],
  [E0305],
  [Unused],
  [An import is never used],
  [E0306],
  [Mutation],
  [A change that would be lost: to a captured copy, or to the list of a `for @` loop],
  [E0307],
  [Type],
  [The error of a call that may fail is ignored (warning)],
  [E0401],
  [Lifetime],
  [A function returns or stores the place of a `state`],
  [E0501],
  [Compile time],
  [A `#` check or compile-time code failed],
  [E0502],
  [Laws],
  [`super verify` found inputs that break a `#law`],
  [E0503],
  [Laws],
  [A law could not be established, or a `#proof` is not one],
  [E0504],
  [Benchmarks],
  [A program of Super's own benchmark suite uses `host`],
  [E0505],
  [Benchmarks],
  [The runtime of Super has a function made for one benchmark],
  [T001 to T004],
  [Templates],
  [Mistakes in a template of `std.html.template`],
)

#prose[All output below comes from `super check`, or from `super verify` for the laws. Each corrected program passes.]

=== E0001 — Syntax

#prose[The carets are under the first word that does not fit. The mistake itself is usually just before it.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0001]: expected `)` near `print`
+main() {
    total = (1 + 2
    print("{total}")
}
```,))
#terminal((```text
error[E0001]: expected `)` near `print`
 --> main.sr:4:5
  |
4 |     print("{total}")
  |     ^^^^^
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+main() {
    total = (1 + 2)
    print("{total}")   // 3
}
```,))]

#prose[A module that cannot be found has the same code: `cannot resolve module`, followed by its name.]

=== E0101 — Undefined name

#prose[Check the spelling, or import the module that has the name.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0101]: undefined name `subtotal`
+main() {
    total = subtotal + 1
    print("{total}")
}
```,))
#terminal((```text
error[E0101]: undefined name `subtotal`
 --> main.sr:3:13
  |
3 |     total = subtotal + 1
  |             ^^^^^^^^
  = help: check spelling, or import it with `use std.…` if it lives in the standard library
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+main() {
    subtotal = 41
    total = subtotal + 1
    print("{total}")   // 42
}
```,))]

=== E0102 — Module not imported, or a name from two modules

#recipe[#listing(lang: "super", (```super
// super check: error[E0102]: `http` is not in scope
+main() {
    res = http.ok("pong")
    print("{res.status}")
}
```,))
#terminal((```text
error[E0102]: `http` is not in scope
 --> main.sr:3:11
  |
3 |     res = http.ok("pong")
  |           ^^^^
  = help: add `use std.net.http` at the top of this file
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
use std.net.http

+main() {
    res = http.ok("pong")
    print("{res.status}")   // 200
}
```,))]

#prose[When two imported modules export the same name, write the module in front of it. Chapter 15 has an example.]

=== E0103 — Unknown field

#recipe[#listing(lang: "super", (```super
// super check: error[E0103]: unknown field `email` on `User`
+User = {
    id: i64
    name: str
}

+main() {
    u = User{id: 1, name: "Amina"}
    print(u.email)
}
```,))
#terminal((```text
error[E0103]: unknown field `email` on `User`
 --> main.sr:9:11
  |
9 |     print(u.email)
  |           ^^^^^^^
  = help: its fields are `id`, `name`
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+User = {
    id: i64
    name: str
    email: str = ""
}

+main() {
    u = User{id: 1, name: "Amina", email: "amina@example.com"}
    print(u.email)   // amina@example.com
}
```,))]

=== E0104 — Private

#prose[A field with `-` can be used only in its own file. So can a function, constant or type without `+`. The struct is in `models.sr`:]

#recipe[#listing(lang: "super", (```super
// models.sr
+Account = {
    id: i64
    -token: str = "internal"
}
```,))]

#prose[and this is `main.sr`:]

#recipe[#listing(lang: "super", (```super
// main.sr, next to models.sr
// super check: error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
use models.{Account}

+main() {
    a = Account{id: 1}
    print(a.token)
}
```,))
#terminal((```text
error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
 --> main.sr:7:11
  |
7 |     print(a.token)
  |           ^^^^^^^
  = help: private fields are visible only in this module and `test` blocks; see the struct declaration
```,))]

#prose[Use the public fields, or give the struct a method that returns what others may see.]

=== E0201 — Types that do not fit

#recipe[#listing(lang: "super", (```super
// super check: error[E0201]: expected `i64`, found `str`
+double(x: i64) : i64 => x * 2

+main() {
    print(double("text"))
}
```,))
#terminal((```text
error[E0201]: expected `i64`, found `str`
 --> main.sr:5:18
  |
5 |     print(double("text"))
  |                  ^^^^^^
  = help: text is not converted by itself; parse it, as in `parse_int(text) or 0`
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+double(x: i64) : i64 => x * 2

+main() {
    print(double(21))   // 42
}
```,))]

#prose[The same code reports a function that does not give its result on every path. `sign` has no result for zero:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0201]: expected `i64`, but this gives no value
+sign(x: i64) : i64 {
    if x > 0 { return 1 }
    if x < 0 { return -1 }
}

+main() { print(sign(0)) }
```,))
#terminal((```text
error[E0201]: expected `i64`, but this gives no value
 --> main.sr:4:5
  |
4 |     if x < 0 { return -1 }
  |     ^^^^^^^^^^^^^^^^^^^^^^
  = help: give a `i64` on every path, or leave with `return`, `fail` or `panic`
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+sign(x: i64) : i64 {
    if x > 0 { return 1 }
    if x < 0 { return -1 }
    0
}

+main() { print(sign(0)) }   // 0
```,))]

=== E0202 — A value that may be absent

#prose[`find_port` returns `i64?`, and `port` is an `i64`.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0202]: expected `i64`, found `i64?` (optional value)
+find_port(name: str) : i64? => if name == "http" { 80 } else { none }

+main() {
    port: i64 = find_port("custom")
    print("{port}")
}
```,))
#terminal((```text
error[E0202]: expected `i64`, found `i64?` (optional value)
 --> main.sr:5:17
  |
5 |     port: i64 = find_port("custom")
  |                 ^^^^^^^^^^^^^^^^^^^
  = help: unwrap with `or <default>` or `or { … }` before using the `i64` value
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+find_port(name: str) : i64? => if name == "http" { 80 } else { none }

+main() {
    port: i64 = find_port("custom") or 3000
    print("{port}")   // 3000
}
```,))]

#prose[A `when` over a sum type that forgets a variant is E0202 as well:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}

+label(s: Status) : str {
    when s {
        Status.Pending => "pending"
        Status.Paid { amount } => "paid {amount}"
    }
}

+main() { print(label(Status.Paid(2.5))) }
```,))
#terminal((```text
error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
 --> main.sr:9:5
  |
9 |     when s {
  |     ^^^^^^^^
  = help: cover every variant, or add an `else => …` arm
```,))]

#prose[Add the missing arm, or an `else`.]

=== E0203 — A trait that is not satisfied

#prose[A type that names a trait must have all its methods, with the same number of parameters, the same `@`, and the same types.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0203]: `Square` does not satisfy `Shape`: missing `area`
+Shape = trait {
    area(self) : f64
}

+Square: Shape = {
    side: f64 = 1.0
}

+main() { print(Square{}.side) }
```,))
#terminal((```text
error[E0203]: `Square` does not satisfy `Shape`: missing `area`
 --> main.sr:6:2
  |
6 | +Square: Shape = {
  |  ^^^^^^^^^^^^^^^^^
  = help: add `+area(self) : f64`
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+Shape = trait {
    area(self) : f64
}

+Square: Shape = {
    side: f64 = 1.0

    area(self) : f64 => self.side * self.side
}

+main() { print(Square{side: 3.0}.area()) }   // 9
```,))]

=== E0204 — A language trait that is not declared

#prose[`==`, `+`, `"{…}"` and other parts of the language call methods such as `eq`, `add` and `display`, but only of a type that declares the trait. A method with the name and the signature of such a trait, without the declaration, is probably a mistake: `==` would not call it.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0204]: `Point.eq` implements `Eq` but `Point` does not declare it
+Point = {
    x: i64
    y: i64

    eq(self, other: Point) : bool => self.x == other.x
}

+main() { print(Point{x: 1, y: 2} == Point{x: 1, y: 3}) }
```,))
#terminal((```text
error[E0204]: `Point.eq` implements `Eq` but `Point` does not declare it
 --> main.sr:6:5
  |
6 |     eq(self, other: Point) : bool => self.x == other.x
  |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: write `+Point: Eq` so `+`, `==`, `"{…}"`, and the other witnesses call this method
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+Point: Eq = {
    x: i64
    y: i64

    eq(self, other: Point) : bool => self.x == other.x
}

+main() { print(Point{x: 1, y: 2} == Point{x: 1, y: 3}) }   // true
```,))]

=== E0205 — Which function?

#prose[Two functions may share a name when their parameter types differ. The types of the arguments then choose one. Here the type of `animal` is not known.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0205]: ambiguous call to `sound`
+Dog = { name: str }
+Cat = { name: str }

+sound(d: Dog) : str => "{d.name}: woof"
+sound(c: Cat) : str => "{c.name}: meow"

+hear(animal) => sound(animal)

+main() { print(hear(Dog{name: "Rex"})) }
```,))
#terminal((```text
error[E0205]: ambiguous call to `sound`
 --> main.sr:8:18
  |
8 | +hear(animal) => sound(animal)
  |                  ^^^^^^^^^^^^^
  = help: the type of an argument is not known: declare it. Candidates: `sound(d: Dog)`, `sound(c: Cat)`
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+Dog = { name: str }
+Cat = { name: str }

+sound(d: Dog) : str => "{d.name}: woof"
+sound(c: Cat) : str => "{c.name}: meow"

+hear(animal: Dog) => sound(animal)

+main() { print(hear(Dog{name: "Rex"})) }   // Rex: woof
```,))]

=== E0206 — The same name twice

#prose[Other parameter names do not make another function; other types or another number of parameters do.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0206]: duplicate overload `area` with identical parameter types
+area(w: i64, h: i64) : i64 => w * h
+area(w: i64, h: i64) : i64 => h * w

+main() { print(area(2, 3)) }
```,))
#terminal((```text
error[E0206]: duplicate overload `area` with identical parameter types
 --> main.sr:3:2
  |
3 | +area(w: i64, h: i64) : i64 => h * w
  |  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: change a parameter type, arity, trait bound, or `@` mutability
```,))
#terminal((```text

```,))]

#prose[Remove one of the two, or give it another name. The compiler also reports the place of the first one.]

#prose[Everything else may have a name only once in its place: types and values of a file, the fields of a type, the variants of a sum, the parameters of a function, the entries of a literal.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0206]: this value has the field `port` twice
+main() { print({port: 80, host: "a", port: 81}) }
```,))
#terminal((```text
error[E0206]: this value has the field `port` twice
 --> main.sr:2:45
  |
2 | +main() { print({port: 80, host: "a", port: 81}) }
  |                                             ^^
  = help: remove one, or rename it
```,))]

=== E0301 — Missing `@`

#prose[`bump` takes `@self`, so it changes the counter, and the call has to say so.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0301]: cannot mutate without `@`
+Counter = {
    n: i64 = 0

    bump(@self) { self.n += 1 }
}

+main() {
    c = Counter{}
    c.bump()
    print(c.n)
}
```,))
#terminal((```text
error[E0301]: cannot mutate without `@`
  --> main.sr:10:5
   |
10 |     c.bump()
   |     ^
   = help: prefix the in-place argument with `@`, e.g. `@u.discount(...)`
```,))]

#prose[The same code stands at an assignment to something that keeps no value: `none = 5`, `f() = 3`. Only a variable, a field or an element can get a new value. It also stands at an `@` that promises too much: `@acct.show()` where `show` takes plain `self` works on a copy, so nothing before the dot can change.]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+Counter = {
    n: i64 = 0

    bump(@self) { self.n += 1 }
}

+main() {
    c = Counter{}
    @c.bump()
    print(c.n)   // 1
}
```,))]

=== E0302 — Tasks and shared data

#prose[Two tasks may not change one variable:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0302]: cannot capture `@xs` mutably in multiple spawned tasks in the same scope
+bump(@xs, i: i64) { xs[i] += 1 }

+main() {
    xs = [1, 2, 3]
    scope {
        spawn bump(@xs, 0)
        spawn bump(@xs, 1)
    }
    print(xs)
}
```,))
#terminal((```text
error[E0302]: cannot capture `@xs` mutably in multiple spawned tasks in the same scope
 --> main.sr:8:9
  |
8 |         spawn bump(@xs, 1)
  |         ^^^^^^^^^^^^^^^^^^
  = help: wrap `@xs` with `shared(...)` for cross-task mutation, or pass it immutably
```,))]

#prose[Corrected, with a result from each task instead of a change:]

#recipe[#listing(lang: "super", (```super
+more(x: i64) : i64 => x + 1

+main() {
    xs = [1, 2, 3]
    scope {
        a = spawn more(xs[0])
        b = spawn more(xs[1])
        xs[0], xs[1] = await a, await b
    }
    print(xs)   // [2, 3, 3]
}
```,))]

#prose[For a value that many tasks change, use a `shared` cell or a channel (chapter 14).]

#prose[A task also has its own copy of every `state` of the module. What it stores there is lost when it ends, so the compiler refuses it, also when the change is in a function that the task calls:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0302]: `finish` changes the state `done`, but this task works on a copy of it
state done: i64 = 0

finish() { done += 1 }

+main() {
    await spawn finish()
    print(done)
}
```,))
#terminal((```text
error[E0302]: `finish` changes the state `done`, but this task works on a copy of it
 --> main.sr:7:17
  |
7 |     await spawn finish()
  |                 ^^^^^^^^
  = help: send the value through a channel, return it from the task, or use a `shared` cell
```,))]

#prose[Corrected with a `shared` cell, which all tasks reach:]

#recipe[#listing(lang: "super", (```super
done = shared 0

finish() { @done += 1 }

+main() {
    await spawn finish()
    print(done.load())   // 1
}
```,))]

=== E0303 and E0304 — Unused variables and parameters

#prose[While you work these are warnings: `super check` and an ordinary `super build` print them and go on, and `super run` does not mention them. `super build --release` treats them as errors. So does every command when the environment variable `SUPER_DENY_UNUSED=1` is set.]

#listing(lang: "super", (```super
// super check warns: warning[E0303]: unused variable 'retries'
// super check warns: warning[E0304]: unused parameter 'factor'
+scaled(value: i64, factor: i64) : i64 => value * 2

+main() {
    retries = 5
    print(scaled(4, 3))
}
```,))

#listing-gap()
#terminal((```text
warning[E0303]: unused variable 'retries'
 --> main.sr:6:5
  |
6 |     retries = 5
  |     ^^^^^^^^^^^
  = help: prefix it with an underscore: `_retries`
```,))

#listing-gap()
#terminal((```text
warning[E0304]: unused parameter 'factor'
 --> main.sr:3:21
  |
3 | +scaled(value: i64, factor: i64) : i64 => value * 2
  |                     ^^^^^^^^^^^
  = help: prefix it with an underscore: `_factor`
```,))

#prose[Use the name, remove it, or start it with an underscore if it has to stay:]

#recipe[#listing(lang: "super", (```super
+scaled(value: i64, _factor: i64) : i64 => value * 2

+main() {
    print(scaled(4, 3))   // 8
}
```,))]

=== E0305 — Unused import

#prose[A `use` whose names appear nowhere in the file. This is a warning in every kind of build, because the import changes nothing; `SUPER_DENY_UNUSED=1` makes it an error. Remove the line, or the name between the braces. In a law file, the program that it belongs to is there without a `use`; writing one gives this warning too.]

=== E0306 — A change that is lost

#prose[A function value and a task get a copy of each variable that they use from outside (chapter 11). Changing the copy has no effect on the original, so the compiler refuses it.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0306]: this changes a copy of `total`, and the change is lost
+main() {
    total = 0
    add = |n| { total += n }
    add(5)
    print(total)
}
```,))
#terminal((```text
error[E0306]: this changes a copy of `total`, and the change is lost
 --> main.sr:4:17
  |
4 |     add = |n| { total += n }
  |                 ^^^^^
  = help: function values and tasks capture copies; return the new value, loop with `for`, or keep `total` in a `shared` cell
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+main() {
    total = 0
    add = |sum, n| => sum + n
    total = add(total, 5)
    print(total)   // 5
}
```,))]

#prose[The other change that would be lost is one of the list that a `for @` loop goes over. At its end the loop puts the elements back that it started with:]

#recipe[#listing(lang: "super", (```super
// super check: error[E0306]: this changes `xs`, and the end of the `for @` loop over it undoes that
+main() {
    xs = [1, 2, 3]
    for @xs {
        it += 10
        if it == 12 { @xs.push(4) }
    }
    print(xs)
}
```,))
#terminal((```text
error[E0306]: this changes `xs`, and the end of the `for @` loop over it undoes that
 --> main.sr:6:24
  |
6 |         if it == 12 { @xs.push(4) }
  |                        ^^
  = help: change `xs` after the loop, or go over its positions: `for i in 0..xs.len()`
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
+main() {
    xs = [1, 2, 3]
    for @xs { it += 10 }
    if xs.contains(12) { @xs.push(4) }
    print(xs)   // [11, 12, 13, 4]
}
```,))]

=== E0307 — An ignored error

#prose[A call that may fail stands on a line of its own. If it fails, nobody learns of it. This is a warning; the program still runs.]

#recipe[#listing(lang: "super", (```super
// super check warns: warning[E0307]: the error of this call is ignored
save(n: i64) : i64! {
    if n > 1 { fail "disk full" }
    n
}

+main() {
    save(2)
    print("saved")
}
```,))
#terminal((```text
warning[E0307]: the error of this call is ignored
 --> main.sr:8:5
  |
8 |     save(2)
  |     ^^^^^^^
  = help: handle it with `or err { … }`, or write `_ = …` to ignore it on purpose
```,))]

#prose[Corrected:]

#recipe[#listing(lang: "super", (```super
save(n: i64) : i64! {
    if n > 1 { fail "disk full" }
    n
}

+main() {
    save(2) or err {
        print("not saved: {err}")
        return
    }
    print("saved")
}
```,))]

#prose[An error that `main` itself fails with, as in `+main() { fail "gone" }`, stops the program: `error: gone` goes to standard error and the exit status is 1.]

=== E0401 — The place of a `state`

#prose[`@` gives access for one call. A function cannot return that access.]

#recipe[#listing(lang: "super", (```super
// super check: error[E0401]: the place `@tally` cannot be returned or stored
state tally = [0]

+all() : _ {
    return @tally
}

+main() { print(all()) }
```,))
#terminal((```text
error[E0401]: the place `@tally` cannot be returned or stored
 --> main.sr:5:5
  |
5 |     return @tally
  |     ^^^^^^^^^^^^^
  = help: use its value: `tally` without the `@`
```,))]

#prose[Return the value:]

#recipe[#listing(lang: "super", (```super
state tally = [0]

+all() : _ => tally

+main() { print(all()) }   // [0]
```,))]

=== E0501 — A compile-time check failed

#recipe[#listing(lang: "super", (```super
// super check: error[E0501]: `Pair` has 16 bytes, not 8
#assert_size(Pair, 8)
+Pair = {
    a: i64
    b: i64
}

+main() { print(Pair{a: 1, b: 2}.a) }
```,))
#terminal((```text
error[E0501]: `Pair` has 16 bytes, not 8
 --> main.sr:2:1
  |
2 | #assert_size(Pair, 8)
  | ^^^^^^^^^^^^^^^^^^^^^
```,))]

#prose[Two `i64` take 16 bytes, so `#assert_size(Pair, 16)` passes. Mistakes in compile-time functions, and a `#simd` loop that ends early, have this code too.]

=== E0502 — A law is broken

#prose[`super verify` prints the inputs that break the law.]

#recipe[#listing(lang: "super", (```super
// super verify: error[E0502]: law `half_twice` falsified
#law("halving and doubling gives the number back")
half_twice(n: i64) {
    #assert((n / 2) * 2 == n)
}
```,))
#terminal((```text
error[E0502]: law `half_twice` falsified (E0502); counterexample: n=1; assertion failed: 4:5; #assert((n / 2) * 2 == n); (n / 2) * 2 == n = false
 --> half.law.sr:3:1
  |
3 | half_twice(n: i64) {
  | ^^^^^^^^^^^^^^^^^^^^
```,))]

#prose[The law forgets odd numbers. Either the code is wrong or the law is; here it is the law:]

#recipe[#listing(lang: "super", (```super
#law("halving and doubling an even number gives it back")
half_twice(n: i64) {
    ensure n % 2 == 0 else { return }
    #assert((n / 2) * 2 == n)
}
```,))]

=== E0503 — A law that says nothing

#prose[The law could not be decided, never reached an assertion, or has a condition that no input meets. A `#proof` that does not hold, or that names an unknown law, has this code too, and so has a law that changed under `--locked-laws`.]

#recipe[#listing(lang: "super", (```super
// super verify: error[E0503]: law `has_length` was never exercised
#law("a text has a length")
has_length(s: str) {
    ensure len(s) < 0 else { return }
    #assert(len(s) >= 0)
}
```,))
#terminal((```text
error[E0503]: law `has_length` was never exercised (E0503): none of 8192 samples met its preconditions and reached an assertion; not proved because it depends on `s` (str), which has no bitvector encoding
 --> never.law.sr:3:1
  |
3 | has_length(s: str) {
  | ^^^^^^^^^^^^^^^^^^^^
```,))]

=== E0504 and E0505 — Rules for benchmarks

#prose[These two exist to keep the benchmarks of Super honest: a benchmark has to be written in Super, not in calls to the runtime. You meet them only when you work on Super itself. Your own projects may have a directory named `benchmarks` with anything in it.]

#prose[E0504 says that a program of the benchmark suite uses `host`. `super check` and `super verify` report it.]

#prose[E0505 says that the runtime of Super contains a function made for one benchmark. `super verify` looks for that only inside the repository of Super.]

=== T001 to T004 — Templates

#prose[`compile_html` and `compile_text` of `std.html.template` check a template while the program is compiled:]

#book-table(
  columns: (1.15fr, 0.72fr),
  stroke: 0.45pt + rgb("#d5dde6"),
  fill: (col, row) => if row == 0 { rgb("#f1f5f9") } else { white },
  [Code],
  [Meaning],
  [T001],
  [Syntax: a tag that is not closed, an unknown filter],
  [T002],
  [A name or a partial that is not in the list you gave],
  [T003],
  [A value that cannot be turned into text],
  [T004],
  [A value in a place where escaping for HTML is not enough: inside `<script>`, `<style>`, `onclick="…"` or `style="…"`, in an attribute without quotes, among the attributes of a tag, or as the start of an address such as `href="{{x}}://…"`. Some of these are only found when the template is filled in, as an error of `render`],
)

#recipe[#listing(lang: "super", (```super
// super check: error[T004]: T004: interpolation in <script> requires js(x) or raw(x)
use std.html.template

+main() {
    page = compile_html("<script>{{user}}</script>")
    print(page)
}
```,))
#terminal((```text
error[T004]: T004: interpolation in <script> requires js(x) or raw(x)
 --> main.sr:5:12
  |
5 |     page = compile_html("<script>{{user}}</script>")
  |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: use js(x)/css(x) for script/style, quote attributes, or raw(x) (greppable escape hatch)
```,))]

#v(6pt)#line(length: 100%, stroke: 0.4pt + rgb("#d5dde6"))#v(6pt)

== Appendix C — The Production Checklist

#prose[Go through this list before the first real users arrive, and again before a large release. Where the book shows how to do a thing, the item says where.]

=== C.1 Build

- \[ \] `super fmt --check .` and `super check` pass on the build server.
- \[ \] `super test .` and `super test --native .` pass.
- \[ \] `Pod.lock` is in the repository of the program.
- \[ \] The release is built for the machine it will run on: `--target` for the system, `--target-cpu` for the processor. The default of `release` is the processor of the build machine.
- \[ \] The versions of Super and of the C compiler are written down with each release.
- \[ \] The VM and the native program print the same for the same input (Appendix A.4).

=== C.2 Tests

- \[ \] Functions that only compute are tested with exact values.
- \[ \] Every parser is tested with broken input too, not only with input that it accepts.
- \[ \] Code that depends on time takes the time as a parameter, so that no test has to sleep.
- \[ \] Every route of a web server has a test that calls it (chapter 18, chapter 34).
- \[ \] Rules that must hold for all inputs are written as laws, and `super verify` passes.

=== C.3 Limits

- \[ \] There is an upper limit for the size of a request, a message, a line and a file. `ServeConfig` has the limits of the web server (chapter 18).
- \[ \] Every channel has a size, and you decided what happens when it is full: wait, drop, or refuse (chapter 14).
- \[ \] Every cache has a size and a rule for what goes first (example 16).
- \[ \] No map or array in a `state` grows forever. Its memory is in use until you remove the entries.

=== C.4 Interfaces

- \[ \] Every error answer of an API has the same JSON form and a fitting status code.
- \[ \] Unknown commands and broken messages are refused and counted.
- \[ \] A binary format has a written description and a version number.
- \[ \] Lost connections, timeouts and half-received messages have tests.

=== C.5 Tasks and state

- \[ \] One task owns each piece of data that changes; the others send it messages. The alternative is a `shared` cell (chapter 14).
- \[ \] A channel is closed when nothing more will come, so that a loop over it ends.
- \[ \] The server stops cleanly: it takes no new requests, finishes the ones it has, and closes its files and connections.
- \[ \] With more than one worker, nothing depends on `state` being common to all: workers are processes and share no memory (chapter 18).

=== C.6 Security

- \[ \] Passwords and keys come from the environment or a secret store, never from the source.
- \[ \] Tokens expire, and a test checks it with a given time.
- \[ \] Passwords are stored with a slow hash that has a salt, and secrets are compared in constant time (chapter 21).
- \[ \] Values go into SQL as parameters, never as part of the text (chapter 18).
- \[ \] Everything that becomes a path or a command is checked first.
- \[ \] Logs contain no tokens, passwords or personal data.
- \[ \] A WebSocket server checks the `Origin` header.

=== C.7 Watching it run

- \[ \] Log lines have a level and something that connects the lines of one request.
- \[ \] There are counters for requests, errors, refused messages and the length of queues.
- \[ \] Times are kept as a histogram, so that you see the slowest requests and not only the average (chapter 41).
- \[ \] There is an address that says whether the server and its database work.

=== C.8 Speed

- \[ \] You measured before you changed anything, with a release build, on the machine that matters.
- \[ \] Hot loops work on arrays of numbers and allocate nothing.
- \[ \] `super disasm --jit` shows that the hot functions are compiled, if the program runs in the VM.
- \[ \] After each optimization the tests still pass and the results are the same.
- \[ \] The `fast` profile is used only if the program does not depend on exact floats (Appendix A.4).


= Appendix — Formal specification

The normative grammar, memory model, diagnostics (E01xx–E04xx), package lock format, and C23 lowering rules live in `SPECIFICATION.md` at the repository root. Read it alongside this book when implementing tools or proving matching checksums.

#part-end(7)
