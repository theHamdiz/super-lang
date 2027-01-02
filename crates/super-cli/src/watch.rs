//! `super run --watch`: run a program, and give it the new code whenever its source changes.
//!
//! One thread runs the program; it moves on to a new version by itself, at the next call of a
//! function (see `super_runtime::reload`). Another one looks at the files and compiles, so the
//! program does not wait for that.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super_core::{Interner, SourceFile};
use super_frontend::ProjectAnalyze;
use super_frontend::scopes::ModuleNames;
use super_host::default_host_env;
use super_runtime::{Change, HostEnv, Report, RunError, Session, Value, Version, Vm};

use crate::{print_run_error, render_diags, ui};

/// How often the files are looked at.
const POLL: Duration = Duration::from_millis(20);
/// An editor may write a new file and rename it: a missing one gets this many looks.
const MISSING_LOOKS: u32 = 10;

/// Symbols and names of the version before, for the analysis of the next one.
pub type Before = (Interner, ModuleNames);

/// Analyzes the program as it is on disk.
pub trait Analyze: Fn(Option<Before>) -> ProjectAnalyze + Send + 'static {}
impl<F: Fn(Option<Before>) -> ProjectAnalyze + Send + 'static> Analyze for F {}

/// What was spent on a version before the program got it.
#[derive(Clone, Copy, Default)]
struct Work {
    analyze: Duration,
    compile: Duration,
}

