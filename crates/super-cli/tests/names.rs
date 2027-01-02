//! A program means the same whatever its definitions have to be called inside of the compiler. A
//! definition gives up its plain name when a macro means it next to a variable of that name; here
//! every definition of the language tests is made to.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use super_core::{Diagnostics, Interner, SourceFile};
use super_frontend::ast::{Item, Member, MemberKind, TypeParam};
use super_frontend::{Lexer, Parser};

/// The functions, types, traits, constants and states of `source`. A type with
/// parameters is no value, so the macro below could not name it.
fn definitions(source: &str) -> BTreeSet<String> {
    let source = SourceFile::new("names.sr", source);
    let (mut interner, mut diagnostics) = (Interner::new(), Diagnostics::new());
    let tokens = Lexer::new(&source.text, &mut interner, &mut diagnostics).tokenize();
    let module = Parser::new(&tokens, &source.text, &mut interner, &mut diagnostics).parse_module();
    let generic = |params: &[TypeParam], members: &[Member]| {
        let is_type = |member: &Member| matches!(member.kind, MemberKind::Type { .. });
        !params.is_empty() || members.iter().any(is_type)
    };
    let names = module.items.iter().filter_map(|item| match item {
        Item::Function(f) if f.owner.is_none() => Some(f.name),
        Item::Struct(s) if !generic(&s.generics, &s.members) => Some(s.name),
        Item::Sum(s) if !generic(&s.generics, &s.members) => Some(s.name),
        Item::Trait(t) if !generic(&t.generics, &t.members) => Some(t.name),
        Item::Binding(b) => Some(b.name),
        Item::State(s) => Some(s.name),
        _ => None,
    });
    names
        .map(|name| interner.resolve(name).to_owned())
        .filter(|name| name != "main" && !name.starts_with(['_', '#']) && !name.contains('.'))
        .collect()
}

/// `source` with a variable next to a macro for each of `names`, in code that is left out.
fn with_clashes(source: &str, names: &BTreeSet<String>) -> String {
    let mut out = format!("{}\n", source.trim_end());
    for (at, name) in names.iter().enumerate() {
        let _ = writeln!(out, "#zz_means{at} {{ () => {{ {name} }} }}");
    }
    out.push_str("zz_clashes() {\n    #if false {\n");
    for (at, name) in names.iter().enumerate() {
        let _ = writeln!(out, "        for {name} in 0..1 {{ #zz_means{at} }}");
    }
    out + "    }\n}\n"
}

/// Whether the tests in `folder` pass, what is said about each file, and all that was said.
fn test(folder: &Path, native: bool) -> (bool, Vec<String>, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_super"));
    command.arg("test").arg(folder);
    if native {
        command.arg("--native");
    }
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    let counts = text.lines().filter(|line| line.contains(".sr: "));
    let folder = folder.display().to_string();
    let mut counts: Vec<String> = counts.map(|line| line.replace(&folder, "")).collect();
    counts.sort();
    (output.status.success(), counts, text)
}

#[test]
fn definitions_without_their_plain_names_mean_the_same() {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/language");
    let temp = tempfile::tempdir().unwrap();
    let [plain, apart] = ["plain", "apart"].map(|name| temp.path().join(name));
    for folder in [&plain, &apart] {
        std::fs::create_dir(folder).unwrap();
    }
    let (mut files, mut count) = (0, 0);
    for entry in std::fs::read_dir(&suite).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "sr") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let names = definitions(&source);
        files += 1;
        count += names.len();
        let file = path.file_name().unwrap();
        std::fs::write(apart.join(file), with_clashes(&source, &names)).unwrap();
        std::fs::write(plain.join(file), source).unwrap();
    }
    assert!(count > 500, "{count} definitions");
    let (_, expected, _) = test(&plain, false);
    assert_eq!(expected.len(), files, "{expected:?}");
    for native in [false, true] {
        let (passed, counted, text) = test(&apart, native);
        assert!(passed, "native {native}: {text}");
        assert_eq!(counted.len(), files, "native {native}: {text}");
        for (counted, expected) in counted.iter().zip(&expected) {
            // Native code leaves a file with tasks to the VM, and does not count for it.
            let on_vm = native && counted.ends_with("passed on the runtime library's VM");
            assert!(on_vm || counted == expected, "native {native}: {counted}");
        }
        assert!(!text.contains(super_core::names::SCOPE_MARK), "{text}");
    }
}
