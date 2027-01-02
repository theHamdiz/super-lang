// What Windows lacks of the functions that the rest of the runtime uses. Sockets have numbers of their own there, which
// no function for files takes; here they are files from `SOCKETS` on.

#ifdef _WIN32

#include <direct.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <io.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#include <wchar.h>
#include <wctype.h>

enum { SOCKETS = 1 << 16, SOCK_CLOEXEC = 1 << 27, SOCK_NONBLOCK = 1 << 28, O_NONBLOCK = 1 << 28, O_CLOEXEC = _O_NOINHERIT };
// All sockets return at once here, as they do on macOS.
enum { USUAL_FLAGS = O_NONBLOCK, MSG_DONTWAIT = 0, MSG_NOSIGNAL = 0 };
enum { F_DUPFD = 1, F_SETFD, F_SETFL, F_DUPFD_CLOEXEC, FD_CLOEXEC = 1 };
enum { SHUT_RD, SHUT_WR, SHUT_RDWR };
enum { SO_REUSEPORT = 0x7001, EAI_SYSTEM = 0x7001, INET6_ROOM = 46 };
#ifndef TCP_KEEPIDLE
#define TCP_KEEPIDLE 3
#endif

struct iovec { void *iov_base; size_t iov_len; };
typedef ULONG nfds_t;

static int new_errno(DWORD code) {
    switch (code) {
        case ERROR_FILE_NOT_FOUND: case ERROR_PATH_NOT_FOUND: case ERROR_INVALID_NAME: case ERROR_BAD_PATHNAME: case ERROR_INVALID_DRIVE: case ERROR_BAD_NETPATH: return ENOENT;
        case ERROR_ACCESS_DENIED: case ERROR_SHARING_VIOLATION: case ERROR_LOCK_VIOLATION: case ERROR_PRIVILEGE_NOT_HELD: return EACCES;
        case ERROR_ALREADY_EXISTS: case ERROR_FILE_EXISTS: return EEXIST;
        case ERROR_DIR_NOT_EMPTY: return ENOTEMPTY;
        case ERROR_DIRECTORY: return ENOTDIR;
        case ERROR_NOT_SAME_DEVICE: return EXDEV;
        case ERROR_DISK_FULL: case ERROR_HANDLE_DISK_FULL: return ENOSPC;
        case ERROR_NOT_ENOUGH_MEMORY: case ERROR_OUTOFMEMORY: case ERROR_COMMITMENT_LIMIT: return ENOMEM;
        case ERROR_TOO_MANY_OPEN_FILES: case WSAEMFILE: return EMFILE;
        case ERROR_BAD_EXE_FORMAT: return ENOEXEC;
        case ERROR_BROKEN_PIPE: case ERROR_NO_DATA: case ERROR_PIPE_NOT_CONNECTED: case WSAESHUTDOWN: return EPIPE;
        case ERROR_INVALID_HANDLE: case WSAENOTSOCK: case WSAEBADF: return EBADF;
        case ERROR_NOT_SUPPORTED: case ERROR_CALL_NOT_IMPLEMENTED: return ENOSYS;
        case WSAEWOULDBLOCK: return EAGAIN;
        case WSAEINTR: return EINTR;
        case WSAEINPROGRESS: return EINPROGRESS;
        case WSAEALREADY: return EALREADY;
        case WSAEISCONN: return EISCONN;
        case WSAENOTCONN: return ENOTCONN;
        case WSAECONNREFUSED: case ERROR_CONNECTION_REFUSED: return ECONNREFUSED;
        case WSAECONNRESET: case WSAENETRESET: case ERROR_NETNAME_DELETED: return ECONNRESET;
        case WSAECONNABORTED: case ERROR_CONNECTION_ABORTED: return ECONNABORTED;
        case WSAETIMEDOUT: case ERROR_SEM_TIMEOUT: return ETIMEDOUT;
        case WSAEADDRINUSE: return EADDRINUSE;
        case WSAEADDRNOTAVAIL: return EADDRNOTAVAIL;
        case WSAENETUNREACH: return ENETUNREACH;
        case WSAEHOSTUNREACH: return EHOSTUNREACH;
        case WSAEAFNOSUPPORT: return EAFNOSUPPORT;
        case WSAEACCES: return EACCES;
        case WSAEFAULT: return EFAULT;
        case WSAEMSGSIZE: return EMSGSIZE;
        case WSAENOBUFS: return ENOBUFS;
        case WSAENOPROTOOPT: return ENOPROTOOPT;
        default: return EINVAL;
    }
}

// The C library keeps the code of the system beside its own.
static int failed_as(DWORD code) { return _doserrno = code, errno = new_errno(code), -1; }

// A mistake that this file finds itself, about which the system has not said anything.
static int refused(int code) { return _doserrno = 0, errno = code, -1; }

// The code that this system has for `code`, and what it says about it.
static int system_code(int code) {
    // The C library has some of them under another number than this file.
    static const struct { int code; DWORD is; } others[] = {
        {EINVAL, ERROR_INVALID_NAME}, {EINVAL, ERROR_DIRECTORY}, {ENOENT, ERROR_FILENAME_EXCED_RANGE}, {EACCES, ERROR_NOT_READY},
    };
    if (_doserrno && new_errno(_doserrno) == code) return (int)_doserrno;
    for (size_t i = 0; i < sizeof others / sizeof *others; i++) if (others[i].code == code && others[i].is == _doserrno) return (int)_doserrno;
    static const struct { int code; DWORD is; } all[] = {
        {ENOENT, ERROR_FILE_NOT_FOUND}, {EACCES, ERROR_ACCESS_DENIED}, {EISDIR, ERROR_ACCESS_DENIED}, {EPERM, ERROR_ACCESS_DENIED}, {EEXIST, ERROR_FILE_EXISTS}, {EBADF, ERROR_INVALID_HANDLE},
        {ENOTDIR, ERROR_DIRECTORY}, {ENOTEMPTY, ERROR_DIR_NOT_EMPTY}, {EINVAL, ERROR_INVALID_PARAMETER}, {ENOMEM, ERROR_NOT_ENOUGH_MEMORY}, {ENOSPC, ERROR_DISK_FULL},
        {EPIPE, ERROR_NO_DATA}, {EXDEV, ERROR_NOT_SAME_DEVICE}, {ETIMEDOUT, WSAETIMEDOUT}, {EAGAIN, WSAEWOULDBLOCK}, {ECONNREFUSED, WSAECONNREFUSED},
        {ECONNRESET, WSAECONNRESET}, {ECONNABORTED, WSAECONNABORTED}, {ENOTCONN, WSAENOTCONN}, {EADDRINUSE, WSAEADDRINUSE}, {EADDRNOTAVAIL, WSAEADDRNOTAVAIL},
        {ENOTSOCK, WSAENOTSOCK}, {EHOSTUNREACH, WSAEHOSTUNREACH}, {ENETUNREACH, WSAENETUNREACH}, {EAFNOSUPPORT, WSAEAFNOSUPPORT},
        {EMSGSIZE, WSAEMSGSIZE}, {ENOBUFS, WSAENOBUFS}, {ENOPROTOOPT, WSAENOPROTOOPT},
    };
    for (size_t i = 0; i < sizeof all / sizeof *all; i++) if (all[i].code == code) return (int)all[i].is;
    return 0;
}

static char *narrow(const wchar_t *text);

static const char *words_of_error(int code) {
    static char *said;
    wchar_t words[512];
    DWORD len = FormatMessageW(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, nullptr, (DWORD)system_code(code), 0, words, 512, nullptr);
    while (len && wcschr(L" \r\n\t", words[len - 1])) len--;
    if (!len || !system_code(code)) return (strerror)(code);
    words[len] = 0;
    free(said);
    return said = narrow(words);
}
#define strerror(code) words_of_error(code)

// --- texts of the system ---

// Memory of its own; `len` is that of the result without its end.
static wchar_t *wide(const char *text) {
    int size = MultiByteToWideChar(CP_UTF8, 0, text, -1, nullptr, 0);
    wchar_t *out = malloc((size_t)(size > 0 ? size : 1) * sizeof *out);
    if (!out) abort();
    out[0] = 0;
    if (size > 0) MultiByteToWideChar(CP_UTF8, 0, text, -1, out, size);
    return out;
}

static char *narrow(const wchar_t *text) {
    int size = WideCharToMultiByte(CP_UTF8, 0, text, -1, nullptr, 0, nullptr, nullptr);
    char *out = malloc((size_t)(size > 0 ? size : 1));
    if (!out) abort();
    out[0] = 0;
    if (size > 0) WideCharToMultiByte(CP_UTF8, 0, text, -1, out, size, nullptr, nullptr);
    return out;
}

static void *memrchr(const void *data, int byte, size_t len) {
    const unsigned char *at = data;
    while (len > 0) if (at[--len] == (unsigned char)byte) return (void *)(at + len);
    return nullptr;
}

static void *memmem(const void *data, size_t len, const void *wanted, size_t size) {
    const unsigned char *at = data, *first = wanted;
    if (!size) return (void *)at;
    while (len >= size) {
        const unsigned char *found = memchr(at, *first, len - size + 1);
        if (!found) return nullptr;
        if (memcmp(found, wanted, size) == 0) return (void *)found;
        len -= (size_t)(found + 1 - at);
        at = found + 1;
    }
    return nullptr;
}

