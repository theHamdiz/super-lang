//! Tasks, channels and shared cells.
//!
//! Tasks run on a pool of threads that starts empty and grows on demand. At most
//! `parallelism` tasks run at once; a task that waits (on another task, a channel, a
//! timer or a socket, see [`blocking`]) hands its place to the next one, so any number
//! of tasks may wait for each other without stalling the program.

use crate::value::Value;
use crate::vm::{RunError, VmError};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How long a thread without work stays around.
const KEEP_ALIVE: Duration = Duration::from_secs(5);

/// Every critical section below leaves its data consistent, so a panic elsewhere while
/// a lock was held is no reason to stop.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wait<'a, T>(condvar: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    condvar.wait(guard).unwrap_or_else(PoisonError::into_inner)
}

fn wait_for<'a, T>(
    condvar: &Condvar,
    guard: MutexGuard<'a, T>,
    time: Duration,
) -> (MutexGuard<'a, T>, bool) {
    let (guard, result) = condvar
        .wait_timeout(guard, time)
        .unwrap_or_else(PoisonError::into_inner);
    (guard, result.timed_out())
}

/// Atomic integer behind `shared 0`, on a cache line of its own.
#[repr(align(64))]
#[derive(Debug)]
pub struct SharedInt {
    value: AtomicI64,
}

impl SharedInt {
    pub fn new(v: i64) -> Self {
        Self {
            value: AtomicI64::new(v),
        }
    }

    #[inline]
    pub fn load(&self) -> i64 {
        self.value.load(Ordering::Acquire)
    }

    #[inline]
    pub fn store(&self, v: i64) {
        self.value.store(v, Ordering::Release);
    }

    #[inline]
    pub fn fetch_add(&self, delta: i64) -> i64 {
        self.value.fetch_add(delta, Ordering::AcqRel)
    }
}

/// Mutex-protected cell behind `shared` for every other type.
#[derive(Debug)]
pub struct SharedCell {
    value: Mutex<Value>,
}

impl SharedCell {
    pub fn new(v: Value) -> Self {
        Self {
            value: Mutex::new(v),
        }
    }

    pub fn load(&self) -> Value {
        lock(&self.value).clone()
    }

    pub fn store(&self, v: Value) {
        *lock(&self.value) = v;
    }

    pub fn with_mut<R>(&self, f: impl FnOnce(&mut Value) -> R) -> R {
        f(&mut lock(&self.value))
    }
}

/// A started task. Clones refer to the same task.
#[derive(Clone)]
pub struct TaskHandle {
    pub id: u64,
    held: Arc<Held>,
}

/// What a task returned, or the error that stopped it.
pub type TaskResult = Result<Value, RunError>;

/// What the handles of a task share. The result goes away with the last of them, and not when the
/// thread that ran the task gets to it: a value in it may have a `drop` method.
struct Held {
    task: Arc<Task>,
    /// Whether anybody asked for the result.
    observed: AtomicBool,
}

impl Drop for Held {
    fn drop(&mut self) {
        let left = std::mem::replace(&mut *lock(&self.task.progress), Progress::Left);
        if let (Progress::Ended(result), false) = (left, *self.observed.get_mut()) {
            nobody_waits(&result);
        }
    }
}

fn nobody_waits(result: &TaskResult) {
    if let Err(e) = result {
        eprintln!("error: a task that nothing waits for failed: {}", e.error);
    }
}

enum Progress {
    Running,
    Ended(TaskResult),
    /// There is no handle any more.
    Left,
}

/// The side of a task that runs it.
pub(crate) struct Task {
    progress: Mutex<Progress>,
    finished: Condvar,
    /// Run once the task has ended, however it ended.
    cleanups: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

impl Task {
    pub(crate) fn complete(&self, result: TaskResult) {
        let mut progress = lock(&self.progress);
        if matches!(*progress, Progress::Left) {
            drop(progress);
            nobody_waits(&result);
        } else {
            *progress = Progress::Ended(result);
            drop(progress);
            self.finished.notify_all();
        }
        self.run_cleanups();
    }

    fn run_cleanups(&self) {
        let cleanups = std::mem::take(&mut *lock(&self.cleanups));
        for f in cleanups {
            f();
        }
    }
}

impl std::fmt::Debug for TaskHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskHandle")
            .field("id", &self.id)
            .field("done", &self.is_done())
            .finish()
    }
}

