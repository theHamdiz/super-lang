//! The runtime library of native Super programs.
//!
//! The C23 backend compiles most programs to C that needs nothing else. This library is linked
//! in when a program calls host functions the C runtime does not implement ([`bridge`]), or uses
//! channels, shared values or tasks that do I/O; those run on the VM from an embedded image.

mod bridge;

use std::ffi::{CStr, c_char, c_int};
use std::sync::{Arc, OnceLock};
use super_runtime::{HostEnv, Program};

#[global_allocator]
static HEAP: super_host::heap::Counting = super_host::heap::Counting;

fn host() -> &'static Arc<HostEnv> {
    static HOST: OnceLock<Arc<HostEnv>> = OnceLock::new();
    HOST.get_or_init(|| Arc::new(super_host::default_host_env()))
}

/// # Safety
/// `argv` must point at `argc` NUL-terminated strings.
unsafe fn arguments(argc: c_int, argv: *const *const c_char) -> Vec<String> {
    (0..usize::try_from(argc).unwrap_or(0))
        // SAFETY: guaranteed by the caller.
        .map(|i| {
            unsafe { CStr::from_ptr(*argv.add(i)) }
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// Run the program image at `image..image + len` and return its exit status.
///
/// # Safety
/// `image` must point at `len` readable bytes, and `argv` at `argc` NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn super_rt_main(
    image: *const u8,
    len: usize,
    argc: c_int,
    argv: *const *const c_char,
) -> c_int {
    // SAFETY: guaranteed by the caller (see above).
    let (image, args) = unsafe {
        (
            std::slice::from_raw_parts(image, len),
            arguments(argc, argv),
        )
    };
    let has_args = args.len() > 1;
    super_host::set_program_args(args);
    super_host::ignore_broken_pipes();
    std::panic::catch_unwind(|| run(image, has_args)).unwrap_or(1)
}

fn run(image: &[u8], has_args: bool) -> c_int {
    let program = match Program::from_bytes(image) {
        Ok(program) => program,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    // Tests get no arguments. A test that starts `/proc/self/exe` and expects the `super` command
    // would run itself again, without end.
    if has_args && !program.chunk.tests.is_empty() {
        eprintln!("error: this is a compiled test program, not the `super` command");
        return 2;
    }
    match program.run(Arc::clone(host())) {
        Ok(status) => c_int::from(status),
        Err(failure) => {
            eprintln!("{}", program.describe(&failure));
            super_host::program_failed();
            1
        }
    }
}
