//! `super test`: which tests run, and what is said about them.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use super_frontend::ast::Item;
use super_frontend::modules::{module_disk_path, real_path};
use super_runtime::JitOptions;
use super_runtime::testing::Tests;

use crate::{
    EMBEDDED, ProjectAnalyze, analyze_cli_project_mode, cache_dir, collect_sr_files, command_error,
    default_host_env, ensure_test_profile, pkg, print_diags, print_run_error, rules,
    run_native_tests, source_stamp, test_scope, ui,
};

pub struct Options {
    pub native: bool,
    pub filter: Option<String>,
    pub failed: bool,
    pub list: bool,
    pub slowest: Option<usize>,
    /// Also the tests of files that are as they were when they passed.
    pub all: bool,
}

pub fn run(path: &Path, options: &Options) -> ExitCode {
    super_host::stay_off_screen();
    let path = test_scope(path);
    if let Err(error) = ensure_test_profile(&path) {
        return command_error(error);
    }
    let mut files = collect_sr_files(&path);
    // The standard library is tested when the path names it, not as a part of a larger tree.
    let in_std = |path: &Path| path.components().any(|c| c.as_os_str() == "stdlib");
    if !path.is_file() && !in_std(&path) {
        files.retain(|file| !in_std(file));
    }
    if files.is_empty() {
        ui::say_err(&format!("error: no .sr files under {}", path.display()));
        return ExitCode::FAILURE;
    }
    let memory = Memory::of(&path);
    let before = options.failed.then(|| memory.read());
    if before.as_ref().is_some_and(BTreeSet::is_empty) {
        ui::say_ok("Finished  super test --failed: nothing failed the last time");
        return ExitCode::SUCCESS;
    }
    let picking = options.filter.is_some() || options.failed || options.list;
    let settings = settings();
    let may_skip = !picking && !options.native && !options.all && options.slowest.is_none();
    let mut total = Total::default();
    for file in files {
        let shown = file.display().to_string();
        let whole_file = before
            .as_ref()
            .is_some_and(|b| b.contains(&(shown.clone(), String::new())));
        if let Some(before) = &before
            && !before.iter().any(|(name, _)| *name == shown)
        {
            continue;
        }
        let passed = Passed::of(&file);
        if may_skip && let Some(count) = passed.unchanged(settings) {
            ui::say_ok(&format!("Unchanged {shown}: {count} assertion(s) passed"));
            total.passed += count;
            total.unchanged += count;
            continue;
        }
        let mut result = analyze_cli_project_mode(&file, false, true);
        if result.diagnostics.has_errors() {
            print_diags(&result);
            total.failed.insert((shown, String::new()));
            total.files_failed += 1;
            continue;
        }
        let names = pick(&mut result, |name| {
            options
                .filter
                .as_ref()
                .is_none_or(|part| name.contains(part))
                && before.as_ref().is_none_or(|before| {
                    whole_file || before.contains(&(shown.clone(), one_line(name)))
                })
        });
        if picking && names.is_empty() {
            continue;
        }
        total.picked += names.len();
        if options.list {
            for name in names {
                println!("{shown}: {}", one_line(&name));
            }
        } else if options.native {
            match run_native_tests(&file, &mut result) {
                Ok(report) => ui::say_ok(&format!("Finished  {shown}: {report}")),
                Err(error) => {
                    ui::say_err(&format!("Failed    {shown}"));
                    eprintln!("{error}");
                    total.failed.insert((shown, String::new()));
                    total.files_failed += 1;
                }
            }
        } else {
            let fine = total.run(&shown, &mut result, options.slowest.is_some());
            if !picking {
                passed.write(settings, &result, fine);
            }
        }
    }
    if picking && total.picked == 0 && total.files_failed == 0 {
        if options.failed && options.filter.is_none() {
            // They have another name now, or are gone.
            memory.write(&Failed::new());
            ui::say_ok("Finished  super test --failed: the tests that failed are no longer there");
            return ExitCode::SUCCESS;
        }
        ui::say_err(&format!("error: no such test under {}", path.display()));
        return ExitCode::FAILURE;
    }
    if options.list {
        return if total.files_failed == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if !options.native && options.filter.is_none() {
        memory.write(&total.failed);
    }
    if let Some(most) = options.slowest {
        total
            .times
            .sort_by_key(|(time, ..)| std::cmp::Reverse(*time));
        for (time, file, name) in total.times.iter().take(most) {
            println!("{:>9.1} ms  {file}: {name}", time.as_secs_f64() * 1000.0);
        }
    }
    let files_failed = total.files_failed;
    let summary = if options.native {
        format!("super test --native: {files_failed} file(s) failed")
    } else {
        let before = match total.unchanged {
            0 => String::new(),
            n => format!(" ({n} of them before, in unchanged files)"),
        };
        format!(
            "super test: {} passed{before}, {files_failed} file(s) failed",
            total.passed
        )
    };
    if files_failed > 0 {
        ui::say_err(&format!("Failed  {summary}"));
        ExitCode::FAILURE
    } else {
        ui::say_ok(&format!("Finished  {summary}"));
        ExitCode::SUCCESS
    }
}

/// The name of a test as the list and the memory have it.
fn one_line(name: &str) -> String {
    name.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// Leave the tests out whose names are not `wanted`, and name the others.
fn pick(result: &mut ProjectAnalyze, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let names = &result.interner;
    let mut picked = Vec::new();
    result.module.items.retain(|item| {
        let Item::Test(test) = item else {
            return true;
        };
        let name = names.resolve(test.name);
        let keep = wanted(name);
        if keep {
            picked.push(name.to_owned());
        }
        keep
    });
    picked
}

#[derive(Default)]
struct Total {
    /// Assertions that held.
    passed: usize,
    /// Those of them that held the last time and were not computed again.
    unchanged: usize,
    files_failed: usize,
    /// How many tests were chosen.
    picked: usize,
    /// File and test. Without a name it is the whole file.
    failed: Failed,
    times: Vec<(Duration, String, String)>,
}

type Failed = BTreeSet<(String, String)>;

/// How many assertions held, and the files that `embed` read for them.
type Held = (usize, Vec<PathBuf>);

impl Total {
    /// The assertions that held, if all did and will do so until the source changes.
    fn run(&mut self, file: &str, result: &mut ProjectAnalyze, timed: bool) -> Option<Held> {
        let base = result.entry_dir.clone();
        let tests = Tests::compile(
            &result.module,
            &result.typed,
            &mut result.interner,
            &base,
            Some(Arc::new(default_host_env())),
            JitOptions::from_env(),
        );
        let report = tests.run(timed);
        let library = (result.std_root.clone()).unwrap_or_else(|| EMBEDDED.into());
        let rules = rules(&result.files, Some(&library), &[]);
        let embeds = tests.embeds().to_vec();
        let lasting = report.failures.is_empty() && tests.repeat_themselves(&result.typed, &rules);
        self.passed += report.passed;
        let times = report.times.into_iter();
        self.times
            .extend(times.map(|(name, time)| (time, file.to_owned(), name)));
        if report.failures.is_empty() {
            ui::say_ok(&format!(
                "Finished  {file}: {} assertion(s) passed",
                report.passed
            ));
            return lasting.then_some((report.passed, embeds));
        }
        ui::say_err(&format!("Failed    {file}"));
        self.files_failed += 1;
        for failure in report.failures {
            print_run_error(&failure, |span| result.source_of(span));
            let test = one_line(&failure.test.unwrap_or_default());
            self.failed.insert((file.to_owned(), test));
        }
        None
    }
}

fn hash_of(value: &(impl Hash + ?Sized)) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// What a test may depend on besides the source: this toolchain and its variables.
fn settings() -> u64 {
    let toolchain = std::env::current_exe().map(|path| source_stamp(&path));
    let mut variables: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| name.to_string_lossy().starts_with("SUPER_"))
        .collect();
    variables.sort();
    hash_of(&(toolchain.ok(), variables))
}

/// The tests of a file that passed, and the source they passed with. Only for tests that give
/// the same in every run.
struct Passed(PathBuf);

impl Passed {
    fn of(file: &Path) -> Self {
        let name = format!("{:016x}.passed", hash_of(&real_path(file)));
        Self(cache_dir("tests").join(name))
    }

    /// How many assertions passed, if everything is still as it was.
    fn unchanged(&self, settings: u64) -> Option<usize> {
        let text = std::fs::read_to_string(&self.0).ok()?;
        let mut lines = text.lines();
        let (before, count) = lines.next()?.split_once('\t')?;
        let same = |line: &str| {
            line.split_once('\t')
                .is_some_and(|(hash, path)| hash == format!("{:016x}", content(Path::new(path))))
        };
        (before == format!("{settings:016x}") && lines.all(same))
            .then(|| count.parse().ok())
            .flatten()
    }

    /// A cache that cannot be written only means that the tests run again.
    fn write(&self, settings: u64, result: &ProjectAnalyze, held: Option<Held>) {
        let Some((count, embeds)) = held else {
            _ = std::fs::remove_file(&self.0);
            return;
        };
        let mut text = format!("{settings:016x}\t{count}\n");
        let mut places = BTreeSet::from_iter(embeds);
        for (index, path) in result.files.iter().enumerate() {
            // The library inside the toolchain changes with it.
            let Some(path) = module_disk_path(path, result.std_root.as_deref()) else {
                continue;
            };
            // What was compiled, and not what the file has by now.
            let Some(source) = result.sources.get(&(index as u32)) else {
                return;
            };
            let name = path.display();
            text.push_str(&format!(
                "{:016x}\t{name}\n",
                hash_of(source.text.as_bytes())
            ));
            // Another file may join the program: a companion, or one that a `use` finds first.
            places.extend(path.parent().map(Path::to_path_buf));
        }
        for above in result.entry_dir.ancestors() {
            places.insert(above.join(pkg::MANIFEST_POD));
            places.insert(above.join(pkg::LOCKFILE_POD));
        }
        for place in places {
            text.push_str(&format!("{:016x}\t{}\n", content(&place), place.display()));
        }
        if let Some(dir) = self.0.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            _ = std::fs::write(&self.0, text);
        }
    }
}

