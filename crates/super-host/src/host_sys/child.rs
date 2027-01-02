//! Programs that run beside this one: started, written to, read from, waited for and stopped.
//!
//! Each child has a thread that waits for it, so that none stays behind as a zombie, and one for
//! each of its outputs that is a pipe, so that reads can have a time limit on every system. The
//! latter end when the child is closed, the former when it has ended.

use std::collections::HashMap;
use std::io::{self, PipeReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::{arg_int, arg_str, cb, err_val, payload_ref, srv_workers, waits};
use super_runtime::{HostEnv, Value};

/// Output that nobody has read yet. A child that writes more waits.
const BUFFER: usize = 1 << 20;

/// How a child ended.
#[derive(Clone, Copy, Default)]
struct End {
    code: Option<i32>,
    signal: Option<i32>,
    user: Duration,
    system: Duration,
    wall: Duration,
    /// The most memory it had in use, as the system counted it, or 0 where nobody says so.
    peak_kib: i64,
}

/// `ru_maxrss` counts bytes on macOS and KiB elsewhere.
#[cfg(unix)]
fn peak_kib(used: &libc::rusage) -> i64 {
    let unit = if cfg!(target_os = "macos") { 1024 } else { 1 };
    // It has 32 bits on some systems.
    #[allow(clippy::unnecessary_cast)]
    let most = used.ru_maxrss as i64;
    most / unit
}

#[derive(Default)]
struct Buffer {
    /// What was read is taken away now and then, not each time.
    bytes: Vec<u8>,
    /// So many of them were read.
    taken: usize,
    /// So many of the others hold no end of a line.
    searched: usize,
    limit: usize,
    ended: bool,
    /// Nobody will read any more.
    closed: bool,
}

impl Buffer {
    fn left(&self) -> &[u8] {
        &self.bytes[self.taken..]
    }

    fn take(&mut self, count: usize) -> Vec<u8> {
        if self.taken == 0 && count == self.bytes.len() {
            return std::mem::take(&mut self.bytes);
        }
        let read = self.left()[..count].to_vec();
        self.taken += count;
        if self.taken > self.bytes.len() / 2 {
            self.bytes.drain(..self.taken);
            self.taken = 0;
        }
        read
    }
}

/// What an output is read from.
#[cfg(unix)]
trait Source: Read + std::os::fd::AsFd + Send + 'static {}
#[cfg(unix)]
impl<T: Read + std::os::fd::AsFd + Send + 'static> Source for T {}
#[cfg(not(unix))]
trait Source: Read + Send + 'static {}
#[cfg(not(unix))]
impl<T: Read + Send + 'static> Source for T {}

/// Wait until there is something to read. False when the child was closed first: nothing is ever
/// written to `closed`, whose other end goes away then.
#[cfg(unix)]
fn readable(pipe: &impl std::os::fd::AsFd, closed: &PipeReader) -> bool {
    use std::os::fd::{AsFd as _, AsRawFd as _};
    let watch = |fd: std::os::fd::BorrowedFd<'_>| libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut both = [watch(pipe.as_fd()), watch(closed.as_fd())];
    // SAFETY: `both` is an array of two, and both descriptors are open.
    while unsafe { libc::poll(both.as_mut_ptr(), 2, -1) } < 0
        && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
    {}
    both[1].revents == 0
}

/// One output of a child.
struct Output {
    buffer: Mutex<Buffer>,
    changed: Condvar,
}

/// What to read.
#[derive(Clone, Copy)]
enum Part {
    /// What there is, up to so many bytes.
    Some(usize),
    /// A line with its end.
    Line,
    /// Everything up to the end.
    All,
}

struct Running {
    pid: u32,
    #[cfg(unix)]
    own_group: bool,
    input: Mutex<Option<ChildStdin>>,
    /// Whoever holds `input` empties it afterwards.
    closed: AtomicBool,
    /// While this is open, the outputs are read.
    #[cfg(unix)]
    open: Mutex<Option<io::PipeWriter>>,
    outputs: [Option<Arc<Output>>; 2],
    /// Held while the child is reaped and while it is sent a signal: its number may belong to
    /// another process afterwards.
    end: Mutex<Option<End>>,
    ended: Condvar,
    /// It has ended and keeps its number until nobody can send it a signal any more. The programs
    /// in its group can still get one.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    lingers: AtomicBool,
    /// Windows stops a process by its handle.
    #[cfg(not(unix))]
    child: Mutex<Child>,
}

#[derive(Default)]
struct Children {
    last: i64,
    running: HashMap<i64, Arc<Running>>,
}

static CHILDREN: LazyLock<Mutex<Children>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wait on `condition` until `done` or until `limit` milliseconds are over; below 0 there is no
/// limit. Gives the guard, and whether it was done in time.
fn wait_until<'a, T>(
    condition: &Condvar,
    mut guard: MutexGuard<'a, T>,
    limit: i64,
    mut done: impl FnMut(&mut T) -> bool,
) -> (MutexGuard<'a, T>, bool) {
    let deadline = u64::try_from(limit)
        .ok()
        .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
    loop {
        if done(&mut guard) {
            return (guard, true);
        }
        guard = match deadline {
            None => condition
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner),
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return (guard, false);
                }
                let woken = condition.wait_timeout(guard, left);
                woken.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

impl Output {
    fn follow(mut pipe: impl Source, #[cfg(unix)] closed: PipeReader) -> io::Result<Arc<Self>> {
        let output = Arc::new(Self {
            buffer: Mutex::new(Buffer {
                limit: BUFFER,
                ..Buffer::default()
            }),
            changed: Condvar::new(),
        });
        let shared = Arc::clone(&output);
        thread::Builder::new().spawn(move || {
            let mut chunk = vec![0; 1 << 16];
            loop {
                #[cfg(unix)]
                if !readable(&pipe, &closed) {
                    return;
                }
                let got = match pipe.read(&mut chunk) {
                    Ok(got) => got,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => 0,
                };
                let room = |b: &mut Buffer| b.closed || b.left().len() < b.limit;
                let (mut buffer, _) = wait_until(&shared.changed, lock(&shared.buffer), -1, room);
                buffer.bytes.extend_from_slice(&chunk[..got]);
                buffer.ended = got == 0;
                shared.changed.notify_all();
                if buffer.ended || buffer.closed {
                    return;
                }
            }
        })?;
        Ok(output)
    }

    /// None when the time is over, and nothing at all at the end.
    fn read(&self, what: Part, limit: i64) -> Option<Vec<u8>> {
        let mut end = 0;
        let ready = |b: &mut Buffer| {
            end = b.left().len();
            match what {
                Part::Some(max) => {
                    end = end.min(max);
                    return end > 0 || b.ended || b.closed;
                }
                Part::All => {
                    if b.limit < usize::MAX {
                        b.limit = usize::MAX;
                        self.changed.notify_all();
                    }
                    return b.ended || b.closed;
                }
                Part::Line => {}
            }
            let newline = b.left()[b.searched..].iter().position(|c| *c == b'\n');
            end = newline.map_or(end, |at| b.searched + at + 1);
            if newline.is_none() {
                b.searched = end;
                if end >= b.limit {
                    b.limit = b.limit.saturating_mul(2);
                    self.changed.notify_all();
                }
            }
            newline.is_some() || b.ended || b.closed
        };
        let (mut buffer, in_time) = wait_until(&self.changed, lock(&self.buffer), limit, ready);
        if !in_time {
            return None;
        }
        let read = buffer.take(end);
        buffer.searched = 0;
        // A long line may have raised it.
        if buffer.limit < usize::MAX {
            buffer.limit = BUFFER;
        }
        // Waking a thread for each line would cost more than reading it.
        if buffer.left().len() < buffer.limit {
            self.changed.notify_all();
        }
        Some(read)
    }

    fn close(&self) {
        lock(&self.buffer).closed = true;
        self.changed.notify_all();
    }
}

impl Running {
    /// Wait for a child with a group of its own and note how it ended, without reaping it.
    #[cfg(target_os = "linux")]
    fn note_end(&self, started: Instant) -> bool {
        // SAFETY: zero is a valid value for every field of both.
        let (mut info, mut used): (libc::siginfo_t, libc::rusage) = unsafe { std::mem::zeroed() };
        let how = libc::WEXITED | libc::WNOWAIT;
        loop {
            // SAFETY: both places outlive the call. The C library has no function for the fifth
            // argument, the time that the child has used.
            let done = unsafe {
                libc::syscall(
                    libc::SYS_waitid,
                    libc::P_PID,
                    self.pid,
                    &raw mut info,
                    how,
                    &raw mut used,
                )
            };
            if done == 0 {
                break;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return false;
            }
        }
        // SAFETY: the call has filled in what says how a child ended.
        let status = unsafe { info.si_status() };
        let exited = info.si_code == libc::CLD_EXITED;
        self.lingers.store(true, Ordering::SeqCst);
        *lock(&self.end) = Some(End {
            code: exited.then_some(status),
            signal: (!exited).then_some(status),
            user: time(used.ru_utime),
            system: time(used.ru_stime),
            wall: started.elapsed(),
            peak_kib: peak_kib(&used),
        });
        self.ended.notify_all();
        true
    }

    /// How the child ended, which has, without reaping it.
    #[cfg(target_os = "macos")]
    #[allow(deprecated)] // The clock of the processor has no other declaration in `libc`.
    fn end_of_ended(&self, started: Instant) -> End {
        // SAFETY: zero is a valid value for every field of all four.
        let (mut info, mut used, mut base, mut about): (
            libc::siginfo_t,
            libc::rusage_info_v0,
            libc::mach_timebase_info,
            libc::proc_bsdinfo,
        ) = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let how = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
        // SAFETY: the places outlive the calls, and are of the kind that is named.
        let told = unsafe {
            libc::waitid(libc::P_PID, self.pid, &mut info, how);
            libc::proc_pid_rusage(
                self.pid as libc::c_int,
                libc::RUSAGE_INFO_V0,
                (&raw mut used).cast(),
            );
            libc::mach_timebase_info(&mut base);
            // The one says: ended programs too.
            libc::proc_pidinfo(
                self.pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                1,
                (&raw mut about).cast(),
                size,
            )
        };
        // The times are in ticks of the processor's clock.
        let time = |ticks: u64| {
            let nanos = u128::from(ticks) * u128::from(base.numer) / u128::from(base.denom.max(1));
            Duration::from_nanos(nanos as u64)
        };
        let exited = info.si_code == libc::CLD_EXITED;
        // `waitid` does not say which signal it was.
        let status = about.pbi_xstatus as libc::c_int;
        let signal = match told == size && libc::WIFSIGNALED(status) {
            true => libc::WTERMSIG(status),
            false => info.si_status,
        };
        End {
            code: exited.then_some(info.si_status),
            signal: (!exited).then_some(signal),
            user: time(used.ri_user_time),
            system: time(used.ri_system_time),
            wall: started.elapsed(),
            peak_kib: 0,
        }
    }

    /// Wait for the child and note how it ended.
    #[cfg(unix)]
    fn reap(&self, started: Instant) {
        #[cfg(target_os = "linux")]
        if self.own_group && self.note_end(started) {
            return;
        }
        let pid = self.pid as libc::pid_t;
        let mut pause = Duration::from_micros(50);
        loop {
            #[cfg(target_os = "linux")]
            {
                // This waits without reaping, so that the number stays taken until `end` is held.
                let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
                let how = libc::WEXITED | libc::WNOWAIT;
                // SAFETY: `info` has room for the answer, which is not read.
                unsafe { libc::waitid(libc::P_PID, self.pid, info.as_mut_ptr(), how) };
            }
            let mut end = lock(&self.end);
            #[cfg(target_os = "macos")]
            if self.own_group && has_ended(pid) && others_in_group(self.pid) {
                *end = Some(self.end_of_ended(started));
                self.lingers.store(true, Ordering::SeqCst);
                self.ended.notify_all();
                return;
            }
            let mut status = 0;
            // SAFETY: zero is a valid value for every field.
            let mut used: libc::rusage = unsafe { std::mem::zeroed() };
            // SAFETY: both places outlive the call.
            let found = unsafe { libc::wait4(pid, &mut status, libc::WNOHANG, &mut used) };
            if found == 0
                || found < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {
                drop(end);
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(2));
                continue;
            }
            // Someone else may have reaped it (`found` is -1): then nothing is known.
            let known = found == pid;
            *end = Some(End {
                code: (known && libc::WIFEXITED(status)).then(|| libc::WEXITSTATUS(status)),
                signal: (known && libc::WIFSIGNALED(status)).then(|| libc::WTERMSIG(status)),
                user: time(used.ru_utime),
                system: time(used.ru_stime),
                wall: started.elapsed(),
                peak_kib: peak_kib(&used),
            });
            self.ended.notify_all();
            return;
        }
    }

    #[cfg(not(unix))]
    fn reap(&self, started: Instant) {
        let mut pause = Duration::from_micros(50);
        loop {
            let found = lock(&self.child).try_wait();
            if let Ok(None) = found {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(2));
                continue;
            }
            *lock(&self.end) = Some(End {
                code: found.ok().flatten().and_then(|status| status.code()),
                wall: started.elapsed(),
                ..End::default()
            });
            self.ended.notify_all();
            return;
        }
    }

    /// The end of its input is how many programs know that they are done, so a closed child gets
    /// it. Who writes at the moment calls this afterwards.
    fn close_input(&self) {
        if self.closed.load(Ordering::SeqCst)
            && let Ok(mut input) = self.input.try_lock()
        {
            input.take();
        }
    }

    /// Send a signal, to the whole group if there is one. Whether anybody was still there.
    #[cfg(unix)]
    fn signal(&self, signal: i32) -> io::Result<bool> {
        let end = lock(&self.end);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let lingers = self.lingers.load(Ordering::SeqCst);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let lingers = false;
        if end.is_some() && !lingers {
            return Ok(false);
        }
        if lingers && !others_in_group(self.pid) {
            return Ok(false);
        }
        let pid = self.pid as libc::pid_t;
        let to = if self.own_group { -pid } else { pid };
        // SAFETY: the child has not been reaped, so the number is still its own.
        if unsafe { libc::kill(to, signal) } == 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        // Some systems say this of a group in which every program has ended.
        if self.own_group && error.raw_os_error() == Some(libc::EPERM) && has_ended(pid) {
            return Ok(false);
        }
        Err(error)
    }

    /// There are no signals: every one ends the child.
    #[cfg(not(unix))]
    fn signal(&self, _signal: i32) -> io::Result<bool> {
        if lock(&self.end).is_some() {
            return Ok(false);
        }
        lock(&self.child).kill().map(|()| true)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Running {
    fn drop(&mut self) {
        if self.lingers.load(Ordering::SeqCst) {
            // SAFETY: the child has ended and was not reaped, so the number is still its own.
            unsafe { libc::waitpid(self.pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) };
        }
    }
}

#[cfg(unix)]
fn time(t: libc::timeval) -> Duration {
    Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
}

/// Has the child ended? It is not reaped.
#[cfg(unix)]
fn has_ended(pid: libc::pid_t) -> bool {
    // SAFETY: zero is a valid value for every field.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let how = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
    // SAFETY: `info` outlives the call.
    let done = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, how) };
    // macOS tells of children that are only stopped, too.
    let ended = [libc::CLD_EXITED, libc::CLD_KILLED, libc::CLD_DUMPED];
    done == 0 && info.si_signo != 0 && ended.contains(&info.si_code)
}

