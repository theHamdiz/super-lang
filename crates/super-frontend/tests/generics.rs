//! Types, functions and traits with type parameters: what is refused, and why.

use super_core::{Severity, SourceFile};

const PRELUDE: &str = "\
Shape = trait { area(self) : f64 }
Square: Shape = {
    side: f64
    area(self) : f64 => self.side
}
Point = { x: i64 }
Stack[T] = {
    items: [T] = []
    push(@self, item: T) { self.items = self.items + [item] }
}
Heap[T: Ord] = { items: [T] = [] }
Tree[T] = {
    Leaf(value: T)
    Node(left: Tree[T], right: Tree[T])
}
first[T](items: [T]) : T? => items[0]
larger[T: Ord](a: T, b: T) : T => if a > b { a } else { b }
total[S: Shape](shapes: [S]) : f64 => shapes[0].area()
filled[T](item: T) : Stack[T] => .{items: [item]}
";

fn errors(body: &str) -> Vec<String> {
    let source = SourceFile::new("test.sr", format!("{PRELUDE}{body}\n"));
    let found = super_frontend::analyze(&source).diagnostics.into_vec();
    let errors = found.into_iter().filter(|d| d.severity == Severity::Error);
    errors.map(|d| d.message).collect()
}

#[track_caller]
fn refused(body: &str, message: &str) {
    assert_eq!(errors(body), [message], "{body}");
}

#[track_caller]
fn accepted(body: &str) {
    assert_eq!(errors(body), [""; 0], "{body}");
}

#[test]
fn a_type_with_parameters_needs_them() {
    let unknown = "`Stack` is generic, and it is not known for which type";
    refused("f() { s = Stack{}\n print(s) }", unknown);
    refused("f(s: Stack) => print(s)", unknown);
    refused(
        "f(s: Stack[i64, i64]) => print(s)",
        "`Stack[T]` takes 1 type, not 2",
    );
    refused("f(p: Point[i64]) => print(p)", "`Point` takes no types");
    accepted("f(s: Stack[i64]) => print(s.items)");
}

#[test]
fn a_literal_with_types_may_stand_in_a_head() {
    accepted("f() { if Stack[i64]{items: [1]}.items[0] == 1 { print(1) } }");
    accepted("f() { for Stack[str]{items: [\"a\"]}.items { print(it) } }");
    accepted("On = [true]\nN = 0\nf() { if On[N] { a: i64 = 1\n print(a) } }");
}

#[test]
fn a_type_that_never_ends_is_refused() {
    let found = errors("Nest[T] = {\n inner: Nest[[T]]?\n}\nf(n: Nest[i64]) => print(n)");
    assert_eq!(found.len(), 1, "{found:?}");
    accepted("Chain[T] = {\n value: T\n rest: Chain[T]?\n}\nf(c: Chain[i64]) => print(c)");
}

#[test]
fn bounds_are_checked() {
    let point = "`Point` does not declare `Ord`";
    refused("f(h: Heap[Point]) => print(h)", point);
    refused("f(p: Point) => print(larger(p, p))", point);
    refused("f() => print(total([1]))", "`i64` does not declare `Shape`");
    refused("g[T: Nowhere](x: T) => print(x)", "unknown trait `Nowhere`");
    accepted("f(h: Heap[str], s: Square) => print(\"{h} {total([s])}\")");
}

#[test]
fn the_arguments_say_what_the_result_is() {
    refused(
        "f() : str => first([1]) or \"\"",
        "expected `str`, found `i64`",
    );
    refused(
        "f() => print(larger(1, \"a\"))",
        "expected `i64`, found `str`",
    );
    accepted("f() : i64 => first([1]) or 0");
    accepted("f() : str => larger(\"a\", \"b\")");
}

#[test]
fn a_function_that_names_a_type_with_its_parameter_is_told_it() {
    accepted("f() : Stack[i64] => filled[i64](1)");
    accepted("f() : Stack[i64] => filled(1)");
    accepted("f() => print(filled(1))");
    accepted(
        "top[T](x: T) : T {\n s = filled(x)\n s.items[0] or { return x }\n}\n\
         f() : str => top(\"a\")",
    );
    refused(
        "none_yet[T]() : Stack[T] => .{}\nf() => print(none_yet())",
        "`none_yet` is generic, and it is not known for which type",
    );
    // The types may be written where the arguments tell them too.
    accepted("f() : i64 => first[i64]([1]) or 0");
    refused(
        "f() => print(first[str]([1]))",
        "expected `str`, found `i64`",
    );
    refused(
        "f() => print(first[i64, str]([1]))",
        "`first[T]` takes 1 type, not 2",
    );
}