/// The text of a file, or the names of the modules in a directory.
fn content(path: &Path) -> u64 {
    if let Ok(entries) = std::fs::read_dir(path) {
        let names = entries.flatten().filter_map(|entry| {
            let is_module = entry.path().extension().is_some_and(|e| e == "sr");
            (is_module || entry.path().is_dir()).then(|| entry.file_name())
        });
        return hash_of(&names.collect::<BTreeSet<_>>());
    }
    std::fs::read(path).map_or(0, |bytes| hash_of(bytes.as_slice()))
}

/// What failed the last time, for `--failed`: a file in the cache of the user for each path.
struct Memory(PathBuf);

impl Memory {
    fn of(path: &Path) -> Self {
        let name = hash_of(&(std::env::current_dir().ok(), path));
        Self(cache_dir("tests").join(format!("{name:016x}")))
    }

    fn read(&self) -> Failed {
        let text = std::fs::read_to_string(&self.0).unwrap_or_default();
        let lines = text.lines().filter_map(|line| line.split_once('\t'));
        lines
            .map(|(file, test)| (file.to_owned(), test.to_owned()))
            .collect()
    }

    /// A cache that cannot be written only means that `--failed` has nothing to go by.
    fn write(&self, failed: &Failed) {
        if failed.is_empty() {
            _ = std::fs::remove_file(&self.0);
            return;
        }
        let lines = failed
            .iter()
            .map(|(file, test)| format!("{file}\t{test}\n"));
        if let Some(dir) = self.0.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            _ = std::fs::write(&self.0, lines.collect::<String>());
        }
    }
}