#define explicit_bzero SecureZeroMemory
#define gmtime_r(time, parts) (gmtime_s(parts, time) == 0 ? (parts) : nullptr)
#define localtime_r(time, parts) (localtime_s(parts, time) == 0 ? (parts) : nullptr)
#define alarm(seconds) ((void)(seconds))

// --- sockets ---

// How often the program has found nothing more to read and no more room to write, and how many bytes it has read. For a
// socket of messages each one counts as the last, as the system does not say how many there are.
typedef struct { SOCKET at; bool has_messages; unsigned emptied, filled; int64_t taken; } Plug;
static Plug *plugs;
static int plug_count;
static SRWLOCK plug_lock = SRWLOCK_INIT;

static bool is_socket(int file) { return file >= SOCKETS && file < 1 << 24; }

static Plug plug_of(int file) {
    AcquireSRWLockShared(&plug_lock);
    Plug plug = is_socket(file) && file - SOCKETS < plug_count ? plugs[file - SOCKETS] : (Plug){.at = INVALID_SOCKET};
    ReleaseSRWLockShared(&plug_lock);
    return plug;
}

static SOCKET socket_of(int file) { return plug_of(file).at; }

static void note_plug(int file, bool emptied, bool filled, int taken) {
    if (!emptied && !filled && taken <= 0) return;
    AcquireSRWLockExclusive(&plug_lock);
    if (is_socket(file) && file - SOCKETS < plug_count) {
        Plug *plug = &plugs[file - SOCKETS];
        plug->emptied += emptied || plug->has_messages && taken > 0, plug->filled += filled, plug->taken += taken > 0 ? taken : 0;
    }
    ReleaseSRWLockExclusive(&plug_lock);
}

static int plugged(SOCKET at) {
    if (at == INVALID_SOCKET) return failed_as((DWORD)WSAGetLastError());
    ioctlsocket(at, FIONBIO, &(u_long){1});
    AcquireSRWLockExclusive(&plug_lock);
    int i = 0;
    while (i < plug_count && plugs[i].at != INVALID_SOCKET) i++;
    if (i == plug_count) {
        int count = plug_count ? plug_count * 2 : 64;
        Plug *more = realloc(plugs, (size_t)count * sizeof *more);
        if (!more) abort();
        for (int k = plug_count; k < count; k++) more[k].at = INVALID_SOCKET;
        plugs = more, plug_count = count;
    }
    int kind = 0;
    plugs[i] = (Plug){.at = at, .has_messages = getsockopt(at, SOL_SOCKET, SO_TYPE, (char *)&kind, &(int){sizeof kind}) == 0 && kind != SOCK_STREAM};
    ReleaseSRWLockExclusive(&plug_lock);
    return SOCKETS + i;
}

static int of_socket(int result) { return result == SOCKET_ERROR ? failed_as((DWORD)WSAGetLastError()) : result; }

static int new_socket(int family, int type, int protocol) {
    int kind = type & ~(SOCK_CLOEXEC | SOCK_NONBLOCK);
    SOCKET at = WSASocketW(family, kind, protocol, nullptr, 0, WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT);
    // Otherwise a peer that is gone ends the next receive of all others.
    if (at != INVALID_SOCKET && kind == SOCK_DGRAM) WSAIoctl(at, _WSAIOW(IOC_VENDOR, 12), &(DWORD){0}, sizeof(DWORD), nullptr, 0, &(DWORD){0}, nullptr, nullptr);
    return plugged(at);
}

static int next_client(int file, struct sockaddr *peer, socklen_t *len, int) {
    SOCKET at = accept(socket_of(file), peer, len);
    // Nothing tells how many more are waiting, so the queues ask again.
    note_plug(file, true, false, 0);
    if (at == INVALID_SOCKET) return failed_as((DWORD)WSAGetLastError());
    SetHandleInformation((HANDLE)at, HANDLE_FLAG_INHERIT, 0);
    return plugged(at);
}

static int bind_socket(int file, const struct sockaddr *at, socklen_t len) { return of_socket(bind(socket_of(file), at, len)); }
static int listen_socket(int file, int count) { return of_socket(listen(socket_of(file), count)); }
static int shut_socket(int file, int how) { return of_socket(shutdown(socket_of(file), how)); }
static int own_name(int file, struct sockaddr *at, socklen_t *len) { return of_socket(getsockname(socket_of(file), at, len)); }
static int peer_name(int file, struct sockaddr *at, socklen_t *len) { return of_socket(getpeername(socket_of(file), at, len)); }

static int connect_socket(int file, const struct sockaddr *to, socklen_t len) {
    if (connect(socket_of(file), to, len) == 0) return 0;
    failed_as((DWORD)WSAGetLastError());
    if (errno == EAGAIN) errno = EINPROGRESS;
    return -1;
}

static int set_socket(int file, int level, int name, const void *value, socklen_t len) {
    if (level == SOL_SOCKET && name == SO_REUSEPORT) return refused(ENOPROTOOPT);
    // Here that would let another program take the port away. An address is free at once without it.
    if (level == SOL_SOCKET && name == SO_REUSEADDR) return 0;
    return of_socket(setsockopt(socket_of(file), level, name, value, len));
}

static int ask_socket(int file, int level, int name, void *value, socklen_t *len) {
    int result = of_socket(getsockopt(socket_of(file), level, name, value, len));
    if (result == 0 && level == SOL_SOCKET && name == SO_ERROR && *(int *)value) failed_as(*(DWORD *)value), *(int *)value = errno;
    return result;
}

static ssize_t after_receive(int file, size_t len, int got) {
    // This side has ended it, so nothing comes any more.
    if (got == SOCKET_ERROR && WSAGetLastError() == WSAESHUTDOWN) return 0;
    if (got == SOCKET_ERROR) failed_as((DWORD)WSAGetLastError());
    note_plug(file, got < 0 && errno == EAGAIN || got >= 0 && (size_t)got < len, false, got);
    return got;
}

static ssize_t after_send(int file, size_t len, int done) {
    if (done == SOCKET_ERROR) failed_as((DWORD)WSAGetLastError());
    note_plug(file, false, done < 0 && errno == EAGAIN || done >= 0 && (size_t)done < len, 0);
    return done;
}

static int most(size_t len) { return len > 1 << 30 ? 1 << 30 : (int)len; }

static ssize_t take_in(int file, void *to, size_t len, int flags) { return after_receive(file, (size_t)most(len), recv(socket_of(file), to, most(len), flags)); }
// The system takes all of a long text at once, however slowly the other side reads, so it gets a piece at a time.
static ssize_t send_out(int file, const void *data, size_t len, int flags) {
    enum { PIECE = 1 << 18 };
    int part = len < PIECE ? (int)len : PIECE;
    return after_send(file, len, send(socket_of(file), data, part, flags));
}

static ssize_t receive_from(int file, void *to, size_t len, int flags, struct sockaddr *from, socklen_t *size) {
    int got = recvfrom(socket_of(file), to, most(len), flags, from, size);
    // The rest of a longer message is gone, as it is elsewhere.
    if (got == SOCKET_ERROR && WSAGetLastError() == WSAEMSGSIZE) return note_plug(file, true, false, most(len)), most(len);
    return after_receive(file, len, got);
}

static ssize_t send_to(int file, const void *data, size_t len, int flags, const struct sockaddr *to, socklen_t size) {
    return after_send(file, (size_t)most(len), sendto(socket_of(file), data, most(len), flags, to, size));
}

static int find_address(const char *host, const char *service, const struct addrinfo *wanted, struct addrinfo **found) {
    return getaddrinfo(host, service, wanted, found);
}


#define socket(family, type, protocol) new_socket(family, type, protocol)
#define accept4 next_client
#define bind bind_socket
#define listen listen_socket
#define shutdown shut_socket
#define getsockname own_name
#define getpeername peer_name
#define connect connect_socket
#define setsockopt set_socket
#define getsockopt ask_socket
#define recv take_in
#define send send_out
#define recvfrom receive_from
#define sendto send_to
#define getaddrinfo find_address

// --- files ---

// Which files return at once instead of waiting.
static bool never_waits[2048];

static HANDLE handle_in(int file) { return file < 0 || is_socket(file) ? INVALID_HANDLE_VALUE : (HANDLE)_get_osfhandle(file); }

static int open_file(const char *path, int flags, ...) {
    int mode = 0;
    if (flags & _O_CREAT) {
        va_list args;
        va_start(args, flags);
        mode = va_arg(args, int) & 0200 ? _S_IREAD | _S_IWRITE : _S_IREAD;
        va_end(args);
    }
    if (!path) return refused(EFAULT);
    wchar_t *name = wide(strcmp(path, "/dev/null") == 0 ? "NUL" : path);
    int file = _wopen(name, (flags & ~O_NONBLOCK) | _O_BINARY, mode);
    int why = errno;
    if (file < 0 && why == EACCES) {
        DWORD kind = GetFileAttributesW(name);
        if (kind != INVALID_FILE_ATTRIBUTES && kind & FILE_ATTRIBUTE_DIRECTORY) why = EISDIR;
    }
    free(name);
    if (file >= 0 && file < (int)(sizeof never_waits / sizeof *never_waits)) never_waits[file] = false;
    return errno = why, file;
}

static bool close_queue(int file);
static void leave_queues(int file);