#[test]
fn items_of_lists_and_maps_are_checked() {
    refused(
        "f(@s: Stack[i64]) { @s.push(\"a\") }",
        "expected `i64`, found `str`",
    );
    let list = errors("f() { x: [i64] = [\"a\"]\n print(x) }");
    assert_eq!(list.len(), 1, "{list:?}");
    let map = errors("f() { x: {str: i64} = {a: \"b\"}\n print(x) }");
    assert_eq!(map.len(), 1, "{map:?}");
    accepted("f() { x: {str: [i64]} = {a: [1]}\n print(x) }");
    accepted("f() { x: [f64] = [1, 2.5]\n print(x) }");
}

#[test]
fn a_list_lent_as_another_type_is_refused() {
    refused(
        "add(@xs: [f64]) { xs[0] = 1.5 }\nf(@ns: [i64]) { add(@ns) }",
        "a `[i64]` cannot be changed as a `[f64]`",
    );
}

#[test]
fn an_index_stays_an_index() {
    accepted("RATES = [1, 2]\nf(i: i64) : f64 => RATES[i].to_float()");
    accepted(
        "f(tree: Tree[i64]) : i64 => when tree {\n Tree.Leaf { value } => value\n else => 0\n}",
    );
}

#[test]
fn a_trait_gives_methods_only_to_types_without_their_own() {
    let given = "Loud = trait {\n name(self) : str\n loud(self) : str => \"{self.name()}!\"\n}\n";
    accepted(&format!(
        "{given}Cat: Loud = {{\n name(self) : str => \"cat\"\n}}\nf() : str => Cat{{}}.loud()"
    ));
    let missing = errors(&format!(
        "{given}Cat: Loud = {{ age: i64 }}\nf(c: Cat) => print(c)"
    ));
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("name"), "{missing:?}");
}

#[test]
fn only_a_t_is_a_t() {
    refused(
        "liar[T](x: T) : T {\n print(x)\n \"text\"\n}",
        "expected `T`, found `str`",
    );
    refused(
        "other[T, U](a: T, b: U) : T => if a == a { a } else { b }",
        "expected `T`, found `U`",
    );
    refused(
        "less[T](a: T, b: T) : bool => a < b",
        "values of type `T` have no order",
    );
    refused(
        "sum[T](a: T, b: T) : T => a + b",
        "values of type `T` have no `+`",
    );
    refused(
        "size[T](a: T) : f64 => a.area()",
        "`T` does not promise `area`",
    );
    refused(
        "both[T](a: T, b: T) : T => larger(a, b)",
        "`T` does not declare `Ord`",
    );
    accepted("sum[T: Add](a: T, b: T) : T => a + b");
    accepted("size[T: Shape](a: T) : f64 => a.area()");
    accepted("either[T](a: T?, b: T) : T => a or b");
    accepted("trusted[T](x: _) : T? => x");
}

#[test]
fn a_trait_may_have_parameters_and_lists() {
    let given = "Box[T] = trait {\n get(self) : [T]\n put(self, xs: {str: [T]}) : i64\n \
                 both(self) : [[T]] => [self.get(), self.get()]\n}\n";
    let cell = |get: &str, put: &str| {
        format!(
            "{given}Cell: Box[i64] = {{\n n: i64\n get(self) : {get} => []\n \
             put(self, xs: {put}) : i64 => len(xs) + self.n\n}}\n\
             f(c: Cell) => print(c.both())"
        )
    };
    accepted(&cell("[i64]", "{str: [i64]}"));
    let wrong = errors(&cell("[str]", "{str: [i64]}"));
    let says = "requires `[i64]`";
    assert!(wrong.iter().any(|e| e.contains(says)), "{wrong:?}");
    let wrong = errors(&cell("[i64]", "{str: i64}"));
    let says = "requires `{str: [i64]}`";
    assert!(wrong.iter().any(|e| e.contains(says)), "{wrong:?}");
}