impl TaskHandle {
    /// Whether both refer to the same task.
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.held, &other.held)
    }

    fn new(id: u64) -> Self {
        Self {
            id,
            held: Arc::new(Held {
                task: Arc::new(Task {
                    progress: Mutex::new(Progress::Running),
                    finished: Condvar::new(),
                    cleanups: Mutex::default(),
                }),
                observed: AtomicBool::new(false),
            }),
        }
    }

    /// Run `f` once the task has ended, also when it panicked.
    pub fn when_done(&self, f: impl FnOnce() + Send + 'static) {
        lock(&self.held.task.cleanups).push(Box::new(f));
        if self.is_done() {
            self.held.task.run_cleanups();
        }
    }

    /// Wait for the task and return its result.
    pub fn await_result(&self) -> TaskResult {
        self.held.observed.store(true, Ordering::Relaxed);
        if let Some(value) = self.try_result() {
            return value;
        }
        blocking(|| {
            let mut progress = lock(&self.held.task.progress);
            loop {
                if let Progress::Ended(result) = &*progress {
                    return result.clone();
                }
                progress = wait(&self.held.task.finished, progress);
            }
        })
    }

    pub fn is_done(&self) -> bool {
        matches!(*lock(&self.held.task.progress), Progress::Ended(_))
    }

    pub fn try_result(&self) -> Option<TaskResult> {
        match &*lock(&self.held.task.progress) {
            Progress::Ended(result) => Some(result.clone()),
            _ => None,
        }
    }
}

/// Wakes a `select` that waits on several channels.
#[derive(Default)]
struct Waker {
    woken: Mutex<bool>,
    changed: Condvar,
}

impl Waker {
    fn wake(&self) {
        *lock(&self.woken) = true;
        self.changed.notify_all();
    }

    /// Wait for a wake-up, at most until `deadline`, and consume it.
    fn sleep(&self, deadline: Option<Instant>) {
        let mut woken = lock(&self.woken);
        while !*woken {
            woken = match deadline {
                None => wait(&self.changed, woken),
                Some(at) => {
                    let left = at.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    wait_for(&self.changed, woken, left).0
                }
            };
        }
        *woken = false;
    }
}

/// Bounded queue between tasks, for any number of senders and receivers.
pub struct Channel {
    capacity: usize,
    state: Mutex<ChannelState>,
    not_full: Condvar,
    not_empty: Condvar,
}

struct ChannelState {
    items: VecDeque<Value>,
    closed: bool,
    selects: Vec<Arc<Waker>>,
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Channel")
            .field("capacity", &self.capacity)
            .field("len", &self.len())
            .field("closed", &self.is_closed())
            .finish()
    }
}

/// Outcome of a receive that does not wait.
pub enum Polled {
    Value(Value),
    Empty,
    /// Closed, and everything sent before that has been received.
    Closed,
}