static int close_file(int file) {
    if (close_queue(file)) return 0;
    leave_queues(file);
    if (!is_socket(file)) return _close(file);
    AcquireSRWLockExclusive(&plug_lock);
    SOCKET at = file - SOCKETS < plug_count ? plugs[file - SOCKETS].at : INVALID_SOCKET;
    if (at != INVALID_SOCKET) plugs[file - SOCKETS].at = INVALID_SOCKET;
    ReleaseSRWLockExclusive(&plug_lock);
    return of_socket(closesocket(at));
}

static bool reads_lines(HANDLE at);
static ssize_t read_line(HANDLE at, char *to, size_t len);
static volatile LONG line_state;

static bool is_pipe(int file) { return GetFileType(handle_in(file)) == FILE_TYPE_PIPE; }

static ssize_t read_file(int file, void *to, size_t len) {
    if (is_socket(file)) return take_in(file, to, len, 0);
    if (file >= 0 && file < 2048 && never_waits[file] && is_pipe(file)) {
        DWORD there = 0;
        if (PeekNamedPipe(handle_in(file), nullptr, 0, nullptr, &there, nullptr) && !there) return refused(EAGAIN);
    }
    if (len && file == 0 && (line_state || reads_lines(handle_in(0)))) return read_line(handle_in(0), to, len);
    return _read(file, to, (unsigned)most(len));
}

static ssize_t write_file(int file, const void *data, size_t len) {
    if (is_socket(file)) return send_out(file, data, len, 0);
    if (!(file >= 0 && file < 2048 && never_waits[file] && is_pipe(file))) return _write(file, data, (unsigned)most(len));
    // Such a pipe takes a piece as a whole or not at all.
    size_t done = 0;
    while (done < len) {
        DWORD part = (DWORD)(len - done < 4096 ? len - done : 4096), now = 0;
        if (!WriteFile(handle_in(file), (const char *)data + done, part, &now, nullptr)) return done ? (ssize_t)done : failed_as(GetLastError());
        done += now;
        if (now < part) break;
    }
    return done || !len ? (ssize_t)done : refused(EAGAIN);
}

static ssize_t at_place(int file, void *bytes, size_t len, int64_t from, bool writes) {
    OVERLAPPED place = {.Offset = (DWORD)from, .OffsetHigh = (DWORD)(from >> 32)};
    DWORD done = 0;
    HANDLE at = handle_in(file);
    // The place of the file itself stays, as it does elsewhere.
    LARGE_INTEGER before;
    bool moves = SetFilePointerEx(at, (LARGE_INTEGER){}, &before, FILE_CURRENT);
    BOOL good = writes ? WriteFile(at, bytes, (DWORD)most(len), &done, &place) : ReadFile(at, bytes, (DWORD)most(len), &done, &place);
    DWORD why = GetLastError();
    if (moves) SetFilePointerEx(at, before, nullptr, FILE_BEGIN);
    return good || why == ERROR_HANDLE_EOF ? (ssize_t)done : failed_as(why);
}

static ssize_t pread(int file, void *to, size_t len, int64_t from) { return at_place(file, to, len, from, false); }
static ssize_t pwrite(int file, const void *data, size_t len, int64_t from) { return at_place(file, (void *)data, len, from, true); }

static ssize_t all_parts(int file, const struct iovec *parts, int count, int64_t from, bool writes) {
    ssize_t all = 0;
    for (int i = 0; i < count; i++) {
        void *bytes = parts[i].iov_base;
        size_t len = parts[i].iov_len;
        if (!len) continue;
        ssize_t done = from >= 0 ? at_place(file, bytes, len, from + all, writes) : writes ? write_file(file, bytes, len) : read_file(file, bytes, len);
        if (done < 0) return all ? all : -1;
        all += done;
        if ((size_t)done < len) break;
    }
    return all;
}

static ssize_t readv(int file, const struct iovec *parts, int count) { return all_parts(file, parts, count, -1, false); }
static ssize_t writev(int file, const struct iovec *parts, int count) { return all_parts(file, parts, count, -1, true); }
static ssize_t preadv(int file, const struct iovec *parts, int count, int64_t from) { return all_parts(file, parts, count, from, false); }
static ssize_t pwritev(int file, const struct iovec *parts, int count, int64_t from) { return all_parts(file, parts, count, from, true); }

// Only the parts and the address of a message are used, and each message goes as a whole.
struct msghdr { void *msg_name; socklen_t msg_namelen; struct iovec *msg_iov; size_t msg_iovlen; int msg_flags; };

static ssize_t pass_message(int file, struct msghdr *m, int flags, bool sends) {
    WSABUF *parts = malloc((m->msg_iovlen + 1) * sizeof *parts);
    if (!parts) abort();
    size_t len = 0;
    for (size_t i = 0; i < m->msg_iovlen; i++) {
        parts[i] = (WSABUF){(ULONG)most(m->msg_iov[i].iov_len), m->msg_iov[i].iov_base};
        len += parts[i].len;
    }
    DWORD done = 0, how = (DWORD)flags;
    int result = sends ? WSASendTo(socket_of(file), parts, (DWORD)m->msg_iovlen, &done, how, m->msg_name, m->msg_name ? m->msg_namelen : 0, nullptr, nullptr)
                       : WSARecvFrom(socket_of(file), parts, (DWORD)m->msg_iovlen, &done, &how, m->msg_name, m->msg_name ? &m->msg_namelen : nullptr, nullptr, nullptr);
    free(parts);
    int count = result == SOCKET_ERROR ? SOCKET_ERROR : (int)done;
    return sends ? after_send(file, len, count) : after_receive(file, len, count);
}

static ssize_t sendmsg(int file, const struct msghdr *m, int flags) { return pass_message(file, (struct msghdr *)m, flags, true); }
static ssize_t recvmsg(int file, struct msghdr *m, int flags) { return pass_message(file, m, flags, false); }

static int fsync(int file) { return is_socket(file) ? refused(EINVAL) : _commit(file); }
static int cut_file(int file, int64_t len) { return (errno = _chsize_s(file, len)) ? -1 : 0; }
static int fchmod(int, int) { return 0; }

static int fcntl(int file, int what, int value) {
    if (what == F_DUPFD || what == F_DUPFD_CLOEXEC) {
        if (!is_socket(file)) {
            int copy = _dup(file);
            if (copy >= 0 && what == F_DUPFD_CLOEXEC) SetHandleInformation(handle_in(copy), HANDLE_FLAG_INHERIT, 0);
            return copy;
        }
        WSAPROTOCOL_INFOW about;
        if (WSADuplicateSocketW(socket_of(file), GetCurrentProcessId(), &about)) return failed_as((DWORD)WSAGetLastError());
        return plugged(WSASocketW(about.iAddressFamily, about.iSocketType, about.iProtocol, &about, 0, WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT));
    }
    HANDLE at = is_socket(file) ? (HANDLE)socket_of(file) : handle_in(file);
    if (what == F_SETFD) return SetHandleInformation(at, HANDLE_FLAG_INHERIT, value & FD_CLOEXEC ? 0 : HANDLE_FLAG_INHERIT) ? 0 : failed_as(GetLastError());
    if (is_socket(file)) return of_socket(ioctlsocket(socket_of(file), FIONBIO, &(u_long){(value & O_NONBLOCK) != 0}));
    if (file < 0 || file >= 2048) return refused(EBADF);
    never_waits[file] = value & O_NONBLOCK;
    if (is_pipe(file)) SetNamedPipeHandleState(at, &(DWORD){PIPE_READMODE_BYTE | (value & O_NONBLOCK ? PIPE_NOWAIT : PIPE_WAIT)}, nullptr, nullptr);
    return 0;
}

static int pipe2(int ends[2], int flags) {
    if (_pipe(ends, 1 << 16, _O_BINARY | _O_NOINHERIT)) return -1;
    for (int i = 0; i < 2; i++) fcntl(ends[i], F_SETFL, flags & O_NONBLOCK);
    return 0;
}

#define S_IFLNK 0120000
#define S_IFSOCK 0140000
#define S_ISLNK(mode) (((mode) & 0170000) == S_IFLNK)
#define S_ISSOCK(mode) (((mode) & 0170000) == S_IFSOCK)

static int look_at_file(const char *path, struct stat *info) {
    if (!path) return refused(EFAULT);
    wchar_t *name = wide(path);
    struct _stat64 found;
    int result = _wstat64(name, &found);
    if (result == 0) *info = (struct stat){.st_dev = found.st_dev, .st_mode = found.st_mode, .st_nlink = found.st_nlink, .st_size = found.st_size, .st_atime = found.st_atime, .st_mtime = found.st_mtime, .st_ctime = found.st_ctime};
    free(name);
    return result;
}

static bool is_same_file(int file, const struct stat *, const char *path, const struct stat *) {
    BY_HANDLE_FILE_INFORMATION one, other;
    wchar_t *name = wide(path);
    HANDLE at = CreateFileW(name, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, nullptr);
    free(name);
    bool known = at != INVALID_HANDLE_VALUE && GetFileInformationByHandle(at, &one) && GetFileInformationByHandle(handle_in(file), &other);
    if (at != INVALID_HANDLE_VALUE) CloseHandle(at);
    return known && one.dwVolumeSerialNumber == other.dwVolumeSerialNumber && one.nFileIndexHigh == other.nFileIndexHigh && one.nFileIndexLow == other.nFileIndexLow;
}

