//! What a module needs comes with it: files that it embeds and functions that only it can see.

use std::fs;
use std::path::PathBuf;
use super_frontend::modules::analyze_project;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("super-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

fn errors(root: &std::path::Path) -> Vec<String> {
    let result = analyze_project(&root.join("main.sr"));
    let all = result.diagnostics.into_vec();
    let _ = fs::remove_dir_all(root);
    all.into_iter().map(|d| d.message).collect()
}

#[test]
fn a_missing_file_is_an_error() {
    let source = "T = embed \"no.txt\"\n+main() { print(T + embed \"no2.txt\") }\n";
    let found = errors(&project("embed-missing", &[("main.sr", source)]));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("cannot read `no.txt`: "), "{found:?}");
}

#[test]
fn a_module_embeds_files_beside_itself() {
    let root = project(
        "embed-beside",
        &[
            ("main.sr", "use sub.part\n+main() { print(text()) }\n"),
            ("sub/part.sr", "+text() : str => embed \"x.txt\"\n"),
            ("sub/x.txt", "here"),
        ],
    );
    assert_eq!(errors(&root), Vec::<String>::new());
}

#[test]
fn a_private_function_called_as_a_method_comes_along() {
    let part = "+grown() : [i64] {\n    xs = [1, 2]\n    @xs.stretch(3)\n    xs\n}\n\
                stretch(@xs: [i64], by: i64) { for @xs { it *= by } }\n";
    let main = "use part\n+main() { print(grown()) }\n";
    let root = project("private-method", &[("main.sr", main), ("part.sr", part)]);
    assert_eq!(errors(&root), Vec::<String>::new());
}

#[test]
fn constants_and_functions_of_compile_time_come_along() {
    let part = "#LIMIT = 7\n#TABLE = [1, 2, 3]\n#twice(n: i64) : i64 => n * 2\n\
                +at(i: i64) : i64 => #TABLE[i] + #LIMIT\n+six() : i64 => #twice(3)\n";
    for main in [
        "use part\n+main() { print(at(1) + six()) }\n",
        "use part.{at, six}\nLIMIT = \"text\"\n+main() { print(at(1) + six()) }\n",
    ] {
        let root = project("compile-time", &[("main.sr", main), ("part.sr", part)]);
        assert_eq!(errors(&root), Vec::<String>::new());
    }
}

#[test]
fn a_directory_cannot_be_embedded() {
    let files = [
        ("main.sr", "+main() { print(embed \"sub\") }\n"),
        ("sub/x.txt", "x"),
    ];
    let found = errors(&project("embed-directory", &files));
    assert_eq!(found, ["cannot read `sub`: it is a directory"]);
}

#[test]
fn a_constant_that_two_modules_export_has_to_be_picked() {
    let files = |shown: &str| {
        let main = format!("use a\nuse b\n+main() {{ print({shown}) }}\n");
        let main: &'static str = main.leak();
        [
            ("main.sr", main),
            ("a.sr", "+#LIMIT = 1\n"),
            ("b.sr", "+#LIMIT = 2\n"),
        ]
    };
    let found = errors(&project("two-limits", &files("#LIMIT")));
    assert!(
        found[0].starts_with("`LIMIT` is exported by both"),
        "{found:?}"
    );
    // One of its own comes first.
    let mut own = files("#LIMIT");
    own[0].1 = "use a\nuse b\n#LIMIT = 3\n+main() { print(#LIMIT) }\n";
    let found = errors(&project("own-limit", &own));
    assert!(!found.iter().any(|e| e.contains("exported")), "{found:?}");
}

#[test]
fn a_condition_depends_on_nothing_that_changes() {
    for (source, error) in [
        (
            "Odd = i64 where Odd.holds(it)\n+main() {\n    x: Odd = 5\n    print(x)\n}\n",
            "the condition of `Odd` needs `Odd` itself",
        ),
        (
            "state lim = 5\nok(n: i64) : bool => n <= lim\nL = i64 where ok(it)\n\
             +main() {\n    x: L = 5\n    print(x)\n}\n",
            "the condition of `L` looks at the state `lim`",
        ),
        (
            "Any = _ where it > 0\n+main() {\n    x: Any = 5\n    print(x)\n}\n",
            "a condition stands behind a number, `bool`, `str` or `duration`, not `_`",
        ),
    ] {
        let found = errors(&project("changing-condition", &[("main.sr", source)]));
        assert_eq!(found, [error]);
    }
}

#[test]
fn values_of_compile_time_cost_what_they_copy() {
    let source = "#X = rec(16000, 2)\nrec(n: i64, last: i64) : _ {\n    v: _ = {n: last}\n    \
                  for 0..n { v = {n: v} }\n    v\n}\n+main() { print(#X == none) }\n";
    let found = errors(&project("many-copies", &[("main.sr", source)]));
    assert!(!found.is_empty());
}