#[test]
fn a_type_is_checked_against_its_bounds_and_not_its_uses() {
    let less = "less(self, a: T, b: T) : bool => a < b";
    let no_order = "values of type `T` have no order";
    // Nobody uses it, or only with a type that has an order.
    refused(&format!("Two[T] = {{ x: T, {less} }}"), no_order);
    refused(
        &format!("Two[T] = {{ x: T, {less} }}\nf(t: Two[i64]) => print(t)"),
        no_order,
    );
    accepted(&format!("Two[T: Ord] = {{ x: T, {less} }}"));
    refused(
        "Two[T] = { x: T, size(self) : i64 => self.x.area() }",
        "`T` does not promise `area`",
    );
    accepted("Two[T: Shape] = { x: T, size(self) : f64 => self.x.area() }");
    refused("Two[T] = { heap: Heap[T] }", "`T` does not declare `Ord`");
    accepted("Two[T: Ord] = { heap: Heap[T] }");
    refused(
        "pile[T](x: T) : Stack[T] {\n if x > x { print(1) }\n .{items: [x]}\n}",
        no_order,
    );
    refused(
        "Two[T] = { x: T, y(self) : T => 1 }",
        "expected `T`, found `i64`",
    );
}

#[test]
fn what_a_list_does_with_its_items_needs_a_bound() {
    refused(
        "f[T](xs: [T]) => print(xs.sum())",
        "values of type `T` have no `+`",
    );
    refused(
        "Bag[T] = { xs: [T], top(self) : _ => self.xs.max() }",
        "values of type `T` have no order",
    );
    accepted(
        "Bag[T: Add + Ord] = { xs: [T], top(self) : _ => self.xs.max(), whole(self) : _ => self.xs.sum() }",
    );
}

#[test]
fn code_that_asks_the_type_itself_is_checked_where_it_is_used() {
    let table = "Table[T] = {\n row: T\n text(self) : str {\n  out = \"\"\n  #for f in T.fields { out += \"{#f}\" }\n  out\n }\n}\n";
    accepted(&format!("{table}f(t: Table[Point]) : str => t.text()"));
    accepted(table);
}

#[test]
fn a_type_that_is_not_there_is_called_undefined() {
    refused("f(x: Missing[i64]) => 1", "undefined type `Missing`");
    refused("f(x: Point[i64]) => 1", "`Point` takes no types");
}

#[test]
fn an_operator_on_a_t_needs_a_bound() {
    refused(
        "f[T](a: T) : T => -a",
        "values of type `T` have no `-` in front",
    );
    accepted("f[T: Neg](a: T) : T => -a");
    refused("f[T](a: T) : i64 => len(a)", "`T` has no `len`");
    refused(
        "f[T](a: T) {\n for a { print(it) }\n}",
        "values of type `T` cannot be looped over",
    );
    refused("f[T](a: T) => a[0]", "values of type `T` have no elements");
    refused("f[T](a: T) => a()", "expected a function, found `T`");
    refused("f[T](a: T) => a & 1", "expected `i64`, found `T`");
}

#[test]
fn an_operator_gives_its_own_type_where_a_bound_asks_for_it() {
    let sum = "twice[T: Add](x: T) : T => x + x\nf(p: Pair) => print(twice(p))\n";
    refused(
        &format!("{sum}Pair: Add = {{\n x: i64\n add(self, o: Pair) : i64 => self.x + o.x\n}}"),
        "`add` of `Pair` gives `i64`",
    );
    accepted(&format!(
        "{sum}Pair: Add = {{\n x: i64\n add(self, o: Pair) : Pair => Pair{{x: self.x + o.x}}\n}}"
    ));
}

#[test]
fn a_function_says_what_its_result_makes_of_a_parameter() {
    let apply = "apply[A, B](x: A, f: Fn[A, B]) : B => f(x)\n";
    accepted(&format!(
        "{apply}f() : str => apply(3, |y: i64| {{ \"v{{y}}\" }})"
    ));
    refused(
        &format!("{apply}f() : i64 => apply(3, |y: i64| {{ \"v{{y}}\" }})"),
        "expected `i64`, found `str`",
    );
}