// Tells a file from every other one. `struct stat` has no room for it here.
static void identify(const char *path, const struct stat *, char *to, size_t room) {
    BY_HANDLE_FILE_INFORMATION about = {};
    wchar_t *name = wide(path);
    HANDLE at = CreateFileW(name, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, nullptr);
    bool known = at != INVALID_HANDLE_VALUE && GetFileInformationByHandle(at, &about);
    if (at != INVALID_HANDLE_VALUE) CloseHandle(at);
    free(name);
    if (known) snprintf(to, room, "%lu:%llu", about.dwVolumeSerialNumber, (unsigned long long)about.nFileIndexHigh << 32 | about.nFileIndexLow);
    else snprintf(to, room, "%s", path);
}

static int look_at_open(int file, struct stat *info) {
    if (is_socket(file)) return *info = (struct stat){.st_mode = (unsigned short)S_IFSOCK}, 0;
    struct _stat64 found;
    int result = _fstat64(file, &found);
    if (result == 0) *info = (struct stat){.st_dev = found.st_dev, .st_mode = found.st_mode, .st_nlink = found.st_nlink, .st_size = found.st_size, .st_atime = found.st_atime, .st_mtime = found.st_mtime, .st_ctime = found.st_ctime};
    return result;
}

static int look_at_link(const char *path, struct stat *info) {
    if (!path) return refused(EFAULT);
    wchar_t *name = wide(path);
    DWORD kind = GetFileAttributesW(name);
    free(name);
    if (kind == INVALID_FILE_ATTRIBUTES) return failed_as(GetLastError());
    if (!(kind & FILE_ATTRIBUTE_REPARSE_POINT)) return look_at_file(path, info);
    *info = (struct stat){.st_mode = S_IFLNK};
    return 0;
}

static int move_file(const char *from, const char *to) {
    if (!from || !to) return refused(EFAULT);
    wchar_t *names[] = {wide(from), wide(to)};
    BOOL good = MoveFileExW(names[0], names[1], MOVEFILE_REPLACE_EXISTING);
    DWORD why = GetLastError();
    free(names[0]), free(names[1]);
    return good ? 0 : failed_as(why);
}

static int with_path(const char *path, int (*does)(const wchar_t *)) {
    if (!path) return refused(EFAULT);
    wchar_t *name = wide(path);
    int result = does(name);
    free(name);
    return result;
}

static int drop_file(const char *path) { return with_path(path, _wunlink); }
static int go_into(const char *path) { return with_path(path, _wchdir); }
static int new_directory(const char *path, int) { return with_path(path, _wmkdir); }

static char *where_we_are(char *, size_t) {
    wchar_t *path = _wgetcwd(nullptr, 0);
    char *out = path ? narrow(path) : nullptr;
    free(path);
    return out;
}

static long long number_to_share(int file) { return (long long)socket_of(file); }
static int shared_file(long long number) { return plugged((SOCKET)number); }

enum { FTW_DEPTH = 1, FTW_PHYS = 2 };
struct FTW { int base, level; };

// Every file below `path` first, then the directory itself. Links are not followed.
static int nftw(const char *path, int (*does)(const char *, const struct stat *, int, struct FTW *), int, int) {
    struct stat info = {};
    if (look_at_link(path, &info)) return -1;
    if (S_ISDIR(info.st_mode)) {
        size_t len = strlen(path);
        char *all = malloc(len + 3);
        if (!all) abort();
        memcpy(all, path, len), memcpy(all + len, "/*", 3);
        wchar_t *name = wide(all);
        free(all);
        WIN32_FIND_DATAW entry;
        HANDLE at = FindFirstFileW(name, &entry);
        free(name);
        int result = 0;
        for (BOOL good = at != INVALID_HANDLE_VALUE; good && !result; good = FindNextFileW(at, &entry)) {
            if (wcscmp(entry.cFileName, L".") == 0 || wcscmp(entry.cFileName, L"..") == 0) continue;
            char *part = narrow(entry.cFileName), *inner = malloc(len + strlen(part) + 2);
            if (!inner) abort();
            memcpy(inner, path, len), inner[len] = '/', strcpy(inner + len + 1, part);
            result = nftw(inner, does, 0, 0);
            free(part), free(inner);
        }
        if (at != INVALID_HANDLE_VALUE) FindClose(at);
        if (result) return result;
    }
    return does(path, &info, 0, &(struct FTW){});
}

// `remove` of C leaves directories alone here.
static int remove_any(const char *path) {
    wchar_t *name = wide(path);
    DWORD kind = GetFileAttributesW(name);
    int result = kind != INVALID_FILE_ATTRIBUTES && kind & FILE_ATTRIBUTE_DIRECTORY ? _wrmdir(name) : _wunlink(name);
    free(name);
    return result;
}

static int terminal_at(int file) { return file >= 0 && !is_socket(file) && GetConsoleMode(handle_in(file), &(DWORD){0}) != 0; }

#define open open_file
#define close close_file
#define read read_file
#define write write_file
#define ftruncate cut_file
#define stat(path, info) look_at_file(path, info)
#define lstat look_at_link
#define fstat look_at_open
#define rename move_file
#define unlink drop_file
#define chdir go_into
#define mkdir new_directory
#define getcwd where_we_are
#define remove remove_any
#define isatty terminal_at

// A terminal that gives whole lines shows what is typed only while somebody reads, and then does not return before the
// line is complete. So a thread reads it, and the tasks go on meanwhile.
enum { LINE_NONE, LINE_TYPED, LINE_THERE, LINE_FAILED };
static volatile LONG line_state;
static char line_bytes[1 << 13];
static DWORD line_len, line_at, line_error;
static HANDLE line_reader;
static volatile bool line_is_over;

static bool reads_lines(HANDLE at) {
    DWORD mode;
    return GetConsoleMode(at, &mode) && mode & ENABLE_LINE_INPUT;
}

static DWORD WINAPI read_line_there(void *at) {
    BOOL good;
    // A key that interrupts the program ends the read with nothing, too.
    do {
        SetLastError(0);
        good = ReadFile(at, line_bytes, sizeof line_bytes, &line_len, nullptr);
        line_error = GetLastError();
    } while (!line_is_over && !line_len && line_error == ERROR_OPERATION_ABORTED);
    line_at = 0;
    InterlockedExchange(&line_state, good ? LINE_THERE : LINE_FAILED);
    return 0;
}

static void begin_line(HANDLE at) {
    if (line_state != LINE_NONE) return;
    if (line_reader) CloseHandle(line_reader);
    line_is_over = false;
    line_state = LINE_TYPED;
    line_reader = CreateThread(nullptr, 0, read_line_there, at, 0, nullptr);
    if (!line_reader) line_error = GetLastError(), line_state = LINE_FAILED;
}

// The program reads single keys from now on.
static void end_line(void) {
    if (line_state != LINE_TYPED) return;
    line_is_over = true;
    while (WaitForSingleObject(line_reader, 1) == WAIT_TIMEOUT) CancelSynchronousIo(line_reader);
    if (!line_len) line_state = LINE_NONE;
}

static ssize_t read_line(HANDLE at, char *to, size_t len) {
    begin_line(at);
    if (line_state == LINE_TYPED) WaitForSingleObject(line_reader, INFINITE);
    if (line_state == LINE_FAILED) return line_state = LINE_NONE, failed_as(line_error);
    size_t part = line_len - line_at < len ? line_len - line_at : len;
    memcpy(to, line_bytes + line_at, part);
    line_at += (DWORD)part;
    if (line_at == line_len) line_state = LINE_NONE;
    return (ssize_t)part;
}

// Is there something to read in a file that is no socket, or room to write? 0 for neither.
static short state_of(int file, short wanted, bool has_waited) {
    HANDLE at = handle_in(file);
    if (at == INVALID_HANDLE_VALUE) return POLLNVAL;
    DWORD kind = GetFileType(at), there = 0;
    if (kind == FILE_TYPE_CHAR && wanted & POLLIN && GetConsoleMode(at, &(DWORD){0})) {
        if (file == 0 && reads_lines(at)) return begin_line(at), line_state != LINE_TYPED ? POLLIN : 0;
        if (file == 0) end_line();
        if (file == 0 && line_state) return POLLIN;
        // Other events than keys do not make anything to read.
        INPUT_RECORD event;
        while (PeekConsoleInputW(at, &event, 1, &there) && there) {
            if (event.EventType == KEY_EVENT && event.Event.KeyEvent.bKeyDown && event.Event.KeyEvent.uChar.UnicodeChar) return POLLIN;
            ReadConsoleInputW(at, &event, 1, &there);
        }
        return 0;
    }
    if (kind != FILE_TYPE_PIPE) return wanted & (POLLIN | POLLOUT);
    short state = 0;
    if (wanted & POLLIN) {
        if (!PeekNamedPipe(at, nullptr, 0, nullptr, &there, nullptr)) state |= POLLHUP;
        else if (there) state |= POLLIN;
    }
    // Nothing tells how much room there is, so whoever waits for it tries again after a moment.
    if (wanted & POLLOUT && has_waited) state |= POLLOUT;
    return state;
}

