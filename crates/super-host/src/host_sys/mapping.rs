//! `std.sys.mmap`: files and shared memory in the address space.
//!
//! A mapping stays until its handle is closed. Every access goes through it, so it cannot reach
//! past the end or into a mapping that is gone. The system ends a program that reads a page whose
//! part of the file was cut off in the meantime; that is so in every language.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use super_runtime::{HostEnv, Value};

use super::mem::{answer, copy_from, copy_to};
use super::{arg_bool, arg_int, arg_str, cb, payload_ref};

const READ: i64 = 1;
const WRITE: i64 = 2;
const EXEC: i64 = 4;

/// What a mapping is of.
enum Source<'a> {
    /// Memory that starts as zeros.
    Nothing,
    /// The file at a path.
    File(&'a str),
    /// Memory that programs share under a name.
    Named(&'a str),
}

struct Mapping {
    at: usize,
    size: usize,
    prot: i64,
    #[cfg(windows)]
    file: Option<std::fs::File>,
    /// What has the name of shared memory. The name goes with its last handle, even while the
    /// memory is still mapped.
    #[cfg(windows)]
    object: Option<std::os::windows::io::OwnedHandle>,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        if self.size > 0 {
            system::unmap(self);
        }
    }
}

impl Mapping {
    fn check(&self, need: i64, off: i64, n: usize) -> Result<usize, String> {
        if self.prot & need == 0 {
            let what = if need == READ { "readable" } else { "writable" };
            return Err(format!("mmap: region is not {what}"));
        }
        usize::try_from(off)
            .ok()
            .filter(|off| *off <= self.size && n <= self.size - off)
            .map(|off| self.at + off)
            .ok_or_else(|| {
                let what = if need == READ { "read" } else { "write" };
                format!("mmap: {what} out of range")
            })
    }
}

#[cfg(unix)]
mod system {
    use std::ffi::CString;
    use std::fs::{File, OpenOptions};
    use std::io::{Error, Result};
    use std::os::fd::{AsRawFd, FromRawFd};

    use super::{EXEC, Mapping, READ, Source, WRITE};

    fn named(name: &str, size: usize) -> Result<File> {
        let name = CString::new(name)?;
        let flags = libc::O_RDWR | libc::O_CREAT;
        // Apple declares the mode as one of any number of arguments, which are passed as an `int`.
        #[cfg(target_vendor = "apple")]
        let mode: libc::c_uint = 0o600;
        #[cfg(not(target_vendor = "apple"))]
        let mode: libc::mode_t = 0o600;
        #[cfg(not(target_os = "android"))]
        // SAFETY: `name` is a C string.
        let fd = unsafe { libc::shm_open(name.as_ptr(), flags, mode) };
        #[cfg(target_os = "android")]
        let fd = {
            _ = (name, flags, mode);
            return Err(Error::from(std::io::ErrorKind::Unsupported));
        };
        if fd < 0 {
            return Err(Error::last_os_error());
        }
        // SAFETY: the descriptor is new and belongs to nobody else.
        let file = unsafe { File::from_raw_fd(fd) };
        // macOS sets the size of such an object only once.
        if file.metadata()?.len() < size as u64 {
            file.set_len(size as u64)?;
        }
        Ok(file)
    }