impl Channel {
    pub fn with_capacity(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            capacity: capacity.max(1),
            state: Mutex::new(ChannelState {
                items: VecDeque::new(),
                closed: false,
                selects: Vec::new(),
            }),
            not_full: Condvar::new(),
            not_empty: Condvar::new(),
        })
    }

    fn push(&self, state: &mut ChannelState, value: Value) {
        state.items.push_back(value);
        self.not_empty.notify_one();
        state.selects.iter().for_each(|w| w.wake());
    }

    /// Queue `value`, waiting while the channel is full. Gives it back if the channel is closed.
    pub fn send(&self, value: Value) -> Result<(), Value> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(value);
        }
        if state.items.len() < self.capacity {
            self.push(&mut state, value);
            return Ok(());
        }
        drop(state);
        blocking(|| {
            let mut state = lock(&self.state);
            while state.items.len() >= self.capacity && !state.closed {
                state = wait(&self.not_full, state);
            }
            if state.closed {
                return Err(value);
            }
            self.push(&mut state, value);
            Ok(())
        })
    }

    /// Queue `value` if there is room.
    pub fn try_send(&self, value: Value) -> Result<(), Value> {
        let mut state = lock(&self.state);
        if state.closed || state.items.len() >= self.capacity {
            return Err(value);
        }
        self.push(&mut state, value);
        Ok(())
    }

    /// The next value, waiting for one. `None` once the channel is closed and empty.
    pub fn recv(&self) -> Option<Value> {
        match self.poll() {
            Polled::Value(value) => return Some(value),
            Polled::Closed => return None,
            Polled::Empty => {}
        }
        blocking(|| {
            let mut state = lock(&self.state);
            loop {
                if let Some(value) = state.items.pop_front() {
                    self.not_full.notify_one();
                    return Some(value);
                }
                if state.closed {
                    return None;
                }
                state = wait(&self.not_empty, state);
            }
        })
    }

    pub fn poll(&self) -> Polled {
        let mut state = lock(&self.state);
        match state.items.pop_front() {
            Some(value) => {
                self.not_full.notify_one();
                Polled::Value(value)
            }
            None if state.closed => Polled::Closed,
            None => Polled::Empty,
        }
    }

    pub fn try_recv(&self) -> Option<Value> {
        match self.poll() {
            Polled::Value(value) => Some(value),
            Polled::Empty | Polled::Closed => None,
        }
    }

    pub fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        state.selects.iter().for_each(|w| w.wake());
        self.not_full.notify_all();
        self.not_empty.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    pub fn len(&self) -> usize {
        lock(&self.state).items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn watch(&self, waker: &Arc<Waker>) {
        lock(&self.state).selects.push(Arc::clone(waker));
    }

    fn unwatch(&self, waker: &Arc<Waker>) {
        lock(&self.state).selects.retain(|w| !Arc::ptr_eq(w, waker));
    }
}

/// One arm of a `select`.
pub enum SelectArm {
    Recv(Arc<Channel>),
    After(Duration),
    /// Taken at once when no channel is ready.
    Else,
}

/// Index of the arm to run, with the received value for a channel arm (none if it is closed).
pub struct Selected {
    pub index: usize,
    pub value: Option<Value>,
}

/// Wait until an arm is ready. Arms that are ready together are taken in source order.
pub fn select(arms: &[SelectArm]) -> Selected {
    let ready = || {
        arms.iter().enumerate().find_map(|(index, arm)| match arm {
            SelectArm::Recv(channel) => match channel.poll() {
                Polled::Value(value) => Some(Selected {
                    index,
                    value: Some(value),
                }),
                Polled::Closed => Some(Selected { index, value: None }),
                Polled::Empty => None,
            },
            SelectArm::After(_) | SelectArm::Else => None,
        })
    };
    let start = Instant::now();
    if let Some(selected) = ready() {
        return selected;
    }
    if let Some(index) = arms.iter().position(|a| matches!(a, SelectArm::Else)) {
        return Selected { index, value: None };
    }
    // A timer too far away to represent never fires.
    let timer = arms
        .iter()
        .enumerate()
        .filter_map(|(index, arm)| match arm {
            SelectArm::After(time) => Some((start.checked_add(*time)?, index)),
            SelectArm::Recv(_) | SelectArm::Else => None,
        });
    let timer = timer.min();
    let channels = || {
        arms.iter().filter_map(|arm| match arm {
            SelectArm::Recv(channel) => Some(channel),
            SelectArm::After(_) | SelectArm::Else => None,
        })
    };
    let waker = Arc::new(Waker::default());
    channels().for_each(|c| c.watch(&waker));
    let selected = blocking(|| {
        loop {
            if let Some(selected) = ready() {
                return selected;
            }
            if let Some((at, index)) = timer
                && Instant::now() >= at
            {
                return Selected { index, value: None };
            }
            waker.sleep(timer.map(|(at, _)| at));
        }
    });
    channels().for_each(|c| c.unwatch(&waker));
    selected
}

type Job = Box<dyn FnOnce() + Send>;

struct Pool {
    parallelism: usize,
    state: Mutex<PoolState>,
    work: Condvar,
}

#[derive(Default)]
struct PoolState {
    queue: VecDeque<Job>,
    /// Threads waiting for work.
    idle: usize,
    /// Threads running a job that is not waiting for anything.
    running: usize,
    closed: bool,
}

impl PoolState {
    /// Whether a queued job needs a thread that does not exist yet.
    fn short_of_threads(&self, parallelism: usize) -> bool {
        self.queue.len() > self.idle && self.running < parallelism
    }
}

thread_local! {
    /// The pool this thread works for, unless its task is waiting.
    static CURRENT: RefCell<Option<Arc<Pool>>> = const { RefCell::new(None) };
}