/// Does a program run in the group of the ended child `leader`? A signal reaches ended programs
/// too, so that sending one does not tell.
#[cfg(target_os = "linux")]
fn others_in_group(leader: u32) -> bool {
    let Ok(all) = std::fs::read_dir("/proc") else {
        return true;
    };
    let mut stats = all.flatten().filter_map(|process| {
        let name = process.file_name();
        name.to_str()?.parse::<u32>().ok()?;
        std::fs::read_to_string(process.path().join("stat")).ok()
    });
    stats.any(|stat| {
        // The name of the program, in parentheses, may hold anything.
        let mut fields = stat.rsplit(')').next().unwrap_or("").split_whitespace();
        let runs = fields
            .next()
            .is_some_and(|state| state != "Z" && state != "X");
        runs && fields.nth(1).and_then(|group| group.parse().ok()) == Some(leader)
    })
}

/// Does a program run in the group of the ended child `leader`? macOS counts no ended ones.
#[cfg(target_os = "macos")]
fn others_in_group(leader: u32) -> bool {
    // SAFETY: signal 0 is not sent, it only asks.
    unsafe { libc::kill(-(leader as libc::pid_t), 0) == 0 }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn others_in_group(_leader: u32) -> bool {
    false
}

/// Outside Linux a new pipe is closed in new programs only a moment after it was made. A program
/// that starts in between would keep it open.
fn starting() -> Option<MutexGuard<'static, ()>> {
    static STARTING: Mutex<()> = Mutex::new(());
    (!cfg!(target_os = "linux")).then(|| lock(&STARTING))
}