#[test]
fn a_value_known_by_its_trait_is_not_anything() {
    refused(
        "f(s: Shape) : i64 => s",
        "expected `i64`, found `trait Shape`",
    );
    accepted("f(s: Shape) : Square => s");
    refused(
        "Named = trait { name(self) : str }\nf(s: Shape) : Named => s",
        "expected `trait Named`, found `trait Shape`",
    );
}

#[test]
fn what_is_lent_stays_what_it_is() {
    refused(
        "absent(@a: i64?) { a = none }\nf() {\n x = 5\n absent(@x)\n print(x)\n}",
        "a `i64` cannot be changed as a `i64?`",
    );
    accepted("fill(@a: _) { a = [1] }\nf() {\n x = [\"a\"]\n fill(@x)\n print(x)\n}");
}

#[test]
fn the_body_that_a_trait_gives_is_checked_before_a_type_has_it() {
    refused(
        "Named = trait {\n name(self) : str\n hello(self) : str => self.nothing()\n}",
        "`trait Named` does not promise `nothing`",
    );
    accepted("Named = trait {\n name(self) : str\n hello(self) : str => self.name()\n}");
}

#[test]
fn the_other_side_says_which_type_a_case_has() {
    let tree = "Opt[T] = {\n No\n Yes(v: T)\n}\n";
    accepted(&format!(
        "{tree}f(a: Opt[i64], b: Opt[i64]?) : bool {{\n c = b or Opt.No\n d = c == a ? a : Opt.No\n Opt.No == d || d == Opt.No\n}}"
    ));
    refused(
        &format!("{tree}f() {{\n x = Opt.No\n print(x)\n}}"),
        "`Opt` is generic, and it is not known for which type",
    );
}

#[test]
fn a_receiver_is_lent_like_an_argument() {
    let half = "half(@x: f64) { x = x / 2 }\n";
    let declared = "a `i64` cannot be changed as a `f64`";
    refused(
        &format!("{half}f() {{\n n: i64 = 3\n @n.half()\n print(n)\n}}"),
        declared,
    );
    refused(
        &format!("{half}f() {{\n n: i64 = 3\n half(@n)\n print(n)\n}}"),
        declared,
    );
    accepted(&format!("{half}f() {{\n n = 3\n @n.half()\n print(n)\n}}"));
    refused(
        "gone(@x: i64?) { x = none }\nf(x: i64?) {\n if x != none {\n @x.gone()\n print(x + 1)\n }\n}",
        "expected `i64`, found `i64?` (optional value)",
    );
}

#[test]
fn a_function_cannot_be_tested_for_what_it_gives() {
    let what = "this gives a value with parts that are not known to have the type it says";
    refused(
        "make[T](_x: T, y: _) : Fn[i64, T] => |_i| { y }\nf() {\n g = make(1.5, 5)\n print(g(0))\n}",
        what,
    );
    accepted("make[T](x: T) : Fn[i64, T] => |_i| { x }\nf() {\n g = make(1.5)\n print(g(0))\n}");
    accepted("make(y: _) : Fn[i64, f64] => |_i| { y }\nf() {\n g = make(5)\n print(g(0))\n}");
}

#[test]
fn the_name_of_a_type_parameter_hides_a_trait() {
    accepted(
        "Area = trait { area(self) : i64 }\nfirst[Area](x: Area) : Area => x\nf() : i64 => first(3)",
    );
}

#[test]
fn a_generic_function_and_an_overload_live_together() {
    let both = "wrap[T](x: T) : Stack[T] => .{items: [x]}\nwrap(x: str) : str => x\n";
    accepted(&format!("{both}f() : str => wrap(\"a\")"));
    accepted(&format!("{both}f() : Stack[i64] => wrap(3)"));
    refused(
        &format!("{both}f() : Stack[str] => wrap(\"a\")"),
        "expected `Stack[str]`, found `str`",
    );
}

#[test]
fn a_parameter_or_a_variable_hides_a_generic_function() {
    accepted("f(filled: Fn[i64, i64]) : i64 => filled(3)");
    accepted("f() : i64 {\n filled = 3\n filled + 1\n}");
}

#[test]
fn a_default_that_needs_itself_is_refused() {
    let error = "the default of `next` makes a `Node` that needs the same default again";
    refused("Node = { next: Node? = Node{} }", error);
    accepted("Node = { next: Node? = none }");
}