impl Pool {
    /// Start a thread for queued work if one is missing. Returns false when the system has none left.
    fn grow(self: &Arc<Self>, mut state: MutexGuard<'_, PoolState>) -> bool {
        if !state.short_of_threads(self.parallelism) {
            return true;
        }
        state.running += 1;
        drop(state);
        let pool = Arc::clone(self);
        let started = thread::Builder::new()
            .name("super-task".into())
            .spawn(move || pool.work());
        if started.is_err() {
            lock(&self.state).running -= 1;
        }
        started.is_ok()
    }

    /// Body of a pool thread, which counts as running when it starts.
    fn work(self: Arc<Self>) {
        CURRENT.set(Some(Arc::clone(&self)));
        let mut state = lock(&self.state);
        loop {
            // Tasks that stopped waiting can leave more threads running than wanted.
            if state.running <= self.parallelism
                && let Some(job) = state.queue.pop_front()
            {
                drop(state);
                job();
                state = lock(&self.state);
                continue;
            }
            state.running -= 1;
            if state.closed {
                return;
            }
            state.idle += 1;
            let (guard, timed_out) = wait_for(&self.work, state, KEEP_ALIVE);
            state = guard;
            state.idle -= 1;
            if timed_out && state.queue.is_empty() {
                return;
            }
            state.running += 1;
        }
    }
}

/// Run `f`, which may wait for something outside the current task. While it does, another
/// task takes this one's place in the pool. Outside a task this just runs `f`.
pub fn blocking<R>(f: impl FnOnce() -> R) -> R {
    /// Takes the place back, also when `f` panics.
    struct Resume(Arc<Pool>);
    impl Drop for Resume {
        fn drop(&mut self) {
            lock(&self.0.state).running += 1;
            CURRENT.set(Some(Arc::clone(&self.0)));
        }
    }
    let Some(pool) = CURRENT.take() else {
        return f();
    };
    let mut state = lock(&pool.state);
    state.running -= 1;
    if !state.queue.is_empty() {
        pool.work.notify_one();
    }
    pool.grow(state);
    let _resume = Resume(pool);
    f()
}

/// The result of `f`, also when it panics.
pub(crate) fn guarded(f: impl FnOnce() -> TaskResult) -> TaskResult {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        let text = payload.downcast_ref::<String>().map(String::as_str);
        let text = text.or_else(|| payload.downcast_ref::<&str>().copied());
        let text = format!("internal error in a task: {}", text.unwrap_or("panic"));
        Err(RunError::from(VmError::Runtime(text)))
    })
}

/// Runs the tasks of one program.
pub struct Scheduler {
    /// Tells programs in one process apart.
    pub(crate) program: NonZeroU64,
    pool: Arc<Pool>,
    next_task: AtomicU64,
}

impl Scheduler {
    /// A scheduler that runs up to `parallelism` tasks at a time. Threads start when needed.
    pub fn new(parallelism: usize) -> Arc<Self> {
        static PROGRAMS: AtomicU64 = AtomicU64::new(1);
        Arc::new(Self {
            program: NonZeroU64::new(PROGRAMS.fetch_add(1, Ordering::Relaxed))
                .unwrap_or(NonZeroU64::MIN),
            pool: Arc::new(Pool {
                parallelism: parallelism.max(1),
                state: Mutex::default(),
                work: Condvar::new(),
            }),
            next_task: AtomicU64::new(1),
        })
    }

    /// As many tasks at a time as there are cores.
    pub fn for_this_machine() -> Arc<Self> {
        Self::new(std::thread::available_parallelism().map_or(4, |n| n.get()))
    }

    /// Start `f` as a task. A panic in it becomes the error result of the task.
    pub fn spawn_task(&self, f: impl FnOnce() -> TaskResult + Send + 'static) -> TaskHandle {
        self.spawn_job(|task| task.complete(guarded(f)))
    }

    /// Start `f` as the task that it gets, and which it has to complete.
    pub(crate) fn spawn_job(&self, f: impl FnOnce(&Task) + Send + 'static) -> TaskHandle {
        let handle = TaskHandle::new(self.next_task.fetch_add(1, Ordering::Relaxed));
        let task = Arc::clone(&handle.held.task);
        let job = Box::new(move || f(&task));
        let mut state = lock(&self.pool.state);
        state.queue.push_back(job);
        self.pool.work.notify_one();
        if !self.pool.grow(state) {
            // The system is out of threads: do some of the work here.
            let job = lock(&self.pool.state).queue.pop_front();
            if let Some(job) = job {
                job();
            }
        }
        handle
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        lock(&self.pool.state).closed = true;
        self.pool.work.notify_all();
    }
}