/// Start `cmd`. The error says which of the program and the directory is missing.
pub(super) fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let one_at_a_time = starting();
    let child = cmd.spawn();
    drop(one_at_a_time);
    child.map_err(|e| match cmd.get_current_dir() {
        Some(dir) if e.kind() == io::ErrorKind::NotFound && !dir.is_dir() => io::Error::new(
            io::ErrorKind::NotFound,
            format!("there is no directory `{}`", dir.display()),
        ),
        _ => e,
    })
}

fn output(mode: i64) -> Stdio {
    match mode {
        1 => Stdio::inherit(),
        2 => Stdio::piped(),
        _ => Stdio::null(),
    }
}

/// The same place as the standard output of this program.
fn our_stdout() -> io::Result<Stdio> {
    #[cfg(unix)]
    let same = std::os::fd::AsFd::as_fd(&io::stdout()).try_clone_to_owned();
    #[cfg(windows)]
    let same = std::os::windows::io::AsHandle::as_handle(&io::stdout()).try_clone_to_owned();
    same.map(Stdio::from)
}

/// A command from the first four arguments: program, arguments, directory, variables.
pub(super) fn command(program: &str, args: &Value, cwd: &str, vars: Option<&Value>) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(crate::db::params(Some(args)).iter().map(Value::as_str));
    if !cwd.is_empty() {
        cmd.current_dir(cwd);
    }
    // A server's worker is told what it is through these; programs it starts are not workers.
    cmd.env_remove(srv_workers::INDEX)
        .env_remove(srv_workers::SOCKETS);
    if let Some(Value::Map(vars) | Value::Struct { fields: vars, .. }) = vars {
        cmd.envs(vars.iter().map(|(k, v)| (k, v.as_str())));
    }
    cmd
}

