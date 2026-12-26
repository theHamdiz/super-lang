//! Handles for sessions and pools of any server protocol.
//!
//! A pool hands a connection to one task at a time, replaces the ones that died, and never lets a
//! transaction or session setting leak from one user of a connection to the next.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::LocalKey;
use std::time::{Duration, Instant};

use super_runtime::Value;

use super::lock;
use super::wire::{Fail, ServerError, Wire};

/// One logged-in connection.
pub trait Link: Sized + Send + 'static {
    const DRIVER: &'static str;
    type Config: Send + Sync;

    fn connect(config: &Self::Config) -> Wire<Self>;
    /// How long a caller waits for a free pool connection.
    fn patience(config: &Self::Config) -> Duration;
    fn broken(&self) -> bool;
    /// Cheap check of a connection that has been idle. Answers in bounded time.
    fn alive(&mut self, idle: Duration) -> bool;
    /// Undo what the last user left behind, in bounded time. After a single statement its text tells
    /// whether there can be anything. `pinned` is for a user who held the session for any number of
    /// statements: everything is undone then.
    fn reset(&mut self, pinned: bool) -> Wire<()>;
    fn close(&mut self);
    /// The last failure seen by the current task. A task keeps its thread until it ends.
    fn last_error() -> &'static LocalKey<RefCell<ServerError>>;
}

/// Turn a failure into its text, remembering the details for `last_error`.
fn report<L: Link>(e: Fail) -> String {
    let text = e.text(L::DRIVER);
    L::last_error().with(|l| *l.borrow_mut() = e.into_error());
    text
}

struct State<L> {
    idle: Vec<(L, Instant)>,
    open: usize,
    closed: bool,
}

pub struct Pool<L: Link> {
    config: L::Config,
    size: usize,
    state: Mutex<State<L>>,
    freed: Condvar,
}