// Queues of events, as `epoll` of Linux has them. They are files from `QUEUES` on, and `poll` takes them too.
enum { QUEUES = 1 << 24, EPOLL_CLOEXEC = 0, EPOLL_CTL_ADD = 1, EPOLL_CTL_DEL, EPOLL_CTL_MOD };
enum { EPOLLIN = 1, EPOLLOUT = 4, EPOLLERR = 8, EPOLLHUP = 16, EPOLLRDHUP = 1 << 13 };
#define EPOLLET (1u << 31)
struct epoll_event { uint32_t events; union { uint64_t u64; } data; };
// What was told: that there is something to read, room to write, an end, a fault; and how the socket was then. `came` is
// how many bytes had arrived. Of a file that is no socket only `told_read` counts.
typedef struct { int file; struct epoll_event event; bool told_read, told_write, told_end, told_fault; unsigned emptied, filled; int64_t came; } Watch;
// `turn`: where it goes on when it cannot tell everything at once.
typedef struct { Watch *all; int count, room, turn; bool is_open; } EventQueue;
static EventQueue *queues;
static int queue_count;

static EventQueue *queue_of(int file) { return file >= QUEUES && file - QUEUES < queue_count && queues[file - QUEUES].is_open ? &queues[file - QUEUES] : nullptr; }

static bool close_queue(int file) {
    EventQueue *q = queue_of(file);
    if (q) free(q->all), *q = (EventQueue){};
    return q != nullptr;
}

// The next file may have the same number.
static void leave_queues(int file) {
    for (int i = 0; i < queue_count; i++) {
        EventQueue *q = &queues[i];
        for (int k = q->count; k--;) if (q->all[k].file == file) q->all[k] = q->all[--q->count];
    }
}

static int epoll_create1(int) {
    int i = 0;
    while (i < queue_count && queues[i].is_open) i++;
    if (i == queue_count) {
        queues = realloc(queues, (size_t)++queue_count * sizeof *queues);
        if (!queues) abort();
    }
    queues[i] = (EventQueue){.is_open = true};
    return QUEUES + i;
}

static int epoll_ctl(int queue, int what, int file, const struct epoll_event *event) {
    EventQueue *q = queue_of(queue);
    if (!q) return refused(EBADF);
    int i = 0;
    while (i < q->count && q->all[i].file != file) i++;
    if (what == EPOLL_CTL_ADD ? i < q->count : i == q->count) return errno = i < q->count ? EEXIST : ENOENT, -1;
    if (what == EPOLL_CTL_DEL) return q->all[i] = q->all[--q->count], 0;
    if (i == q->room) {
        q->all = realloc(q->all, (size_t)(q->room = q->room ? q->room * 2 : 16) * sizeof *q->all);
        if (!q->all) abort();
    }
    q->count += what == EPOLL_CTL_ADD;
    q->all[i] = (Watch){.file = file, .event = *event};
    return 0;
}

// One file that is asked, for `owner`: a place in the list of `poll`, or in a queue. `known` is no news: `WSAPoll` always
// tells of an end and of faults. With `counts`, more than `unread` bytes to read are news. `is_slow`: asked again after a
// moment, as `WSAPoll` would not wait for it.
typedef struct { int file, owner; short wanted, known, found; bool counts, is_slow; int64_t unread; } Asked;
typedef struct { Asked *all; int count, room; } Asking;

static void ask(Asking *a, Asked one) {
    if (a->count == a->room) {
        a->all = realloc(a->all, (size_t)(a->room = a->room ? a->room * 2 : 64) * sizeof *a->all);
        if (!a->all) abort();
    }
    a->all[a->count++] = one;
}

// What a queue still has to tell of. With `EPOLLET` it tells of each thing once: of more bytes when some have arrived, of
// room when there was none. Windows knows only what is there now.
static void ask_watch(Asking *a, const Watch *w, int owner) {
    uint32_t events = w->event.events;
    bool is_once = events & EPOLLET;
    Asked one = {.file = w->file, .owner = owner, .wanted = (short)((events & EPOLLIN ? POLLIN : 0) | (events & EPOLLOUT ? POLLOUT : 0))};
    if (!is_socket(w->file)) {
        if (!(is_once && w->told_read)) ask(a, one);
        return;
    }
    if (!(events & (EPOLLIN | EPOLLRDHUP))) one.known |= POLLHUP;
    if (is_once) {
        Plug plug = plug_of(w->file);
        if (w->told_end) one.known |= POLLHUP;
        if (w->told_fault) one.known |= POLLERR;
        if (w->told_write && plug.filled == w->filled) one.wanted &= ~POLLOUT;
        if (events & EPOLLIN && w->told_read && plug.emptied == w->emptied) {
            one.wanted &= ~POLLIN;
            one.counts = !w->told_end;
            one.unread = w->came - plug.taken;
        }
        if (!one.wanted && w->told_end && w->told_fault) return;
        one.is_slow = one.counts || w->told_end || w->told_fault;
    }
    ask(a, one);
}

static int64_t unread_in(int file) {
    u_long there = 0;
    return ioctlsocket(socket_of(file), FIONREAD, &there) ? 0 : (int64_t)there;
}

// Asks the sockets of `a` that are slow, or the others, for at most `wait` milliseconds. Gives how many have something.
static int ask_sockets(Asking *a, bool slow, int wait) {
    static WSAPOLLFD *sockets;
    static int room;
    if (room < a->count) {
        sockets = realloc(sockets, (size_t)(room = a->count * 2) * sizeof *sockets);
        if (!sockets) abort();
    }
    int count = 0, ready = 0;
    for (int i = 0; i < a->count; i++) {
        Asked *one = &a->all[i];
        if (is_socket(one->file) && one->is_slow == slow && one->found != POLLNVAL) sockets[count++] = (WSAPOLLFD){.fd = socket_of(one->file), .events = one->wanted};
    }
    if (!count) return 0;
    int found = WSAPoll(sockets, (ULONG)count, wait);
    if (found < 0) return failed_as((DWORD)WSAGetLastError());
    for (int i = 0, next = 0; i < a->count; i++) {
        Asked *one = &a->all[i];
        if (!is_socket(one->file) || one->is_slow != slow || one->found == POLLNVAL) continue;
        short all = sockets[next++].revents;
        one->found = all & ~one->known;
        if (one->counts && unread_in(one->file) > one->unread) one->found |= POLLIN;
        // Only what is known already: from now on it would keep the others from waiting.
        if (all && !one->found) one->is_slow = true;
        ready += one->found != 0;
    }
    return ready;
}

// Looks at all of them until there is something in one or `limit` milliseconds are over. Gives how many have something.
static int look_at(Asking *a, int limit) {
    ULONGLONG begin = GetTickCount64();
    int pause = 0;
    bool has_waited = false;
    for (;;) {
        int fast = 0, slow = 0, ready = 0;
        for (int i = 0; i < a->count; i++) {
            Asked *one = &a->all[i];
            bool plugged_in = is_socket(one->file);
            one->found = !plugged_in ? state_of(one->file, one->wanted, has_waited) : socket_of(one->file) == INVALID_SOCKET ? POLLNVAL : 0;
            fast += plugged_in && !one->is_slow, slow += !plugged_in || one->is_slow;
            ready += one->found != 0;
        }
        int found = slow ? ask_sockets(a, true, 0) : 0;
        if (found < 0) return -1;
        ready += found;
        ULONGLONG gone = GetTickCount64() - begin;
        int left = limit < 0 ? -1 : gone >= (ULONGLONG)limit ? 0 : limit - (int)gone;
        // Those that are slow, and files that are no sockets, do not wake anybody.
        int wait = ready ? 0 : slow && (left < 0 || left > pause) ? pause : left;
        if (fast) {
            found = ask_sockets(a, false, wait);
            if (found < 0) return -1;
            ready += found;
        } else if (!ready && wait) {
            Sleep(wait < 0 ? INFINITE : (DWORD)wait);
        }
        if (ready || !left) return ready;
        has_waited |= wait != 0;
        pause = pause < 8 ? pause * 2 + 1 : 10;
    }
}

static int epoll_wait(int queue, struct epoll_event *to, int most_events, int limit) {
    EventQueue *q = queue_of(queue);
    if (!q) return refused(EBADF);
    Asking a = {};
    for (int i = 0; i < q->count; i++) ask_watch(&a, &q->all[i], i);
    int count = 0, ready = look_at(&a, limit), first = q->turn < a.count ? q->turn : 0;
    q->turn = 0;
    for (int i = 0; i < a.count && ready > 0; i++) {
        int at = (first + i) % a.count;
        if (count == most_events) {
            q->turn = at;
            break;
        }
        Watch *w = &q->all[a.all[at].owner];
        short found = a.all[at].found;
        uint32_t events = (found & POLLIN ? EPOLLIN : 0) | (found & POLLOUT ? EPOLLOUT : 0) | (found & (POLLERR | POLLNVAL) ? EPOLLERR | EPOLLHUP : 0);
        // The other side sends no more, which is something to read.
        if (found & POLLHUP) events |= EPOLLIN | EPOLLRDHUP;
        events &= w->event.events | EPOLLERR | EPOLLHUP;
        if (!events) continue;
        if (is_socket(w->file) && w->event.events & EPOLLET) {
            Plug plug = plug_of(w->file);
            if (events & EPOLLIN) w->told_read = true, w->emptied = plug.emptied, w->came = plug.taken + unread_in(w->file);
            if (events & EPOLLOUT) w->told_write = true, w->filled = plug.filled;
            if (found & POLLHUP) w->told_end = true;
            if (found & (POLLERR | POLLNVAL)) w->told_fault = true;
        } else {
            w->told_read = true;
        }
        to[count++] = (struct epoll_event){.events = events, .data = w->event.data};
    }
    free(a.all);
    return ready < 0 ? -1 : count;
}