    pub(super) fn map(
        source: &Source<'_>,
        size: usize,
        prot: i64,
        shared: bool,
    ) -> Result<Mapping> {
        let file = match source {
            Source::Nothing => None,
            Source::Named(name) => Some(named(name, size)?),
            Source::File(path) => {
                let write = shared && prot & WRITE != 0;
                Some(OpenOptions::new().read(true).write(write).open(path)?)
            }
        };
        let size = match (&file, source) {
            (Some(file), Source::File(_)) => usize::try_from(file.metadata()?.len())
                .map_err(|_| Error::from(std::io::ErrorKind::FileTooLarge))?,
            _ => size,
        };
        let mut mapping = Mapping { at: 0, size, prot };
        if size == 0 {
            return Ok(mapping);
        }
        let mut access = libc::PROT_NONE;
        for (bit, flag) in [
            (READ, libc::PROT_READ),
            (WRITE, libc::PROT_WRITE),
            (EXEC, libc::PROT_EXEC),
        ] {
            if prot & bit != 0 {
                access |= flag;
            }
        }
        let mut flags = if shared || matches!(source, Source::Named(_)) {
            libc::MAP_SHARED
        } else {
            libc::MAP_PRIVATE
        };
        if file.is_none() {
            flags |= libc::MAP_ANON;
        }
        let fd = file.as_ref().map_or(-1, AsRawFd::as_raw_fd);
        // SAFETY: the system picks an address where nothing is.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), size, access, flags, fd, 0) };
        if at == libc::MAP_FAILED {
            mapping.size = 0;
            return Err(Error::last_os_error());
        }
        mapping.at = at.expose_provenance();
        Ok(mapping)
    }

