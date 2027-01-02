//! Runtime **host builtins** for Super — Tier-1 `sys_*` / crypto / IO kernels.
//!
//! The Super **standard library** is only `stdlib/**/*.sr`. Those modules call
//! into this crate through the language `host` surface (`host.sys_*`). This
//! crate must never be named or documented as “the Super stdlib.”

#![deny(unsafe_op_in_unsafe_fn)]
// Kernels walk several parallel buffers by index.
#![allow(clippy::needless_range_loop)]

pub mod db;
pub mod heap;
pub mod host_sys;
pub mod json;
pub mod pq_crypto;

pub use host_sys::gui_host::stay_off_screen;
pub use host_sys::srv::program_failed;
pub use json::{encode_json_body, encode_json_value};

pub use host_sys::{default_host_env, ignore_broken_pipes, register_host_sys, set_program_args};