pub fn run(file: &Path, manifest: Option<PathBuf>, analyze: impl Analyze) -> ExitCode {
    let began = SystemTime::now();
    let program = analyze(None);
    if program.diagnostics.has_errors() {
        eprint!("{}", render_diags(&program));
        return ExitCode::FAILURE;
    }
    let first = match Version::build(program, None) {
        Ok(version) => version,
        Err(e) => {
            ui::say_err(&format!("error: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let mut files = Files::default();
    let extra: Vec<PathBuf> = manifest.into_iter().collect();
    files.follow(first.files().iter().chain(&extra), began);

    let work = Arc::new(Mutex::new(Work::default()));
    let spent = Arc::clone(&work);
    let session = Session::new(first, move |change| match change {
        Change::Active(report) => say_reloaded(report, *lock(&spent)),
        Change::Failed(e) => say_not_started(e),
    });
    let host = Arc::new(default_host_env());
    let mut vm = match Vm::following(&session, Arc::clone(&host)) {
        Ok(vm) => vm,
        Err(e) => {
            fail(&e);
            return ExitCode::FAILURE;
        }
    };

    let watched = Arc::clone(&session);
    let spent = Arc::clone(&work);
    let watcher = std::thread::Builder::new().name("super-watch".into());
    let watcher = watcher.spawn(move || watch(&watched, files, &extra, &analyze, &spent));
    if let Err(e) = watcher {
        ui::say_err(&format!("error: cannot watch the files: {e}"));
        return ExitCode::FAILURE;
    }

    ui::say_note(&format!("watching {} (Ctrl-C ends it)", file.display()));
    loop {
        let started_with = number(&vm);
        let outcome = match vm.function_named("main") {
            Some(main) => vm.call_index(main, Vec::new()).map(drop),
            None => Ok(()),
        };
        let code = match outcome {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                fail(&vm.failure(e));
                vm.abandon();
                super_host::program_failed();
                // It may only have failed because it was in the middle of older code.
                if number(&vm) != started_with {
                    ui::say_note("starting `main` again with the new code");
                    continue;
                }
                ExitCode::FAILURE
            }
        };
        // The program took the signal for itself, and ended because of it.
        if interrupted(&host) {
            return code;
        }
        ui::say_note("the program ended; it runs again when a file changes");
        while !next_version(&mut vm, &work) {
            if interrupted(&host) {
                return code;
            }
            std::thread::sleep(POLL);
        }
    }
}

fn number(vm: &Vm) -> u64 {
    vm.version().map_or(0, |v| v.number())
}

fn interrupted(host: &HostEnv) -> bool {
    host.call("sys_signal_signaled", &[])
        .is_some_and(|v| v == Value::Bool(true))
}

/// Move a program that has ended on to a version that waits for it.
fn next_version(vm: &mut Vm, work: &Mutex<Work>) -> bool {
    let before = number(vm);
    match vm.catch_up() {
        Some(Ok(report)) => say_reloaded(&report, *lock(work)),
        Some(Err(e)) => say_not_started(&e),
        // Nothing new, or a task that still runs was faster and has said so.
        None => {}
    }
    number(vm) != before
}

/// Compile the program again after each change of its files.
fn watch(
    session: &Session,
    mut files: Files,
    extra: &[PathBuf],
    analyze: &impl Analyze,
    work: &Mutex<Work>,
) {
    let mut said = String::new();
    loop {
        files.wait_for_change();
        let began = SystemTime::now();
        let started = Instant::now();
        let before = session.newest();
        let program = analyze(Some(before.seed()));
        let analyzed = started.elapsed();
        // The new files, and those of the version that runs: an error may hide an import.
        let known = before.files().iter().chain(extra);
        files.follow(program.files.iter().chain(known), began);
        if program.diagnostics.has_errors() {
            // A module that is missing may appear anywhere next to the others.
            files.follow_folders(began);
            let text = render_diags(&program);
            if text != said {
                eprint!("{text}");
                ui::say_warn("not reloaded: the program goes on with the code it has");
                said = text;
            }
            continue;
        }
        said.clear();
        match Version::build(program, Some(&before)) {
            Ok(next) => {
                files.follow(next.files().iter().chain(extra), began);
                *lock(work) = Work {
                    analyze: analyzed,
                    compile: started.elapsed() - analyzed,
                };
                session.offer(next);
            }
            Err(e) => ui::say_err(&format!("not reloaded: {e}")),
        }
    }
}

/// The files of a program, as they were when it was compiled.
#[derive(Default)]
struct Files {
    seen: HashMap<PathBuf, Stamp>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stamp {
    Missing,
    At {
        modified: SystemTime,
        len: u64,
    },
    /// Written while the program was being compiled, so it has to be read again.
    Unknown,
}

impl Stamp {
    fn of(path: &Path) -> Self {
        let meta = fs::metadata(path).ok();
        let at = meta.and_then(|m| Some((m.modified().ok()?, m.len())));
        at.map_or(Self::Missing, |(modified, len)| Self::At { modified, len })
    }
}

impl Files {
    /// Watch exactly `paths`, which were read after `began`.
    fn follow<'a>(&mut self, paths: impl Iterator<Item = &'a PathBuf>, began: SystemTime) {
        let before = std::mem::take(&mut self.seen);
        for path in paths {
            // Known files have the stamp from before they were read.
            let stamp = before.get(path).copied();
            let stamp = stamp.unwrap_or_else(|| match Stamp::of(path) {
                Stamp::At { modified, .. } if modified >= began => Stamp::Unknown,
                other => other,
            });
            self.seen.insert(path.clone(), stamp);
        }
    }

    fn follow_folders(&mut self, began: SystemTime) {
        let folders: Vec<PathBuf> = self
            .seen
            .keys()
            .filter_map(|file| file.parent().map(Path::to_path_buf))
            .filter(|folder| folder.is_dir())
            .collect();
        for folder in folders {
            self.seen
                .entry(folder)
                .or_insert_with_key(|folder| match Stamp::of(folder) {
                    Stamp::At { modified, .. } if modified >= began => Stamp::Unknown,
                    other => other,
                });
        }
    }

    /// Returns when a file has changed, and whoever writes seems to be done.
    fn wait_for_change(&mut self) {
        let mut last: Option<HashMap<PathBuf, Stamp>> = None;
        let mut looks = 0;
        loop {
            let now: HashMap<_, _> = (self.seen.keys())
                .map(|path| (path.clone(), Stamp::of(path)))
                .collect();
            if now == self.seen {
                last = None;
            } else if last.as_ref() == Some(&now) {
                looks += 1;
                let gone = (now.iter()).any(|(path, stamp)| {
                    *stamp == Stamp::Missing && self.seen[path] != Stamp::Missing
                });
                if !gone || looks >= MISSING_LOOKS {
                    self.seen = now;
                    return;
                }
            } else {
                last = Some(now);
                looks = 0;
            }
            std::thread::sleep(POLL);
        }
    }
}

fn say_reloaded(report: &Report, work: Work) {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    ui::say_note(&format!(
        "reloaded: {:.0} ms to analyze, {:.0} ms to compile, {:.2} ms to swap",
        ms(work.analyze),
        ms(work.compile),
        ms(report.pause),
    ));
    for reset in &report.reset {
        let (name, reason) = (&reset.name, &reset.reason);
        ui::say_warn(&format!("  `{name}` starts again: {reason}"));
    }
    if !report.still_running.is_empty() {
        ui::say_note(&format!(
            "  still running the code from before, until it returns: {}",
            report.still_running.join(", ")
        ));
    }
    for name in &report.old_functions {
        ui::say_note(&format!(
            "  `{name}` holds a function that the source does not have any more"
        ));
    }
}

fn say_not_started(e: &RunError) {
    fail(e);
    ui::say_warn("not reloaded: the first values of the new code cannot be computed");
}

fn fail(e: &RunError) {
    print_run_error(e, |_| SourceFile::new("", ""));
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