const HOLDERS: &str = "\
Holder = trait {
    Item: type + Ord
    LIMIT: i64 = 10
    NAME: str
    at(self) : Item
}
Names: Holder = {
    Item: type = str
    NAME = \"names\"
    at(self) : str => \"a\"
}
";

/// What is wrong with `body`, after the declarations in `HOLDERS`.
#[track_caller]
fn refused_holder(body: &str, message: &str) {
    refused(&format!("{HOLDERS}{body}"), message);
}

#[test]
fn a_type_says_what_the_types_and_constants_of_its_trait_are() {
    refused_holder(
        "A: Holder = {\n NAME = \"a\"\n at(self) : i64 => 1\n}",
        "`A` does not satisfy `Holder`: missing the type `Item`",
    );
    refused_holder(
        "A: Holder = {\n Item: type = i64\n at(self) : i64 => 1\n}",
        "`A` does not satisfy `Holder[i64]`: missing the constant `NAME`",
    );
    refused_holder(
        "A: Holder = {\n Item: type = i64\n NAME = 3\n at(self) : i64 => 1\n}",
        "expected `str`, found `i64`",
    );
    refused_holder(
        "A: Holder = {\n Item: type = i64\n NAME = \"a\"\n at(self) : str => \"\"\n}",
        "`A.at` returns `str`; `Holder[i64]` requires `i64`",
    );
    refused_holder(
        "A: Holder = {\n Item: type = Point\n NAME = \"a\"\n at(self) : Point => Point{x: 1}\n}",
        "`Point` does not declare `Ord`",
    );
}

#[test]
fn a_member_is_asked_for_where_it_is() {
    accepted(&format!(
        "{HOLDERS}f(x: Names.Item) : str => x + Names.NAME + \"{{Names.LIMIT}}\""
    ));
    refused_holder("f(x: Names.Key) => print(x)", "`Names` has no type `Key`");
    refused_holder("f() => print(Names.SIZE)", "`Names` has no constant `SIZE`");
    refused_holder(
        "f() => print(Holder.LIMIT)",
        "each type that declares `Holder` has a `LIMIT` of its own",
    );
    refused_holder(
        "f(x: Holder) => print(x.at())",
        "`Holder` is generic, and it is not known for which type",
    );
    refused(
        "A = {\n Item: type = A.Item\n x: i64\n}",
        "`A.Item` stands for itself",
    );
}

#[test]
fn a_generic_function_knows_of_a_member_what_the_trait_says() {
    accepted(&format!(
        "{HOLDERS}less[H: Holder](a: H, b: H) : bool => a.at() < b.at()"
    ));
    accepted(&format!(
        "{HOLDERS}all[H: Holder](a: H) : [H.Item] => [a.at()]\nf() : [str] => all(Names{{}})"
    ));
    refused_holder(
        "sum[H: Holder](a: H, b: H) : H.Item => a.at() + b.at()",
        "values of type `H.Item` have no `+`",
    );
    refused_holder(
        "f[H: Holder](a: H) : i64 => a.at()",
        "expected `i64`, found `H.Item`",
    );
}

#[test]
fn a_type_gets_a_trait_from_an_extension() {
    let round = "Point: Shape = extend {\n area(self) : f64 => 1.0\n}\n";
    accepted(&format!("{round}f() : f64 => total([Point{{x: 1}}])"));
    refused(
        &format!("{round}{round}"),
        "`Point` declares `Shape` already",
    );
    refused(
        "Square: Shape = extend {\n area(self) : f64 => 1.0\n}",
        "`Square` declares `Shape` already",
    );
    refused(
        "Point: Shape = extend { }",
        "`Point` does not satisfy `Shape`: missing `area`",
    );
    refused(
        "Point: Shape = extend {\n y: i64\n area(self) : f64 => 1.0\n}",
        "an extension cannot add a field to a type",
    );
    refused(
        "+Point: Shape = extend {\n area(self) : f64 => 1.0\n}",
        "an extension has no `+`: it is there wherever its file is used",
    );
    refused(
        "i64: Shape = extend {\n area(self) : f64 => 1.0\n}",
        "`i64` cannot be extended",
    );
    refused(
        "Pint: Shape = extend {\n area(self) : f64 => 1.0\n}",
        "there is no type `Pint` to extend",
    );
}