/// `after` and `sleep` amounts: a duration, or a plain number of milliseconds.
pub fn duration_from_value(v: &Value) -> Duration {
    match v {
        Value::Duration(ns) => Duration::from_nanos(u64::try_from(*ns).unwrap_or(0)),
        Value::Int(ms) => Duration::from_millis(u64::try_from(*ms).unwrap_or(0)),
        Value::Float(ms) => Duration::try_from_secs_f64(ms / 1000.0).unwrap_or_default(),
        _ => Duration::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(v: i64) -> Value {
        Value::Int(v)
    }

    fn done(task: &TaskHandle) -> i64 {
        task.await_result().unwrap().as_int()
    }

    #[test]
    fn a_closed_channel_still_delivers_what_was_sent() {
        let ch = Channel::with_capacity(2);
        ch.send(int(1)).unwrap();
        ch.send(int(2)).unwrap();
        assert!(ch.try_send(int(3)).is_err());
        ch.close();
        assert!(ch.send(int(4)).is_err());
        assert_eq!(ch.recv().unwrap().as_int(), 1);
        assert_eq!(ch.recv().unwrap().as_int(), 2);
        assert!(ch.recv().is_none());
    }

    #[test]
    fn more_waiting_tasks_than_places_still_finish() {
        let sched = Scheduler::new(2);
        let ch = Channel::with_capacity(1);
        // All of these wait for a sender that is queued behind them.
        let receivers: Vec<_> = (0..100)
            .map(|_| {
                let ch = Arc::clone(&ch);
                sched.spawn_task(move || Ok(ch.recv().unwrap_or(int(-1))))
            })
            .collect();
        let sender = sched.spawn_task(move || {
            for i in 0..100 {
                ch.send(int(i)).unwrap();
            }
            Ok(int(0))
        });
        assert_eq!(receivers.iter().map(done).sum::<i64>(), 4950);
        assert_eq!(done(&sender), 0);
    }

    #[test]
    fn tasks_may_wait_for_tasks_they_start() {
        fn tree(sched: &Arc<Scheduler>, depth: usize) -> i64 {
            if depth == 0 {
                return 1;
            }
            let children: Vec<_> = (0..2)
                .map(|_| {
                    let inner = Arc::clone(sched);
                    sched.spawn_task(move || Ok(int(tree(&inner, depth - 1))))
                })
                .collect();
            children.iter().map(done).sum()
        }
        assert_eq!(tree(&Scheduler::new(1), 7), 128);
    }

    #[test]
    fn a_panicking_task_reports_an_error() {
        let sched = Scheduler::new(1);
        let task = sched.spawn_task(|| panic!("boom"));
        let error = task.await_result().unwrap_err().error;
        assert!(error.to_string().contains("boom"), "{error}");
        assert_eq!(done(&sched.spawn_task(|| Ok(int(1)))), 1);
    }

    #[test]
    fn select_waits_for_a_channel_a_timer_or_neither() {
        let sched = Scheduler::new(2);
        let (a, b) = (Channel::with_capacity(1), Channel::with_capacity(1));
        let arms = |last| {
            [
                SelectArm::Recv(Arc::clone(&a)),
                SelectArm::Recv(Arc::clone(&b)),
                last,
            ]
        };
        assert_eq!(select(&arms(SelectArm::Else)).index, 2);
        assert_eq!(
            select(&arms(SelectArm::After(Duration::from_millis(5)))).index,
            2
        );
        let sender = Arc::clone(&b);
        sched.spawn_task(move || {
            thread::sleep(Duration::from_millis(20));
            sender.send(int(7)).unwrap();
            Ok(int(0))
        });
        let got = select(&arms(SelectArm::After(Duration::from_secs(60))));
        assert_eq!((got.index, got.value.unwrap().as_int()), (1, 7));
        a.close();
        let got = select(&arms(SelectArm::Else));
        assert!(got.index == 0 && got.value.is_none());
    }
}
