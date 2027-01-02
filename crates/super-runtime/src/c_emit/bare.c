/* A WebAssembly program for a host without WASI, such as a browser.
 *
 * The C library is the one of WASI. This file stands in for the system below it, so that the
 * module asks its host for three functions at most, all in the import module `super`, and only
 * for the ones it uses:
 *
 *   write(fd: i32, bytes: i32, len: i32)   print (1) and error output (2)
 *   now(clock: i32) -> f64                 nanoseconds: since 1970 (0) or any fixed moment (1)
 *   exit(code: i32)                        the program ends early; the module traps after it
 *
 * There are no arguments, no environment, no files and no sockets; standard input is empty.
 */
#if defined(SUPER_BARE)
#include <wasi/api.h>

#define SUPER_ASK(name) __attribute__((import_module("super"), import_name(name)))
SUPER_ASK("write") extern void super_bare_write(int32_t fd, const void *bytes, size_t len);
SUPER_ASK("now") extern double super_bare_now(int32_t clock);
SUPER_ASK("exit") extern void super_bare_exit(int32_t code);

/* The functions of the system, as the C library calls them. They are defined here, so the
 * module does not import them. */
#define SUPER_SYSTEM(name) __imported_wasi_snapshot_preview1_##name
#define SUPER_OK __WASI_ERRNO_SUCCESS

int32_t SUPER_SYSTEM(fd_write)(int32_t fd, const __wasi_ciovec_t *parts, int32_t n, __wasi_size_t *out) {
    if (fd != 1 && fd != 2) return __WASI_ERRNO_BADF;
    __wasi_size_t all = 0;
    for (int32_t i = 0; i < n; i++) {
        if (parts[i].buf_len) super_bare_write(fd, parts[i].buf, parts[i].buf_len);
        all += (__wasi_size_t)parts[i].buf_len;
    }
    *out = all;
    return SUPER_OK;
}
int32_t SUPER_SYSTEM(fd_read)(int32_t fd, const void *parts, int32_t n, __wasi_size_t *out) {
    (void)parts; (void)n;
    *out = 0;
    return fd == 0 ? SUPER_OK : __WASI_ERRNO_BADF;
}
int32_t SUPER_SYSTEM(clock_time_get)(int32_t clock, int64_t precision, uint64_t *out) {
    (void)precision;
    double t = super_bare_now(clock == __WASI_CLOCKID_REALTIME ? 0 : 1);
    *out = t > 0.0 ? (uint64_t)t : 0;
    return SUPER_OK;
}
int32_t SUPER_SYSTEM(clock_res_get)(int32_t clock, uint64_t *out) {
    (void)clock;
    *out = 1000000;
    return SUPER_OK;
}
/* Only waiting for a moment is possible: the caller sleeps, and nothing else can run. */
int32_t SUPER_SYSTEM(poll_oneoff)(const __wasi_subscription_t *in, __wasi_event_t *out, int32_t n, __wasi_size_t *count) {
    if (n != 1 || in->u.tag != __WASI_EVENTTYPE_CLOCK) return __WASI_ERRNO_NOSYS;
    int32_t clock = in->u.u.clock.id == __WASI_CLOCKID_REALTIME ? 0 : 1;
    double end = (double)in->u.u.clock.timeout;
    if (!(in->u.u.clock.flags & __WASI_SUBCLOCKFLAGS_SUBSCRIPTION_CLOCK_ABSTIME)) end += super_bare_now(clock);
    while (super_bare_now(clock) < end) {}
    *out = (__wasi_event_t){.userdata = in->userdata, .type = __WASI_EVENTTYPE_CLOCK};
    *count = 1;
    return SUPER_OK;
}
_Noreturn void SUPER_SYSTEM(proc_exit)(int32_t code) {
    super_bare_exit(code);
    __builtin_trap();
}
int32_t SUPER_SYSTEM(sched_yield)(void) { return SUPER_OK; }
int32_t SUPER_SYSTEM(args_sizes_get)(__wasi_size_t *count, __wasi_size_t *bytes) {
    *count = *bytes = 0;
    return SUPER_OK;
}
int32_t SUPER_SYSTEM(environ_sizes_get)(__wasi_size_t *count, __wasi_size_t *bytes) {
    *count = *bytes = 0;
    return SUPER_OK;
}
int32_t SUPER_SYSTEM(args_get)(void *list, void *bytes) { (void)list; (void)bytes; return SUPER_OK; }
int32_t SUPER_SYSTEM(environ_get)(void *list, void *bytes) { (void)list; (void)bytes; return SUPER_OK; }