/// `sys_child_start(program, args, cwd, env, bare, stdin, stdout, stderr, group)`. `bare`: the child
/// gets the variables in `env` and no others. A stream is 0 for nothing, 1 for that of this program
/// and 2 for a pipe; 3 for the standard error means where the output goes. `group`: signals go to
/// everything that the child starts too.
fn start(args: &[Value]) -> io::Result<i64> {
    let none = Value::Null;
    let bare = args.get(4).is_some_and(Value::as_bool);
    let mut cmd = command(
        &arg_str(args, 0),
        args.get(1).unwrap_or(&none),
        &arg_str(args, 2),
        args.get(3).filter(|_| !bare),
    );
    if bare {
        cmd.env_clear();
        if let Some(Value::Map(vars) | Value::Struct { fields: vars, .. }) = args.get(3) {
            cmd.envs(vars.iter().map(|(k, v)| (k, v.as_str())));
        }
    }
    let [stdin, stdout, stderr] = [5, 6, 7].map(|at| arg_int(args, at));
    #[cfg(unix)]
    let own_group = args.get(8).is_some_and(Value::as_bool);
    cmd.stdin(output(stdin)).stdout(output(stdout));
    let mut both: Option<PipeReader> = None;
    match (stderr, stdout) {
        (3, 1) => {
            cmd.stderr(our_stdout()?);
        }
        (3, 2) => {
            let (reader, writer) = io::pipe()?;
            cmd.stdout(writer.try_clone()?).stderr(writer);
            both = Some(reader);
        }
        _ => {
            cmd.stderr(output(stderr));
        }
    }
    #[cfg(unix)]
    if own_group {
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    }
    let started = Instant::now();
    let mut child = spawn(&mut cmd)?;
    // The command holds ends of the pipes, which would keep them open.
    drop(cmd);
    let pipes = match follow(&mut child, both) {
        Ok(pipes) => pipes,
        Err(e) => {
            // Nobody could say how it goes on.
            _ = child.kill();
            _ = child.wait();
            return Err(e);
        }
    };
    let running = Arc::new(Running {
        pid: child.id(),
        #[cfg(unix)]
        own_group,
        input: Mutex::new(child.stdin.take()),
        closed: AtomicBool::new(false),
        #[cfg(unix)]
        open: Mutex::new(Some(pipes.open)),
        outputs: pipes.outputs,
        end: Mutex::default(),
        ended: Condvar::new(),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        lingers: AtomicBool::new(false),
        #[cfg(not(unix))]
        child: Mutex::new(child),
    });
    let waited = Arc::clone(&running);
    let waits = thread::Builder::new().spawn(move || waited.reap(started));
    if let Err(e) = waits {
        // 9 is `SIGKILL`.
        _ = running.signal(9);
        running.reap(started);
        return Err(e);
    }
    Ok(register_child(running))
}