    pub(super) fn sync(mapping: &Mapping) -> Result<()> {
        let at = std::ptr::with_exposed_provenance_mut(mapping.at);
        // SAFETY: the range is a mapping that is still there.
        if unsafe { libc::msync(at, mapping.size, libc::MS_SYNC) } != 0 {
            return Err(Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn unmap(mapping: &mut Mapping) {
        let at = std::ptr::with_exposed_provenance_mut(mapping.at);
        // SAFETY: the range is a mapping, and nobody can use it after this.
        unsafe { libc::munmap(at, mapping.size) };
    }

    pub(super) fn forget(name: &str) -> Result<()> {
        let name = CString::new(name)?;
        #[cfg(not(target_os = "android"))]
        // SAFETY: `name` is a C string.
        if unsafe { libc::shm_unlink(name.as_ptr()) } != 0 {
            return Err(Error::last_os_error());
        }
        #[cfg(target_os = "android")]
        drop(name);
        Ok(())
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io::{Error, Result};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use super::{EXEC, Mapping, Source, WRITE};

    type Handle = *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileMappingW(
            file: Handle,
            attributes: *const c_void,
            protect: u32,
            size_high: u32,
            size_low: u32,
            name: *const u16,
        ) -> Handle;
        fn MapViewOfFile(
            mapping: Handle,
            access: u32,
            offset_high: u32,
            offset_low: u32,
            size: usize,
        ) -> *mut c_void;
        fn UnmapViewOfFile(at: *const c_void) -> i32;
        fn FlushViewOfFile(at: *const c_void, size: usize) -> i32;
        fn FlushFileBuffers(file: Handle) -> i32;
    }

    const PAGE_READONLY: u32 = 0x02;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_WRITECOPY: u32 = 0x08;
    /// From a protection to the same one with the right to run code.
    const TO_EXECUTE: u32 = 4;
    const FILE_MAP_COPY: u32 = 0x01;
    const FILE_MAP_WRITE: u32 = 0x02;
    const FILE_MAP_READ: u32 = 0x04;
    const FILE_MAP_EXECUTE: u32 = 0x20;
    const NO_FILE: Handle = std::ptr::without_provenance_mut(usize::MAX);

    pub(super) fn map(
        source: &Source<'_>,
        size: usize,
        prot: i64,
        shared: bool,
    ) -> Result<Mapping> {
        let (write, execute) = (prot & WRITE != 0, prot & EXEC != 0);
        let file = match source {
            Source::File(path) => {
                let mut open = OpenOptions::new();
                open.read(true).write(write && shared);
                if execute {
                    const GENERIC_READ: u32 = 0x8000_0000;
                    const GENERIC_WRITE: u32 = 0x4000_0000;
                    const GENERIC_EXECUTE: u32 = 0x2000_0000;
                    let more = if write && shared { GENERIC_WRITE } else { 0 };
                    use std::os::windows::fs::OpenOptionsExt;
                    open.access_mode(GENERIC_READ | GENERIC_EXECUTE | more);
                }
                Some(open.open(path)?)
            }
            _ => None,
        };
        let size = match &file {
            Some(file) => usize::try_from(file.metadata()?.len())
                .map_err(|_| Error::from(std::io::ErrorKind::FileTooLarge))?,
            None => size,
        };
        let mut mapping = Mapping {
            at: 0,
            size: 0,
            prot,
            file,
            object: None,
        };
        if size == 0 {
            return Ok(mapping);
        }
        let copy = write && !shared && mapping.file.is_some();
        let protect = match (write, copy) {
            (_, true) => PAGE_WRITECOPY,
            (true, _) => PAGE_READWRITE,
            _ => PAGE_READONLY,
        };
        let protect = if execute {
            protect << TO_EXECUTE
        } else {
            protect
        };
        let access = match (write, copy) {
            (_, true) => FILE_MAP_COPY,
            (true, _) => FILE_MAP_READ | FILE_MAP_WRITE,
            _ => FILE_MAP_READ,
        };
        let access = if execute {
            access | FILE_MAP_EXECUTE
        } else {
            access
        };
        let name: Option<Vec<u16>> = match source {
            // A `\` separates the namespace of the session from the name.
            Source::Named(name) => Some(
                format!("Local\\{}", name.trim_start_matches('/'))
                    .encode_utf16()
                    .chain([0])
                    .collect(),
            ),
            _ => None,
        };
        let handle = mapping
            .file
            .as_ref()
            .map_or(NO_FILE, |file| file.as_raw_handle().cast());
        // SAFETY: `handle` is an open file or stands for none, and `name` is null or ends with 0.
        // The object is a new handle, which nothing else closes.
        let (at, object) = unsafe {
            let object = CreateFileMappingW(
                handle,
                std::ptr::null(),
                protect,
                (size as u64 >> 32) as u32,
                size as u32,
                name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr()),
            );
            if object.is_null() {
                return Err(Error::last_os_error());
            }
            let object = OwnedHandle::from_raw_handle(object.cast());
            let at = MapViewOfFile(object.as_raw_handle().cast(), access, 0, 0, size);
            if at.is_null() {
                return Err(Error::last_os_error());
            }
            (at, object)
        };
        mapping.object = Some(object);
        mapping.at = at.expose_provenance();
        mapping.size = size;
        Ok(mapping)
    }

    pub(super) fn sync(mapping: &Mapping) -> Result<()> {
        let at = std::ptr::with_exposed_provenance(mapping.at);
        // SAFETY: the range is a view that is still there, and the file is open.
        unsafe {
            if FlushViewOfFile(at, mapping.size) == 0 {
                return Err(Error::last_os_error());
            }
            if let Some(file) = &mapping.file
                && FlushFileBuffers(file.as_raw_handle().cast()) == 0
            {
                return Err(Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) fn unmap(mapping: &mut Mapping) {
        let at = std::ptr::with_exposed_provenance(mapping.at);
        // SAFETY: the range is a view, and nobody can use it after this.
        unsafe { UnmapViewOfFile(at) };
    }

    /// The memory goes away with the last program that maps it.
    pub(super) fn forget(_: &str) -> Result<()> {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
mod system {
    use std::io::{Error, ErrorKind, Result};

    use super::{Mapping, Source};

    pub(super) fn map(_: &Source<'_>, _: usize, _: i64, _: bool) -> Result<Mapping> {
        Err(Error::from(ErrorKind::Unsupported))
    }

    pub(super) fn sync(_: &Mapping) -> Result<()> {
        Err(Error::from(ErrorKind::Unsupported))
    }

    pub(super) fn unmap(_: &mut Mapping) {}

    pub(super) fn forget(_: &str) -> Result<()> {
        Err(Error::from(ErrorKind::Unsupported))
    }
}

type Open = HashMap<i64, Arc<Mutex<Mapping>>>;

fn mappings() -> MutexGuard<'static, Open> {
    static OPEN: OnceLock<Mutex<Open>> = OnceLock::new();
    let open = OPEN.get_or_init(Default::default);
    open.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `f` with the mapping of a handle, which nobody else changes or closes meanwhile.
fn with<T>(id: i64, f: impl FnOnce(&Mapping) -> Result<T, String>) -> Result<T, String> {
    let mapping = mappings().get(&id).cloned();
    let mapping = mapping.ok_or("mmap: region is unmapped")?;
    let mapping = mapping.lock().unwrap_or_else(PoisonError::into_inner);
    f(&mapping)
}

fn map(source: &Source<'_>, size: i64, prot: i64, shared: bool) -> Result<Value, String> {
    let size = usize::try_from(size).map_err(|_| format!("mmap: {size} is no size"))?;
    let mapping = system::map(source, size, prot, shared).map_err(|why| {
        let what = match source {
            Source::Nothing => "memory",
            Source::File(name) | Source::Named(name) => name,
        };
        format!("mmap: cannot map {what}: {why}")
    })?;
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let size = mapping.size as i64;
    mappings().insert(id, Arc::new(Mutex::new(mapping)));
    Ok(Value::Array(vec![Value::Int(id), Value::Int(size)].into()))
}

fn read(id: i64, off: i64, n: i64) -> Result<Value, String> {
    let n = usize::try_from(n).map_err(|_| "mmap: read out of range")?;
    with(id, |mapping| {
        let at = mapping.check(READ, off, n)?;
        if n == 0 {
            return Ok(Value::Bytes(Default::default()));
        }
        // SAFETY: `check` found the range inside a readable mapping, which stays while it is locked.
        Ok(Value::from(unsafe { copy_from(at, n) }))
    })
}

fn write(id: i64, off: i64, bytes: &[u8]) -> Result<Value, String> {
    with(id, |mapping| {
        let at = mapping.check(WRITE, off, bytes.len())?;
        if !bytes.is_empty() {
            // SAFETY: as in `read`, and writable.
            unsafe { copy_to(at, bytes) };
        }
        Ok(Value::Int(bytes.len() as i64))
    })
}

pub(super) fn register(env: &mut HostEnv) {
    // sys_mmap_anon(size, prot, shared) -> [handle, size]
    env.register_fn(
        "sys_mmap_anon",
        cb(|a| {
            answer(map(
                &Source::Nothing,
                arg_int(a, 0),
                arg_int(a, 1),
                arg_bool(a, 2),
            ))
        }),
    );
    // sys_mmap_file(path, prot, shared) -> [handle, size]
    env.register_fn(
        "sys_mmap_file",
        cb(|a| {
            answer(map(
                &Source::File(&arg_str(a, 0)),
                0,
                arg_int(a, 1),
                arg_bool(a, 2),
            ))
        }),
    );
    // sys_mmap_named(name, size, prot) -> [handle, size]
    env.register_fn(
        "sys_mmap_named",
        cb(|a| {
            answer(map(
                &Source::Named(&arg_str(a, 0)),
                arg_int(a, 1),
                arg_int(a, 2),
                true,
            ))
        }),
    );
    env.register_fn(
        "sys_mmap_forget",
        cb(|a| {
            let gone = system::forget(&arg_str(a, 0));
            answer(
                gone.map(|()| Value::Bool(true))
                    .map_err(|why| format!("mmap: {why}")),
            )
        }),
    );
    env.register_fn(
        "sys_mmap_read",
        cb(|a| answer(read(arg_int(a, 0), arg_int(a, 1), arg_int(a, 2)))),
    );
    env.register_fn(
        "sys_mmap_write",
        cb(|a| answer(write(arg_int(a, 0), arg_int(a, 1), &payload_ref(a.get(2))))),
    );
    env.register_fn(
        "sys_mmap_address",
        cb(|a| answer(with(arg_int(a, 0), |m| Ok(Value::Int(m.at as i64))))),
    );
    env.register_fn(
        "sys_mmap_sync",
        cb(|a| {
            answer(with(arg_int(a, 0), |m| {
                if m.size > 0 {
                    system::sync(m).map_err(|why| format!("mmap: sync failed: {why}"))?;
                }
                Ok(Value::Bool(true))
            }))
        }),
    );
    env.register_fn(
        "sys_mmap_close",
        cb(|a| Value::Bool(mappings().remove(&arg_int(a, 0)).is_some())),
    );
}