impl<L: Link> Pool<L> {
    fn get(&self, wait: Duration) -> Wire<L> {
        let until = Instant::now() + wait;
        let mut st = lock(&self.state);
        loop {
            if st.closed {
                return Err(Fail::Client("the pool is closed".into()));
            }
            while let Some((mut c, since)) = st.idle.pop() {
                drop(st);
                if c.alive(since.elapsed()) {
                    return Ok(c);
                }
                st = lock(&self.state);
                st.open -= 1;
            }
            if st.open < self.size {
                st.open += 1;
                drop(st);
                return L::connect(&self.config).inspect_err(|_| {
                    lock(&self.state).open -= 1;
                    self.freed.notify_one();
                });
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Fail::Client(format!(
                    "all {} pool connections are busy (waited {} ms)",
                    self.size,
                    wait.as_millis()
                )));
            }
            st = self
                .freed
                .wait_timeout(st, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn put(&self, mut c: L, pinned: bool) {
        let keep = !c.broken() && c.reset(pinned).is_ok() && !c.broken();
        let mut st = lock(&self.state);
        if keep && !st.closed {
            st.idle.push((c, Instant::now()));
        } else {
            st.open -= 1;
            drop(st);
            if keep {
                c.close();
            }
        }
        self.freed.notify_one();
    }

    fn close(&self) {
        let mut st = lock(&self.state);
        st.closed = true;
        let idle = std::mem::take(&mut st.idle);
        st.open -= idle.len();
        drop(st);
        self.freed.notify_all();
        for (mut c, _) in idle {
            c.close();
        }
    }
}

/// A connection held by one user: opened directly, or borrowed from a pool until it is closed.
struct Session<L: Link> {
    link: Option<L>,
    pool: Option<Arc<Pool<L>>>,
}

impl<L: Link> Drop for Session<L> {
    fn drop(&mut self) {
        if let Some(mut c) = self.link.take() {
            match &self.pool {
                Some(p) => p.put(c, true),
                None => c.close(),
            }
        }
    }
}

enum Target<L: Link> {
    Session(Arc<Mutex<Session<L>>>),
    Pool(Arc<Pool<L>>),
}

impl<L: Link> Clone for Target<L> {
    fn clone(&self) -> Self {
        match self {
            Self::Session(s) => Self::Session(Arc::clone(s)),
            Self::Pool(p) => Self::Pool(Arc::clone(p)),
        }
    }
}

/// The handles `.sr` code holds as integers.
pub struct Handles<L: Link> {
    targets: Mutex<HashMap<i64, Target<L>>>,
    next: AtomicI64,
}

impl<L: Link> Handles<L> {
    pub fn new() -> Self {
        Self {
            targets: Mutex::new(HashMap::new()),
            next: AtomicI64::new(1),
        }
    }

    fn add(&self, t: Target<L>) -> i64 {
        let h = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.targets).insert(h, t);
        h
    }

    fn session(&self, link: L, pool: Option<Arc<Pool<L>>>) -> i64 {
        self.add(Target::Session(Arc::new(Mutex::new(Session {
            link: Some(link),
            pool,
        }))))
    }

    fn target(&self, handle: i64) -> Wire<Target<L>> {
        lock(&self.targets)
            .get(&handle)
            .cloned()
            .ok_or_else(|| Fail::Client("the connection is closed".into()))
    }

    pub fn connect(&self, config: Result<L::Config, String>) -> Result<i64, String> {
        config
            .map_err(Fail::Client)
            .and_then(|c| L::connect(&c))
            .map(|c| self.session(c, None))
            .map_err(report::<L>)
    }

    /// Opens one connection at once, so a wrong url fails here and not on the first request.
    pub fn pool(&self, config: Result<L::Config, String>, size: i64) -> Result<i64, String> {
        let build = || {
            if !(1..=10_000).contains(&size) {
                return Err(Fail::Client("pool size must be between 1 and 10000".into()));
            }
            let config = config.map_err(Fail::Client)?;
            let first = L::connect(&config)?;
            Ok(self.add(Target::Pool(Arc::new(Pool {
                config,
                size: size as usize,
                state: Mutex::new(State {
                    idle: vec![(first, Instant::now())],
                    open: 1,
                    closed: false,
                }),
                freed: Condvar::new(),
            }))))
        };
        build().map_err(report::<L>)
    }

    /// Pin one of the pool's connections; closing the answered handle gives it back.
    pub fn acquire(&self, pool: i64, wait: Option<Duration>) -> Result<i64, String> {
        self.target(pool)
            .and_then(|t| match t {
                Target::Pool(p) => {
                    let c = p.get(wait.unwrap_or_else(|| L::patience(&p.config)))?;
                    Ok(self.session(c, Some(p)))
                }
                Target::Session(_) => Err(Fail::Client("not a pool".into())),
            })
            .map_err(report::<L>)
    }

    pub fn close(&self, handle: i64) -> bool {
        let gone = lock(&self.targets).remove(&handle);
        if let Some(Target::Pool(p)) = &gone {
            p.close();
        }
        gone.is_some()
    }

    /// Run `f` on the session behind `handle`, borrowing a connection when it is a pool.
    pub fn with<T>(&self, handle: i64, f: impl FnOnce(&mut L) -> Wire<T>) -> Result<T, String> {
        let run = || match self.target(handle)? {
            Target::Session(s) => {
                let mut s = lock(&s);
                match s.link.as_mut() {
                    Some(c) if !c.broken() => f(c),
                    _ => Err(Fail::Broken("the connection is closed".into())),
                }
            }
            Target::Pool(p) => {
                let mut c = p.get(L::patience(&p.config))?;
                let r = f(&mut c);
                p.put(c, false);
                r
            }
        };
        run().map_err(report::<L>)
    }

    pub fn last_error() -> Value {
        L::last_error().with(|l| l.borrow().clone()).into_record()
    }
}