struct Pipes {
    outputs: [Option<Arc<Output>>; 2],
    #[cfg(unix)]
    open: io::PipeWriter,
}

/// Read the outputs of a new child, each in a thread of its own.
fn follow(child: &mut Child, both: Option<PipeReader>) -> io::Result<Pipes> {
    #[cfg(unix)]
    let (closed, open) = io::pipe()?;
    macro_rules! output {
        ($pipe:expr) => {
            Output::follow(
                $pipe,
                #[cfg(unix)]
                closed.try_clone()?,
            )?
        };
    }
    let out = match (both, child.stdout.take()) {
        (Some(reader), _) => Some(output!(reader)),
        (None, Some(pipe)) => Some(output!(pipe)),
        (None, None) => None,
    };
    let errors = match child.stderr.take() {
        Some(pipe) => Some(output!(pipe)),
        None => None,
    };
    Ok(Pipes {
        outputs: [out, errors],
        #[cfg(unix)]
        open,
    })
}

fn register_child(running: Arc<Running>) -> i64 {
    let mut children = lock(&CHILDREN);
    children.last += 1;
    let handle = children.last;
    children.running.insert(handle, running);
    handle
}

fn child(args: &[Value]) -> Result<Arc<Running>, Value> {
    let running = lock(&CHILDREN).running.get(&arg_int(args, 0)).cloned();
    running.ok_or_else(|| err_val("the child process is closed"))
}