static int look_at_all(struct pollfd *files, nfds_t count, int limit) {
    Asking a = {};
    for (nfds_t i = 0; i < count; i++) {
        int file = (int)files[i].fd;
        files[i].revents = 0;
        EventQueue *q = queue_of(file);
        for (int k = 0; q && k < q->count; k++) ask_watch(&a, &q->all[k], (int)i);
        short wanted = files[i].events & (POLLIN | POLLOUT);
        // To who only waits for room, it is no news that the other side sends no more.
        if (!q && file >= 0) ask(&a, (Asked){.file = file, .owner = (int)i, .wanted = wanted, .known = wanted == POLLOUT && is_socket(file) ? POLLHUP : 0});
    }
    int ready = look_at(&a, limit);
    for (int i = 0; i < a.count && ready > 0; i++) {
        struct pollfd *file = &files[a.all[i].owner];
        if (a.all[i].found) file->revents |= queue_of((int)file->fd) ? POLLIN : a.all[i].found;
    }
    free(a.all);
    if (ready <= 0) return ready;
    ready = 0;
    for (nfds_t i = 0; i < count; i++) ready += files[i].revents != 0;
    return ready;
}

#define poll look_at_all

// --- memory ---

enum { PROT_NONE, PROT_READ, PROT_WRITE, PROT_EXEC = 4, MAP_PRIVATE = 0, MAP_SHARED = 1, MAP_ANONYMOUS = 2, MAP_NORESERVE = 0, MS_SYNC = 0 };
#define MAP_FAILED ((void *)-1)

static DWORD protection(int access) {
    if (access & PROT_EXEC) return access & PROT_WRITE ? PAGE_EXECUTE_READWRITE : PAGE_EXECUTE_READ;
    return access & PROT_WRITE ? PAGE_READWRITE : access & PROT_READ ? PAGE_READONLY : PAGE_NOACCESS;
}

static void *mmap(void *, size_t size, int access, int flags, int file, int64_t from) {
    if (flags & MAP_ANONYMOUS) {
        void *at = VirtualAlloc(nullptr, size, MEM_RESERVE | MEM_COMMIT, protection(access));
        return at ? at : (failed_as(GetLastError()), MAP_FAILED);
    }
    bool copies = !(flags & MAP_SHARED) && access & PROT_WRITE;
    HANDLE map = CreateFileMappingW(handle_in(file), nullptr, copies ? PAGE_WRITECOPY : protection(access), 0, 0, nullptr);
    if (!map) return failed_as(GetLastError()), MAP_FAILED;
    DWORD kind = copies ? FILE_MAP_COPY : (access & PROT_WRITE ? FILE_MAP_WRITE : FILE_MAP_READ) | (access & PROT_EXEC ? FILE_MAP_EXECUTE : 0);
    void *at = MapViewOfFile(map, kind, (DWORD)(from >> 32), (DWORD)from, size);
    DWORD why = GetLastError();
    CloseHandle(map);
    return at ? at : (failed_as(why), MAP_FAILED);
}

static int munmap(void *at, size_t) {
    MEMORY_BASIC_INFORMATION about;
    if (!VirtualQuery(at, &about, sizeof about)) return failed_as(GetLastError());
    return (about.Type == MEM_MAPPED ? UnmapViewOfFile(at) : VirtualFree(at, 0, MEM_RELEASE)) ? 0 : failed_as(GetLastError());
}

static int msync(void *at, size_t size, int) { return FlushViewOfFile(at, size) ? 0 : failed_as(GetLastError()); }

// Memory that several programs share is a file that the system keeps in memory as long as it can.
static wchar_t *place_of_shared(const char *name) {
    wchar_t *own = wide(name + (*name == '/')), where[MAX_PATH + 1];
    DWORD len = GetTempPathW(MAX_PATH + 1, where);
    size_t size = len + wcslen(own) + 16;
    wchar_t *path = malloc(size * sizeof *path);
    if (!path) abort();
    where[len <= MAX_PATH ? len : 0] = 0;
    for (wchar_t *c = own; *c; c++) if (*c == L'/' || *c == L'\\' || *c == L':') *c = L'_';
    _snwprintf(path, size, L"%lssuper-shm-%ls", where, own);
    free(own);
    return path;
}

static int shm_open(const char *name, int, int) {
    wchar_t *path = place_of_shared(name), *gone = place_of_shared("gone"), *all = malloc((wcslen(gone) + 3) * sizeof *all);
    if (!all) abort();
    // Names that were forgotten while a program had the memory.
    wcscpy(all, gone), wcscat(all, L"-*");
    WIN32_FIND_DATAW entry;
    HANDLE found = FindFirstFileW(all, &entry);
    for (BOOL good = found != INVALID_HANDLE_VALUE; good; good = FindNextFileW(found, &entry)) {
        char *part = narrow(entry.cFileName);
        wchar_t *old = place_of_shared(part + strlen("super-shm-"));
        DeleteFileW(old);
        free(part), free(old);
    }
    if (found != INVALID_HANDLE_VALUE) FindClose(found);
    free(gone), free(all);
    HANDLE at = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_TEMPORARY, nullptr);
    DWORD why = GetLastError();
    free(path);
    if (at == INVALID_HANDLE_VALUE) return failed_as(why);
    int file = _open_osfhandle((intptr_t)at, _O_BINARY | _O_NOINHERIT);
    if (file < 0) CloseHandle(at);
    return file;
}

static int shm_unlink(const char *name) {
    wchar_t *path = place_of_shared(name);
    BOOL good = DeleteFileW(path);
    DWORD why = GetLastError();
    if (!good && why != ERROR_FILE_NOT_FOUND) {
        // A program has it. It keeps the memory, and the name is free.
        static unsigned count;
        char gone[64];
        snprintf(gone, sizeof gone, "gone-%lu-%llu-%u", GetCurrentProcessId(), GetTickCount64(), count++);
        wchar_t *other = place_of_shared(gone);
        good = MoveFileExW(path, other, 0);
        free(other);
    }
    free(path);
    return good ? 0 : failed_as(why);
}

// --- libraries ---

enum { RTLD_NOW, RTLD_LOCAL = 0 };
static DWORD library_error;

static void *dlopen(const char *path, int) {
    if (!path) return GetModuleHandleW(nullptr);
    wchar_t *name = wide(path);
    void *library = LoadLibraryW(name);
    library_error = GetLastError();
    free(name);
    return library;
}

static void *dlsym(void *library, const char *name) {
    void *at = (void *)GetProcAddress(library, name);
    library_error = GetLastError();
    // The program itself has the names of the C library, too.
    if (!at && library == GetModuleHandleW(nullptr)) {
        static const wchar_t *const usual[] = {L"ucrtbase.dll", L"msvcrt.dll", L"kernel32.dll"};
        for (int i = 0; i < 3 && !at; i++) {
            HMODULE other = GetModuleHandleW(usual[i]);
            at = other ? (void *)GetProcAddress(other, name) : nullptr;
        }
    }
    return at;
}

static int dlclose(void *library) { return library == GetModuleHandleW(nullptr) || FreeLibrary(library) ? 0 : -1; }

static const char *dlerror(void) {
    static char *text;
    wchar_t buffer[512];
    if (!library_error) return nullptr;
    DWORD len = FormatMessageW(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, nullptr, library_error, 0, buffer, 512, nullptr);
    while (len && (buffer[len - 1] == L'\n' || buffer[len - 1] == L'\r')) len--;
    buffer[len] = 0;
    library_error = 0;
    free(text);
    return text = narrow(buffer);
}

// --- chance, processors and variables ---

BOOLEAN NTAPI SystemFunction036(void *, ULONG);
static int getentropy(void *to, size_t len) { return SystemFunction036(to, (ULONG)len) ? 0 : refused(EIO); }

enum { _SC_NPROCESSORS_ONLN };
static long sysconf(int) { return (long)GetActiveProcessorCount(ALL_PROCESSOR_GROUPS); }

static char **own_variables;

// The variables as the program sees them, in UTF-8. The list stays until the next call.
static char **variables(void) {
    if (own_variables) for (char **at = own_variables; *at; at++) free(*at);
    free(own_variables);
    wchar_t *block = GetEnvironmentStringsW();
    size_t count = 0;
    for (wchar_t *at = block; at && *at; at += wcslen(at) + 1) count++;
    own_variables = calloc(count + 1, sizeof *own_variables);
    if (!own_variables) abort();
    count = 0;
    // Those that begin with `=` are the directories of the drives.
    for (wchar_t *at = block; at && *at; at += wcslen(at) + 1) if (*at != L'=') own_variables[count++] = narrow(at);
    if (block) FreeEnvironmentStringsW(block);
    return own_variables;
}

#undef environ
#define environ variables()

