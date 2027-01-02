/**
 * Super C ABI — drop-in embedding for C17 / C++ / Rust hosts.
 *
 * Link against libsuper_ffi (staticlib or cdylib) produced by the `super-ffi` crate.
 */
#ifndef SUPER_H
#define SUPER_H

#ifdef __cplusplus
extern "C" {
#endif

#include <stddef.h>
#include <stdint.h>

typedef struct SuperEngine SuperEngine;

/**
 * How values cross. The arguments of a call lie in memory as the fields of one C struct, in their
 * order; `ret_buf` is where the result goes. A signature descriptor says what they are:
 *
 *   "i64,f32->f64"          numbers: i8 u8 i16 u16 i32 u32 i64 u64 f32 f64, and bool
 *   "str->str"              const char *, UTF-8 with a zero byte at the end
 *   "Point,ptr->void"       a struct or sum that the program declares, by value; a pointer
 *
 * A struct is a C struct with the same fields. A sum is a uint32_t, the number of the case,
 * followed by a union of the fields of each case. `super bindgen` writes these types, and a typed
 * function for each exported one. Lists, maps, records without a name and functions have no C
 * form; share numbers in bulk with super_bind_slice_ex.
 *
 * A text that Super returns belongs to the engine and is valid until the next call; NULL is
 * `none`. A text that a host function returns is copied at once. A number that does not fit into
 * the C type of the signature is an error of the call.
 */

/**
 * A host function: its arguments, and where its result goes. It may call back into the engine
 * with super_call. If such a call fails, only that call ends. It cannot read or change a module
 * value that the program is changing by the very statement that led to the host function.
 */
typedef void (*SuperHostFn)(void *user_data, void *args_buf, void *ret_buf);

/** Create a new engine. Returns NULL on failure. */
SuperEngine *super_engine_new(void);

/** Destroy an engine. */
void super_engine_free(SuperEngine *engine);

/**
 * Compile a .sr program and compute its module bindings, which keep their values from call to
 * call. It takes the place of the program that was loaded before. Returns 0 on success, -1 on
 * error.
 */
int super_load_file(SuperEngine *engine, const char *path);

/**
 * Replace the code of the loaded program by what its source says now. Host bindings and the
 * values of `state` stay; all other module bindings are computed again. Returns 0 on success.
 * After an error (-1) the program goes on as it was. Not to be called from a host function.
 */
int super_reload_module(SuperEngine *engine, const char *path);

/**
 * How many `state` values, or fields of them, the last super_reload_module had to start again
 * because the old value does not fit the new code. The name is like "world" or "world.speed".
 * The strings are valid until the next reload; NULL when `index` is too large.
 */
size_t super_reset_count(const SuperEngine *engine);
const char *super_reset_name(const SuperEngine *engine, size_t index);
const char *super_reset_reason(const SuperEngine *engine, size_t index);

/** Last error message (empty if none). Valid until the next failing call. */
const char *super_last_error(SuperEngine *engine);

/**
 * Register a host function visible to Super as `module.name` (and bare `name`).
 * `sig_descriptor` examples: "f32,f32->void", "i64->i64", "Point,str->str". The types it names
 * may be declared by a program that is loaded later. "Raw:16" stands for 16 bytes of a type that
 * the program does not know.
 */
int super_bind_fn(SuperEngine *engine, const char *module, const char *name,
                SuperHostFn fn_ptr, void *user_data, const char *sig_descriptor);

/**
 * Zero-copy share of a host array. Super can `for @name` over the elements, read `name[i].x` and
 * ask for `name.len()`. The array has to stay where it is as long as the engine may use it.
 * The fields are those of the loaded program's struct of numbers with this size. It returns -1 if
 * there is none, or if there are several with other fields: then use super_bind_slice_ex.
 */
int super_bind_slice(SuperEngine *engine, const char *name, void *ptr, size_t len,
                   size_t elem_size);

/**
 * Like super_bind_slice with an explicit layout descriptor:
 * "x:f32,y:f32,vx:f32,vy:f32". Returns -1 if the fields do not fit into `elem_size` bytes.
 */
int super_bind_slice_ex(SuperEngine *engine, const char *name, void *ptr, size_t len,
                      size_t elem_size, const char *layout);

/**
 * Call an exported Super function, with the types it declares. Returns 0, or -1 when an argument
 * does not fit, when the function fails (`fail`, `panic`) and when a result has no C form: then
 * super_last_error says why and `ret_buf` is not written completely. Pass NULL to ignore the result.
 */
int super_call(SuperEngine *engine, const char *module, const char *fn_name,
             void *args_buf, void *ret_buf);

/** Call with an explicit signature descriptor. */
int super_call_sig(SuperEngine *engine, const char *module, const char *fn_name,
                 void *args_buf, void *ret_buf, const char *sig_descriptor);

#ifdef __cplusplus
}
#endif

#endif /* SUPER_H */