fn failed(error: impl std::fmt::Display) -> Value {
    err_val(error.to_string())
}

fn or_error(result: Result<Value, Value>) -> Value {
    result.unwrap_or_else(|error| error)
}

pub(super) fn register(env: &mut HostEnv) {
    env.register_fn(
        "sys_child_start",
        waits(|args| match start(args) {
            Ok(handle) => Value::Int(handle),
            Err(e) => err_val(format!("{}: {e}", arg_str(args, 0))),
        }),
    );
    env.register_fn(
        "sys_child_pid",
        cb(|args| or_error(child(args).map(|c| Value::Int(c.pid.into())))),
    );
    // sys_child_write(child, data)
    env.register_fn(
        "sys_child_write",
        waits(|args| {
            or_error(child(args).and_then(|c| {
                let mut input = lock(&c.input);
                let pipe = input.as_mut();
                let pipe = pipe.ok_or_else(|| err_val("the input of the child is closed"))?;
                let data = payload_ref(args.get(1));
                let done = pipe.write_all(&data).and_then(|()| pipe.flush());
                drop(input);
                c.close_input();
                done.map(|()| Value::Bool(true)).map_err(failed)
            }))
        }),
    );
    env.register_fn(
        "sys_child_end_input",
        waits(|args| or_error(child(args).map(|c| Value::Bool(lock(&c.input).take().is_some())))),
    );
    // sys_child_read(child, 0 for the output or 1 for the errors, max, limit in ms): `max` is 0
    // for a line and below 0 for everything up to the end.
    env.register_fn(
        "sys_child_read",
        cb(|args| {
            or_error(child(args).and_then(|c| {
                let which = usize::from(arg_int(args, 1) != 0);
                let output = c.outputs[which].as_ref();
                let output = output.ok_or_else(|| err_val("that output is not a pipe"))?;
                let what = match arg_int(args, 2) {
                    0 => Part::Line,
                    max => usize::try_from(max).map_or(Part::All, Part::Some),
                };
                // Mostly there is something, and then no other task has to take over.
                let limit = arg_int(args, 3);
                let read = output.read(what, 0).or_else(|| match limit {
                    0 => None,
                    _ => super_runtime::sched::blocking(|| output.read(what, limit)),
                });
                Ok(read.map_or(Value::Null, Value::from))
            }))
        }),
    );
    // sys_child_wait(child, limit in ms) -> {code, signal, user_ns, system_ns, wall_ns, peak_kib} or none
    env.register_fn(
        "sys_child_wait",
        waits(|args| {
            or_error(child(args).map(|c| {
                let limit = arg_int(args, 1);
                let (end, _) = wait_until(&c.ended, lock(&c.end), limit, |end| end.is_some());
                let Some(end) = *end else {
                    return Value::Null;
                };
                let int = |n: Option<i32>, none: i64| Value::Int(n.map_or(none, i64::from));
                let ns = |d: Duration| Value::Int(d.as_nanos() as i64);
                Value::record([
                    ("code", int(end.code, -1)),
                    ("signal", int(end.signal, 0)),
                    ("user_ns", ns(end.user)),
                    ("system_ns", ns(end.system)),
                    ("wall_ns", ns(end.wall)),
                    ("peak_kib", Value::Int(end.peak_kib)),
                ])
            }))
        }),
    );
    // sys_child_signal(child, signal) -> whether the child was still there
    env.register_fn(
        "sys_child_signal",
        cb(|args| {
            or_error(child(args).and_then(|c| {
                let sent = c.signal(arg_int(args, 1) as i32);
                sent.map(Value::Bool).map_err(failed)
            }))
        }),
    );
    // sys_child_close(child): the child itself goes on.
    env.register_fn(
        "sys_child_close",
        cb(|args| {
            let gone = lock(&CHILDREN).running.remove(&arg_int(args, 0));
            let Some(gone) = gone else {
                return Value::Bool(false);
            };
            gone.outputs.iter().flatten().for_each(|o| o.close());
            #[cfg(unix)]
            lock(&gone.open).take();
            gone.closed.store(true, Ordering::SeqCst);
            gone.close_input();
            Value::Bool(true)
        }),
    );
}