#define SUPER_NOT_HERE(name, error, ...) \
    int32_t SUPER_SYSTEM(name)(__VA_ARGS__) { return __WASI_ERRNO_##error; }
/* No descriptor but the three above is open, and there are no files and no network. */
SUPER_NOT_HERE(fd_advise, BADF, int32_t, int64_t, int64_t, int32_t)
SUPER_NOT_HERE(fd_allocate, BADF, int32_t, int64_t, int64_t)
SUPER_NOT_HERE(fd_close, BADF, int32_t)
SUPER_NOT_HERE(fd_datasync, BADF, int32_t)
SUPER_NOT_HERE(fd_fdstat_get, BADF, int32_t, void *)
SUPER_NOT_HERE(fd_fdstat_set_flags, BADF, int32_t, int32_t)
SUPER_NOT_HERE(fd_fdstat_set_rights, BADF, int32_t, int64_t, int64_t)
SUPER_NOT_HERE(fd_filestat_get, BADF, int32_t, void *)
SUPER_NOT_HERE(fd_filestat_set_size, BADF, int32_t, int64_t)
SUPER_NOT_HERE(fd_filestat_set_times, BADF, int32_t, int64_t, int64_t, int32_t)
SUPER_NOT_HERE(fd_pread, BADF, int32_t, void *, int32_t, int64_t, void *)
SUPER_NOT_HERE(fd_prestat_get, BADF, int32_t, void *)
SUPER_NOT_HERE(fd_prestat_dir_name, BADF, int32_t, void *, int32_t)
SUPER_NOT_HERE(fd_pwrite, BADF, int32_t, void *, int32_t, int64_t, void *)
SUPER_NOT_HERE(fd_readdir, BADF, int32_t, void *, int32_t, int64_t, void *)
SUPER_NOT_HERE(fd_renumber, BADF, int32_t, int32_t)
SUPER_NOT_HERE(fd_seek, BADF, int32_t, int64_t, int32_t, void *)
SUPER_NOT_HERE(fd_sync, BADF, int32_t)
SUPER_NOT_HERE(fd_tell, BADF, int32_t, void *)
SUPER_NOT_HERE(path_create_directory, NOSYS, int32_t, void *, int32_t)
SUPER_NOT_HERE(path_filestat_get, NOSYS, int32_t, int32_t, void *, int32_t, void *)
SUPER_NOT_HERE(path_filestat_set_times, NOSYS, int32_t, int32_t, void *, int32_t, int64_t, int64_t, int32_t)
SUPER_NOT_HERE(path_link, NOSYS, int32_t, int32_t, void *, int32_t, int32_t, void *, int32_t)
SUPER_NOT_HERE(path_open, NOSYS, int32_t, int32_t, void *, int32_t, int32_t, int64_t, int64_t, int32_t, void *)
SUPER_NOT_HERE(path_readlink, NOSYS, int32_t, void *, int32_t, void *, int32_t, void *)
SUPER_NOT_HERE(path_remove_directory, NOSYS, int32_t, void *, int32_t)
SUPER_NOT_HERE(path_rename, NOSYS, int32_t, void *, int32_t, int32_t, void *, int32_t)
SUPER_NOT_HERE(path_symlink, NOSYS, void *, int32_t, int32_t, void *, int32_t)
SUPER_NOT_HERE(path_unlink_file, NOSYS, int32_t, void *, int32_t)
SUPER_NOT_HERE(random_get, NOSYS, void *, int32_t)
SUPER_NOT_HERE(sock_accept, NOSYS, int32_t, int32_t, void *)
SUPER_NOT_HERE(sock_recv, NOSYS, int32_t, void *, int32_t, int32_t, void *, void *)
SUPER_NOT_HERE(sock_send, NOSYS, int32_t, void *, int32_t, int32_t, void *)
SUPER_NOT_HERE(sock_shutdown, NOSYS, int32_t, int32_t)

/* The part of the C library that is written in Zig has other names for them. */
#define SUPER_ALSO(name) \
    extern __typeof__(SUPER_SYSTEM(name)) super_also_##name \
        __asm__(#name "|wasi_snapshot_preview1") \
        __attribute__((alias("__imported_wasi_snapshot_preview1_" #name)));
SUPER_ALSO(fd_write)
SUPER_ALSO(fd_read)
SUPER_ALSO(clock_time_get)
SUPER_ALSO(clock_res_get)
SUPER_ALSO(poll_oneoff)
SUPER_ALSO(random_get)
SUPER_ALSO(proc_exit)
SUPER_ALSO(sched_yield)
SUPER_ALSO(args_sizes_get)
SUPER_ALSO(environ_sizes_get)
SUPER_ALSO(args_get)
SUPER_ALSO(environ_get)
SUPER_ALSO(fd_advise)
SUPER_ALSO(fd_allocate)
SUPER_ALSO(fd_close)
SUPER_ALSO(fd_datasync)
SUPER_ALSO(fd_fdstat_get)
SUPER_ALSO(fd_fdstat_set_flags)
SUPER_ALSO(fd_fdstat_set_rights)
SUPER_ALSO(fd_filestat_get)
SUPER_ALSO(fd_filestat_set_size)
SUPER_ALSO(fd_filestat_set_times)
SUPER_ALSO(fd_pread)
SUPER_ALSO(fd_prestat_get)
SUPER_ALSO(fd_prestat_dir_name)
SUPER_ALSO(fd_pwrite)
SUPER_ALSO(fd_readdir)
SUPER_ALSO(fd_renumber)
SUPER_ALSO(fd_seek)
SUPER_ALSO(fd_sync)
SUPER_ALSO(fd_tell)
SUPER_ALSO(path_create_directory)
SUPER_ALSO(path_filestat_get)
SUPER_ALSO(path_filestat_set_times)
SUPER_ALSO(path_link)
SUPER_ALSO(path_open)
SUPER_ALSO(path_readlink)
SUPER_ALSO(path_remove_directory)
SUPER_ALSO(path_rename)
SUPER_ALSO(path_symlink)
SUPER_ALSO(path_unlink_file)
SUPER_ALSO(sock_accept)
SUPER_ALSO(sock_recv)
SUPER_ALSO(sock_send)
SUPER_ALSO(sock_shutdown)
#endif
