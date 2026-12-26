//! `super test`: which tests run, and what is said about them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use super_frontend::ast::Item;
use super_runtime::JitOptions;
use super_runtime::testing::Tests;

use crate::{
    ProjectAnalyze, analyze_cli_project_mode, cache_dir, collect_sr_files, command_error,
    default_host_env, ensure_test_profile, print_diags, print_run_error, run_native_tests,
    test_scope, ui,
};

pub struct Options {
    pub native: bool,
    pub filter: Option<String>,
    pub failed: bool,
    pub list: bool,
    pub slowest: Option<usize>,
}

pub fn run(path: &Path, options: &Options) -> ExitCode {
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
            total.run(&shown, &mut result, options.slowest.is_some());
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
        format!(
            "super test: {} passed, {files_failed} file(s) failed",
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
    files_failed: usize,
    /// How many tests were chosen.
    picked: usize,
    /// File and test. Without a name it is the whole file.
    failed: Failed,
    times: Vec<(Duration, String, String)>,
}

type Failed = BTreeSet<(String, String)>;

impl Total {
    fn run(&mut self, file: &str, result: &mut ProjectAnalyze, timed: bool) {
        let base = result.entry_dir.clone();
        let report = Tests::compile(
            &result.module,
            &result.typed,
            &mut result.interner,
            &base,
            Some(Arc::new(default_host_env())),
            JitOptions::from_env(),
        )
        .run(timed);
        self.passed += report.passed;
        let times = report.times.into_iter();
        self.times
            .extend(times.map(|(name, time)| (time, file.to_owned(), name)));
        if report.failures.is_empty() {
            ui::say_ok(&format!(
                "Finished  {file}: {} assertion(s) passed",
                report.passed
            ));
            return;
        }
        ui::say_err(&format!("Failed    {file}"));
        self.files_failed += 1;
        for failure in report.failures {
            print_run_error(&failure, |span| result.source_of(span));
            let test = one_line(&failure.test.unwrap_or_default());
            self.failed.insert((file.to_owned(), test));
        }
    }
}

/// What failed the last time, for `--failed`: a file in the cache of the user for each path.
struct Memory(PathBuf);

impl Memory {
    fn of(path: &Path) -> Self {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::env::current_dir().ok().hash(&mut hasher);
        path.hash(&mut hasher);
        Self(cache_dir("tests").join(format!("{:016x}", hasher.finish())))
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