#[test]
fn a_parameter_of_an_extension_is_no_type_of_it() {
    refused(
        "Box[E] = { v: E }\nHas = trait { E: type }\nBox[E]: Has = extend { E: type = [E] }",
        "`E` is the name of a type parameter of this type too",
    );
}

#[test]
fn a_trait_may_wait_for_its_first_type() {
    accepted("Goes = trait { go(self) : i64 }\nlonely[T: Goes](x: T) : i64 => x.go()");
    accepted("Goes = trait { go(self) : i64 }\nlonely(x: Goes) : i64 => x.go()");
}

#[test]
fn a_file_is_not_known_while_compiling() {
    let own = "#TEXT = embed \"Cargo.toml\"\n";
    let message =
        "the file of `embed` is read when the program is built, after its constants are computed";
    accepted(&format!("{own}f() : i64 => len(TEXT)"));
    refused(&format!("{own}#SAME = TEXT == \"a\""), message);
    refused(&format!("{own}#MORE = \"<{{TEXT}}>\""), message);
}

#[test]
fn taking_apart_stores_what_fits() {
    let own = "P = { a: i64 }\n";
    refused(
        &format!("{own}f() : str {{\n a = \"s\"\n if true {{ {{a}} = P{{a: 3}} }}\n a\n}}"),
        "expected `str`, found `i64`",
    );
    refused(
        &format!("{own}f() => print(P)"),
        "`P` is a type, not a value",
    );
}

#[test]
fn names_of_a_type_are_told_apart() {
    refused(
        "A = {\n LIMIT: i64 = 1\n LIMIT = 5\n}",
        "`LIMIT` is the name of a field of this type too",
    );
    refused(
        "A = {\n size(self) : i64 => 1\n size = 5\n}",
        "`size` is the name of a method of this type too",
    );
    refused(
        "T = trait { SIZE: i64 = 3 }\nA: T = { SIZE: i64 = 9 }",
        "`SIZE` is a field of this type, and `T` has another `SIZE`",
    );
    refused(
        "T = trait { go(self) : i64 => 4 }\nA: T = {\n n: i64\n go = 5\n}",
        "`go` is a constant of this type, and `T` has another `go`",
    );
}

#[test]
fn a_type_has_a_trait_once_for_the_same_types() {
    let into = "Turn[T] = trait { turn(self) : i64 => 1 }\n";
    let own = "Point: Turn[str] = extend { }\n";
    refused(
        &format!("{into}{own}{own}"),
        "`Point` declares `Turn[str]` already",
    );
}

#[test]
fn constants_never_change() {
    let own =
        "A = {\n n: i64\n LIMIT = 5\n ALL = [1]\n}\n#N = [1]\nfill(@xs: [i64]) { xs[0] = 3 }\n";
    for (change, of) in [
        ("A.LIMIT = 6", "A.LIMIT"),
        ("A.LIMIT += 1", "A.LIMIT"),
        ("A.ALL[0] = 2", "A.ALL"),
        ("@A.ALL.fill()", "A.ALL"),
        ("for @A.ALL { it += 1 }", "A.ALL"),
        ("N[0], x = 3, 4", "N"),
        ("A.ALL[0], x = 3, 4", "A.ALL"),
        ("@N.fill()", "N"),
        ("N[0] = 2", "N"),
    ] {
        refused(
            &format!("{own}f() {{ {change} }}"),
            &format!("`{of}` is a constant, whose value never changes"),
        );
    }
    refused(
        "A = {\n n: i64\n LIMIT = 5\n up(@self) { self.LIMIT += 1 }\n}",
        "`A.LIMIT` is a constant, whose value never changes",
    );
    accepted(&format!("{own}f() : [i64] {{\n N = [2]\n N[0] = 3\n N\n}}"));
}

#[test]
fn a_type_of_a_type_may_have_no_name() {
    refused(
        "A = {\n n: i64\n Item: type = [i64]\n}\nf() => print(A.Item)",
        "`A.Item` is `[i64]` here, which has no name to use as a value",
    );
    refused(
        "A = {\n n: i64\n B: type = [C]\n C: type = [B]\n}",
        "`A.B` stands for itself",
    );
}