static char *variable(const char *name) {
    // What was given stays, as programs keep it.
    typedef struct Kept { struct Kept *next; char *name, *value; } Kept;
    static Kept *kept;
    wchar_t *own = wide(name);
    DWORD size = GetEnvironmentVariableW(own, nullptr, 0);
    if (!size) return free(own), nullptr;
    wchar_t *value = malloc((size_t)(size + 1) * sizeof *value);
    if (!value) abort();
    value[0] = 0;
    GetEnvironmentVariableW(own, value, size + 1);
    char *text = narrow(value);
    free(own), free(value);
    for (Kept *k = kept; k; k = k->next) if (strcmp(k->name, name) == 0 && strcmp(k->value, text) == 0) return free(text), k->value;
    Kept *k = malloc(sizeof *k);
    if (!k) abort();
    *k = (Kept){kept, strdup(name), text};
    kept = k;
    return text;
}

static int set_variable(const char *name, const char *value, int) {
    wchar_t *own = wide(name), *text = value ? wide(value) : nullptr;
    BOOL good = SetEnvironmentVariableW(own, text);
    // The C library has a list of its own, for the time zone and the like.
    _wputenv_s(own, text ? text : L"");
    if (text && !*text) SetEnvironmentVariableW(own, text);
    free(own), free(text);
    return good ? 0 : failed_as(GetLastError());
}

#define getenv variable
#define setenv set_variable
#define unsetenv(name) set_variable(name, nullptr, 1)

static const char *own_path(void) {
    static char *path;
    if (path) return path;
    wchar_t name[1 << 15];
    name[GetModuleFileNameW(nullptr, name, (1 << 15) - 1)] = 0;
    return path = narrow(name);
}

// --- programs ---

struct rusage { struct timeval ru_utime, ru_stime; long ru_maxrss; };
enum { WNOHANG = 1, WNOWAIT = 2, SIGHUP = 1, SIGKILL = 9, SIGPIPE = 13 };
// Windows knows only the number that a program gives. These are for one that was stopped, by a signal of ours or by the
// system because of a mistake.
enum { STOPPED = 0x7A570000 };
#define WIFSIGNALED(status) (((status) & 0x7FFF0000) == STOPPED)
#define WIFEXITED(status) (!WIFSIGNALED(status))
#define WEXITSTATUS(status) (status)
#define WTERMSIG(status) ((status) & 255)
#define WCOREDUMP(status) false

typedef struct Program { struct Program *next; pid_t pid; HANDLE process, job; } Program;
static Program *programs;

static Program **program_of(pid_t pid) {
    Program **at = &programs;
    while (*at && (*at)->pid != pid) at = &(*at)->next;
    return at;
}

static struct timeval as_time(FILETIME t) {
    uint64_t all = ((uint64_t)t.dwHighDateTime << 32 | t.dwLowDateTime) / 10;
    return (struct timeval){.tv_sec = (long)(all / 1000000), .tv_usec = (long)(all % 1000000)};
}

static int meaning_of(DWORD code) {
    switch (code) {
        case STATUS_ACCESS_VIOLATION: case STATUS_STACK_OVERFLOW: case STATUS_IN_PAGE_ERROR: return STOPPED | SIGSEGV;
        case STATUS_ILLEGAL_INSTRUCTION: case STATUS_PRIVILEGED_INSTRUCTION: return STOPPED | SIGILL;
        case STATUS_INTEGER_DIVIDE_BY_ZERO: case STATUS_FLOAT_DIVIDE_BY_ZERO: return STOPPED | SIGFPE;
        case STATUS_CONTROL_C_EXIT: return STOPPED | SIGINT;
        case 0xC0000409: return STOPPED | SIGABRT;
        default: return (int)code;
    }
}

static pid_t wait4(pid_t pid, int *status, int how, struct rusage *used) {
    Program **at = program_of(pid), *p = *at;
    if (!p) return refused(ECHILD);
    if (WaitForSingleObject(p->process, how & WNOHANG ? 0 : INFINITE) == WAIT_TIMEOUT) return 0;
    DWORD code = 0;
    FILETIME begin, end, system, user;
    GetExitCodeProcess(p->process, &code);
    if (used && GetProcessTimes(p->process, &begin, &end, &system, &user)) *used = (struct rusage){as_time(user), as_time(system), 0};
    if (status) *status = meaning_of(code);
    if (how & WNOWAIT) return pid;
    *at = p->next;
    CloseHandle(p->process);
    if (p->job) CloseHandle(p->job);
    free(p);
    return pid;
}

static pid_t waitpid(pid_t pid, int *status, int how) { return wait4(pid, status, how, nullptr); }

// A number below zero means the whole group of that program.
static int kill(pid_t pid, int number) {
    Program *p = *program_of(pid < 0 ? -pid : pid);
    if (!p) return refused(ESRCH);
    if (pid < 0 && p->job) {
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION about = {};
        if (QueryInformationJobObject(p->job, JobObjectBasicAccountingInformation, &about, sizeof about, nullptr) && !about.ActiveProcesses) return refused(ESRCH);
    } else if (WaitForSingleObject(p->process, 0) != WAIT_TIMEOUT) {
        return refused(ESRCH);
    }
    if (number == 0) return 0;
    UINT code = (UINT)(STOPPED | (number & 255));
    return (pid < 0 && p->job ? TerminateJobObject(p->job, code) : TerminateProcess(p->process, code)) ? 0 : failed_as(GetLastError());
}

typedef struct { wchar_t *text; size_t len, room; } Line;

static void add_wide(Line *line, const wchar_t *text, size_t len) {
    if (line->len + len + 2 > line->room) {
        line->room = (line->len + len + 2) * 2;
        line->text = realloc(line->text, line->room * sizeof *line->text);
        if (!line->text) abort();
    }
    memcpy(line->text + line->len, text, len * sizeof *text);
    line->len += len;
    line->text[line->len] = line->text[line->len + 1] = 0;
}

// A word such that the C library of the other program takes it out of the line again as it was.
static void add_word(Line *line, const char *word) {
    wchar_t *own = wide(word);
    if (line->len) add_wide(line, L" ", 1);
    bool is_plain = *own && !wcspbrk(own, L" \t\n\v\"");
    if (is_plain) {
        add_wide(line, own, wcslen(own));
    } else {
        add_wide(line, L"\"", 1);
        for (wchar_t *at = own;; at++) {
            size_t slashes = 0;
            while (*at == L'\\') at++, slashes++;
            size_t wanted = !*at ? slashes * 2 : *at == L'"' ? slashes * 2 + 1 : slashes;
            for (size_t i = 0; i < wanted; i++) add_wide(line, L"\\", 1);
            if (!*at) break;
            add_wide(line, at, 1);
        }
        add_wide(line, L"\"", 1);
    }
    free(own);
}

// The variables that another program gets, each as `NAME=value`.
typedef struct { wchar_t **all; int count, room; } Variables;

// Is `one` the variable of `other`? Small and large letters are the same, and a name may begin with `=`.
static int compare_names(const wchar_t *one, const wchar_t *other) {
    const wchar_t *ends[] = {wcschr(one + (*one != 0), L'='), wcschr(other + (*other != 0), L'=')};
    int lens[] = {ends[0] ? (int)(ends[0] - one) : (int)wcslen(one), ends[1] ? (int)(ends[1] - other) : (int)wcslen(other)};
    return CompareStringOrdinal(one, lens[0], other, lens[1], TRUE) - CSTR_EQUAL;
}

// Takes `entry` in place of the one of that name; without a `=`, that one goes.
static void put_variable(Variables *v, wchar_t *entry) {
    int i = 0;
    while (i < v->count && compare_names(v->all[i], entry) != 0) i++;
    if (i < v->count) free(v->all[i]), v->all[i] = v->all[--v->count];
    if (!wcschr(entry + (*entry != 0), L'=')) {
        free(entry);
        return;
    }
    if (v->count == v->room) {
        v->all = realloc(v->all, (size_t)(v->room = v->room ? v->room * 2 : 64) * sizeof *v->all);
        if (!v->all) abort();
    }
    v->all[v->count++] = entry;
}

static void set_in(Variables *v, const char *name, const char *value) {
    wchar_t *own = wide(name), *text = value ? wide(value) : nullptr;
    size_t len = wcslen(own) + (text ? wcslen(text) + 1 : 0) + 1;
    wchar_t *entry = malloc(len * sizeof *entry);
    if (!entry) abort();
    wcscpy(entry, own);
    if (text) wcscat(entry, L"="), wcscat(entry, text);
    free(own), free(text);
    put_variable(v, entry);
}

static Variables our_variables(void) {
    Variables v = {};
    wchar_t *block = GetEnvironmentStringsW();
    for (wchar_t *at = block; at && *at; at += wcslen(at) + 1) {
        wchar_t *entry = _wcsdup(at);
        if (!entry) abort();
        put_variable(&v, entry);
    }
    if (block) FreeEnvironmentStringsW(block);
    return v;
}

static int compare_entries(const void *one, const void *other) { return compare_names(*(wchar_t *const *)one, *(wchar_t *const *)other); }

// As the system wants them: in order, one behind the other. Frees `v`.
static Line block_of(Variables *v) {
    Line line = {};
    if (v->count) qsort(v->all, (size_t)v->count, sizeof *v->all, compare_entries);
    for (int i = 0; i < v->count; i++) add_wide(&line, v->all[i], wcslen(v->all[i]) + 1), free(v->all[i]);
    add_wide(&line, L"\0", 1);
    free(v->all);
    *v = (Variables){};
    return line;
}

// The places of `PATH` in `variables`, or in ours, and behind them those of the system. An empty one would be the directory
// that we are in.
static Line places_in(const wchar_t *variables) {
    Line places = {};
    wchar_t *ours = variables ? nullptr : GetEnvironmentStringsW(), system[MAX_PATH + 1];
    for (const wchar_t *at = variables ? variables : ours; at && *at; at += wcslen(at) + 1) {
        if (compare_names(at, L"PATH") != 0) continue;
        for (const wchar_t *from = at + 5; *from;) {
            size_t len = wcscspn(from, L";");
            if (len) add_wide(&places, from, len), add_wide(&places, L";", 1);
            from += len + (from[len] != 0);
        }
    }
    if (ours) FreeEnvironmentStringsW(ours);
    add_wide(&places, system, GetSystemDirectoryW(system, MAX_PATH));
    add_wide(&places, L";", 1);
    add_wide(&places, system, GetWindowsDirectoryW(system, MAX_PATH));
    return places;
}

// Where a program is: only a name is looked for in the places of `PATH`, and never in the directory that we are in.
static wchar_t *found_program(const char *name, const wchar_t *variables) {
    enum { ROOM = 1 << 15 };
    static wchar_t path[ROOM], at[ROOM];
    Line own = {};
    wchar_t *text = wide(name);
    add_wide(&own, text, wcslen(text));
    free(text);
    DWORD len = 0;
    if (wcspbrk(own.text, L"/\\:")) {
        size_t size = own.len;
        add_wide(&own, L".exe", 4);
        DWORD kind = GetFileAttributesW(own.text);
        if (size < 4 || _wcsicmp(own.text + size - 4, L".exe") == 0 || kind == INVALID_FILE_ATTRIBUTES || kind & FILE_ATTRIBUTE_DIRECTORY) own.text[size] = 0;
        if (GetFileAttributesW(own.text) != INVALID_FILE_ATTRIBUTES) len = GetFullPathNameW(own.text, ROOM, path, nullptr);
    } else if (own.len) {
        Line places = places_in(variables);
        static const wchar_t *const ends[] = {L".exe", L".cmd", L".bat"};
        for (int i = 0; i < 3 && !len; i++) len = SearchPathW(places.text, own.text, ends[i], ROOM, at, nullptr);
        free(places.text);
        // The program may start in another directory.
        if (len && len < ROOM) len = GetFullPathNameW(at, ROOM, path, nullptr);
    }
    free(own.text);
    return len && len < ROOM ? path : nullptr;
}

static bool is_batch(const wchar_t *path) {
    size_t len = wcslen(path);
    return len >= 4 && (_wcsicmp(path + len - 4, L".bat") == 0 || _wcsicmp(path + len - 4, L".cmd") == 0);
}

// A word for the interpreter of batch files, which reads its line in its own way: everything that means something to it
// stands in quotes, a quote is doubled, and `%` gets an empty variable in front so that it does not begin the name of one.
static bool add_batch_word(Line *line, const char *word) {
    wchar_t *own = wide(word);
    size_t len = wcslen(own), slashes = 0;
    bool good = !wcspbrk(own, L"\r\n"), quoted = !len || own[len - 1] == L'\\';
    for (size_t i = 0; i < len; i++) quoted |= own[i] < 128 && !iswalnum(own[i]) && !wcschr(L"#$*+-./:?@\\_", own[i]);
    add_wide(line, quoted ? L" \"" : L" ", quoted ? 2 : 1);
    for (size_t i = 0; good && i < len; i++) {
        if (own[i] == L'"') {
            for (size_t k = 0; k < slashes; k++) add_wide(line, L"\\", 1);
            add_wide(line, L"\"", 1);
        } else if (own[i] == L'%') {
            add_wide(line, L"%%cd:~,", 7);
        }
        slashes = own[i] == L'\\' ? slashes + 1 : 0;
        add_wide(line, &own[i], 1);
    }
    for (size_t k = 0; quoted && k < slashes; k++) add_wide(line, L"\\", 1);
    if (quoted) add_wide(line, L"\"", 1);
    free(own);
    return good;
}

// Starts a program with `variables`, a block as the system wants it, or with ours. `given` are its input, output and errors. Gives its number, or
// -1 and the reason in `errno`. It gets `shared` of our handles beside these, all that may be passed on.
static pid_t start_program(const char **words, const char *where, const int given[3], bool own_group, bool shared, const wchar_t *variables) {
    wchar_t *path = found_program(words[0], variables);
    if (!path) return refused(ENOENT);
    Line line = {};
    if (is_batch(path)) {
        // These mean something to the interpreter in quotes, too.
        if (wcspbrk(path, L"\"^%")) return refused(EILSEQ);
        static wchar_t interpreter[MAX_PATH + 16];
        static const wchar_t how[] = L"cmd.exe /e:ON /v:OFF /d /c \"\"";
        add_wide(&line, how, wcslen(how));
        // By its full path: the interpreter would look in the directory that it is in first.
        add_wide(&line, path, wcslen(path));
        add_wide(&line, L"\"", 1);
        for (int i = 1; words[i]; i++) {
            if (add_batch_word(&line, words[i])) continue;
            free(line.text);
            return refused(EILSEQ);
        }
        add_wide(&line, L"\"", 1);
        wcscpy(interpreter + GetSystemDirectoryW(interpreter, MAX_PATH), L"\\cmd.exe");
        path = interpreter;
    } else {
        for (int i = 0; words[i]; i++) add_word(&line, words[i]);
    }
    HANDLE streams[3], only[3];
    int count = 0;
    for (int i = 0; i < 3; i++) {
        // One of its own, so that ours keep to this program.
        if (!DuplicateHandle(GetCurrentProcess(), handle_in(given[i]), GetCurrentProcess(), &streams[i], 0, TRUE, DUPLICATE_SAME_ACCESS)) streams[i] = nullptr;
        if (streams[i]) only[count++] = streams[i];
    }
    STARTUPINFOEXW about = {.StartupInfo = {.cb = sizeof about, .dwFlags = STARTF_USESTDHANDLES, .hStdInput = streams[0], .hStdOutput = streams[1], .hStdError = streams[2]}};
    SIZE_T size = 0;
    InitializeProcThreadAttributeList(nullptr, 1, 0, &size);
    about.lpAttributeList = malloc(size);
    if (!about.lpAttributeList) abort();
    InitializeProcThreadAttributeList(about.lpAttributeList, 1, 0, &size);
    // Without this list, the program would get what other threads are about to pass on.
    bool is_listed = !shared && count && UpdateProcThreadAttribute(about.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, only, (size_t)count * sizeof *only, nullptr, nullptr);
    if (!is_listed) about.StartupInfo.cb = sizeof about.StartupInfo;
    PROCESS_INFORMATION made = {};
    wchar_t *place = *where ? wide(where) : nullptr;
    BOOL good = CreateProcessW(path, line.text, nullptr, nullptr, TRUE, CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED | (is_listed ? EXTENDED_STARTUPINFO_PRESENT : 0) | (own_group ? CREATE_NEW_PROCESS_GROUP : 0), (void *)variables, place, &about.StartupInfo, &made);
    DWORD why = GetLastError();
    free(place), free(line.text);
    DeleteProcThreadAttributeList(about.lpAttributeList), free(about.lpAttributeList);
    for (int i = 0; i < count; i++) CloseHandle(only[i]);
    if (!good) return failed_as(why == ERROR_DIRECTORY ? ERROR_PATH_NOT_FOUND : why);
    Program *p = malloc(sizeof *p);
    if (!p) abort();
    *p = (Program){programs, (pid_t)made.dwProcessId, made.hProcess, own_group ? CreateJobObjectW(nullptr, nullptr) : nullptr};
    if (p->job) AssignProcessToJobObject(p->job, made.hProcess);
    ResumeThread(made.hThread);
    CloseHandle(made.hThread);
    programs = p;
    return p->pid;
}

// --- signals ---

struct sigaction { void (*sa_handler)(int); int sa_flags; };
static void (*volatile on_console[NSIG])(int);

static BOOL WINAPI told_by_console(DWORD event) {
    int number = event == CTRL_C_EVENT ? SIGINT : event == CTRL_BREAK_EVENT ? SIGBREAK : SIGTERM;
    void (*does)(int) = on_console[number];
    if (!does && number == SIGBREAK) does = on_console[number = SIGINT];
    if (!does) return FALSE;
    does(number);
    // The system ends the program as soon as this returns, unless it was a key.
    if (number == SIGTERM) Sleep(INFINITE);
    return TRUE;
}

static int sigaction(int number, const struct sigaction *act, struct sigaction *) {
    static bool is_told;
    if (number != SIGINT && number != SIGTERM && number != SIGBREAK) return refused(EINVAL);
    if (!is_told) is_told = SetConsoleCtrlHandler(told_by_console, TRUE);
    on_console[number] = act->sa_handler;
    // `raise` of the C library, for tests and for itself.
    signal(number, act->sa_handler);
    return 0;
}

static void prepare_system(void) {
    WSADATA about;
    WSAStartup(MAKEWORD(2, 2), &about);
    for (int i = 0; i < 3; i++) _setmode(i, _O_BINARY);
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    if (terminal_at(1)) {
        DWORD mode = 0;
        SetConsoleOutputCP(CP_UTF8);
        GetConsoleMode(handle_in(1), &mode);
        SetConsoleMode(handle_in(1), mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
    }
}

#endif
