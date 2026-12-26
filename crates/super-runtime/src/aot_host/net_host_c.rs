//! AOT networking/syscall host — toolchain-owned C emission (not a standalone `.c` file).
//!
//! Round 9: HTTP/serve/routing/framing live in Super (`stdlib/net/*`, `stdlib/io/socket.sr`).
//! This module emits irreducible OS ABI wrappers into every C23 AOT binary:
//! sockets, poll/epoll, signals, stdio, req/conn arena bridges, and byte-buffer
//! helpers (`sys_bytes_*`) that the AOT `SuperVal` model needs until denser
//! Super buffers replace them.
//!
//! `net_host.c` is deleted; this Rust module is the source of truth.

/// C23 fragment appended after [`crate::c_emit`] `RUNTIME_PRELUDE`.
pub const NET_HOST_C: &str = r###"
/* Embedded into every Super C23 AOT binary: TCP, poll, signals, stdio, color. */
#if defined(__wasm__) || defined(__wasi__)
static SuperVal super_host_net(const char *hn, SuperVal *args, int nargs) {
  /* Which host functions exist beyond this prelude: none. */
  if (hn && strcmp(hn, "sys_has") == 0) return super_bool(0);
  if (hn && strcmp(hn, "sys_req_enter") == 0) return super_int(0);
  if (hn && strcmp(hn, "sys_req_leave") == 0) return super_bool(1);
  if (hn && strcmp(hn, "sys_req_keep_str") == 0) {
    return nargs && args[0].tag == SUPER_TAG_STR ? super_take(args) : super_str(SUP_LIT(""));
  }
  if (hn && strcmp(hn, "sys_req_promote") == 0) return nargs ? super_take(args) : SUPER_NULL;
  if (hn && strcmp(hn, "sys_req_stats") == 0) {
    SuperObj *o = super_obj_alloc_durable(3, 1, NULL);
    super_obj_put(o, SUP_LIT("arena_bytes"), super_int(0));
    super_obj_put(o, SUP_LIT("promoted_objs"), super_int(0));
    super_obj_put(o, SUP_LIT("stay_objs"), super_int(0));
    return super_obj_val(o);
  }
  if (hn && strcmp(hn, "sys_conn_enter") == 0) return super_int(0);
  if (hn && strcmp(hn, "sys_conn_leave") == 0) return super_int(0);
  if (hn && strcmp(hn, "sys_conn_stats") == 0) {
    SuperObj *o = super_obj_alloc_durable(4, 1, NULL);
    super_obj_put(o, SUP_LIT("arena_bytes"), super_int(0));
    super_obj_put(o, SUP_LIT("reclaimed_bytes"), super_int(0));
    super_obj_put(o, SUP_LIT("enter_count"), super_int(0));
    super_obj_put(o, SUP_LIT("leave_count"), super_int(0));
    return super_obj_val(o);
  }
  (void)args;
  (void)nargs;
  return SUPER_UNHANDLED;
}
#elif defined(_WIN32)
/*
 * Windows C23 AOT sockets via Winsock2 (Round 7 Option A).
 * Socket handles are returned as i64 (SOCKET cast); INVALID_SOCKET → error.
 */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>

static int g_wsa_ready = 0;

static int super_wsa_ensure(void) {
  if (g_wsa_ready) return 0;
  WSADATA wsa;
  int rc = WSAStartup(MAKEWORD(2, 2), &wsa);
  if (rc != 0) return -1;
  g_wsa_ready = 1;
  return 0;
}

static SuperVal super_sys_err_wsa(const char *op, const char *detail) {
  char buf[512];
  int e = WSAGetLastError();
  char msg[256];
  DWORD n = FormatMessageA(
      FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, NULL, (DWORD)e,
      MAKELANGID(LANG_NEUTRAL, SUBLANG_DEFAULT), msg, (DWORD)sizeof msg, NULL);
  if (!n) {
    snprintf(msg, sizeof msg, "WSA error %d", e);
  } else {
    /* Trim trailing CR/LF from FormatMessage. */
    while (n > 0 && (msg[n - 1] == '\r' || msg[n - 1] == '\n' || msg[n - 1] == ' ')) {
      msg[--n] = 0;
    }
  }
  if (detail && detail[0]) {
    snprintf(buf, sizeof buf, "%s %s: %s", op ? op : "syscall", detail, msg);
  } else {
    snprintf(buf, sizeof buf, "%s: %s", op ? op : "syscall", msg);
  }
  return super_err(super_strdup(buf));
}

/* Closing a socket clears the error. */
static SuperVal super_sys_err_wsa_close(SOCKET fd, const char *op, const char *detail) {
  int e = WSAGetLastError();
  closesocket(fd);
  WSASetLastError(e);
  return super_sys_err_wsa(op, detail);
}

static int super_set_nonblock_w(SOCKET fd, int on) {
  u_long mode = on ? 1u : 0u;
  return ioctlsocket(fd, FIONBIO, &mode) == 0 ? 0 : -1;
}

static int super_parse_addr_w(const char *addr, struct sockaddr_storage *ss, int *len) {
  char host[256];
  const char *colon = strrchr(addr, ':');
  if (!colon || colon == addr) return -1;
  size_t hl = (size_t)(colon - addr);
  if (hl >= sizeof host) return -1;
  memcpy(host, addr, hl);
  host[hl] = 0;
  int port = atoi(colon + 1);
  if (port < 0 || port > 65535) return -1;
  memset(ss, 0, sizeof *ss);
  if (strcmp(host, "localhost") == 0) {
    struct sockaddr_in *in = (struct sockaddr_in *)ss;
    in->sin_family = AF_INET;
    in->sin_port = htons((u_short)port);
    in->sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    *len = (int)sizeof *in;
    return 0;
  }
  struct addrinfo hints, *res = NULL;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = AF_UNSPEC;
  hints.ai_socktype = SOCK_STREAM;
  char portbuf[16];
  snprintf(portbuf, sizeof portbuf, "%d", port);
  if (getaddrinfo(host, portbuf, &hints, &res) != 0 || !res) return -1;
  memcpy(ss, res->ai_addr, res->ai_addrlen);
  *len = (int)res->ai_addrlen;
  freeaddrinfo(res);
  return 0;
}

static SuperVal super_fmt_sockaddr_w(const struct sockaddr *sa, socklen_t len) {
  char host[NI_MAXHOST], serv[NI_MAXSERV], out[NI_MAXHOST + NI_MAXSERV + 2];
  if (getnameinfo(sa, len, host, sizeof host, serv, sizeof serv,
                  NI_NUMERICHOST | NI_NUMERICSERV) != 0) {
    return super_err(SUP_LIT("addr"));
  }
  snprintf(out, sizeof out, "%s:%s", host, serv);
  return super_str(super_strdup(out));
}

static SOCKET super_as_sock(SuperVal v) {
  return (SOCKET)(uintptr_t)super_as_i(v);
}

static SuperVal super_host_net(const char *hn, SuperVal *args, int nargs) {
  /* Which host functions exist beyond this prelude: none. */
  if (strcmp(hn, "sys_has") == 0) return super_bool(0);
  if (strcmp(hn, "sys_req_enter") == 0) return super_int((int64_t)sup_req_enter());
  if (strcmp(hn, "sys_req_leave") == 0) {
    size_t mark = nargs ? (size_t)super_as_i(args[0]) : SUP_REQ_NESTED;
    sup_req_leave(mark);
    if (mark != SUP_REQ_NESTED) {
      sup_req.arena_bytes = 0;
    }
    return super_bool(1);
  }
  if (strcmp(hn, "sys_req_keep_str") == 0) {
    return super_str(nargs && args[0].tag == SUPER_TAG_STR ? sup_req_keep_str(args[0].as.s) : SUP_LIT(""));
  }
  if (strcmp(hn, "sys_req_promote") == 0) {
    if (!nargs) return SUPER_NULL;
    return super_req_promote(args[0]);
  }
  if (strcmp(hn, "sys_req_stats") == 0) {
    SuperObj *o = super_obj_alloc_durable(3, 1, NULL);
    super_obj_put(o, SUP_LIT("arena_bytes"), super_int((int64_t)sup_req.arena_bytes));
    super_obj_put(o, SUP_LIT("promoted_objs"), super_int((int64_t)sup_req.promoted_objs));
    super_obj_put(o, SUP_LIT("stay_objs"), super_int((int64_t)sup_req.stay_objs));
    return super_obj_val(o);
  }
  if (strcmp(hn, "sys_conn_enter") == 0) return super_int((int64_t)sup_conn_enter());
  if (strcmp(hn, "sys_conn_leave") == 0) {
    size_t mark = nargs ? (size_t)super_as_i(args[0]) : 0;
    return super_int(sup_conn_leave(mark));
  }
  if (strcmp(hn, "sys_conn_stats") == 0) {
    SuperObj *o = super_obj_alloc_durable(4, 1, NULL);
    super_obj_put(o, SUP_LIT("arena_bytes"), super_int((int64_t)sup_conn.arena_bytes));
    super_obj_put(o, SUP_LIT("reclaimed_bytes"), super_int((int64_t)sup_conn.reclaimed_bytes));
    super_obj_put(o, SUP_LIT("enter_count"), super_int((int64_t)sup_conn.enter_count));
    super_obj_put(o, SUP_LIT("leave_count"), super_int((int64_t)sup_conn.leave_count));
    return super_obj_val(o);
  }
  if (strcmp(hn, "sys_wants_color") == 0) return super_bool(0);
  if (strcmp(hn, "sys_isatty_fd") == 0) {
    int fd = nargs > 0 ? (int)super_as_i(args[0]) : 2;
    return super_bool(_isatty(fd));
  }

  if (super_wsa_ensure() != 0) return super_err(SUP_LIT("WSAStartup failed"));

  if (strcmp(hn, "sys_tcp_listen") == 0) {
    const char *addr = (nargs && args[0].tag == SUPER_TAG_STR && args[0].as.s) ? args[0].as.s : "";
    struct sockaddr_storage ss; int sl = 0;
    if (super_parse_addr_w(addr, &ss, &sl) != 0) {
      return super_err(super_strdup(
          (addr && addr[0]) ? "bad address (want host:port)" : "bad address (empty)"));
    }
    SOCKET fd = socket(ss.ss_family, SOCK_STREAM, IPPROTO_TCP);
    if (fd == INVALID_SOCKET) return super_sys_err_wsa("socket", addr);
    /* What SO_REUSEADDR means elsewhere is the default here; here it would share the address. */
    BOOL on = TRUE;
    setsockopt(fd, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (const char *)&on, sizeof on);
    if (bind(fd, (struct sockaddr *)&ss, sl) != 0) {
      return super_sys_err_wsa_close(fd, "bind", addr);
    }
    if (listen(fd, 128) != 0) {
      return super_sys_err_wsa_close(fd, "listen", addr);
    }
    return super_int((int64_t)(uintptr_t)fd);
  }
  if (strcmp(hn, "sys_tcp_accept") == 0) {
    SOCKET lfd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    SOCKET cfd = accept(lfd, NULL, NULL);
    if (cfd == INVALID_SOCKET) {
      int e = WSAGetLastError();
      if (e == WSAEWOULDBLOCK) return super_err(SUP_LIT("accept: would block"));
      return super_sys_err_wsa("accept", NULL);
    }
    return super_int((int64_t)(uintptr_t)cfd);
  }
  if (strcmp(hn, "sys_tcp_connect") == 0) {
    const char *addr = (nargs && args[0].tag == SUPER_TAG_STR && args[0].as.s) ? args[0].as.s : "";
    struct sockaddr_storage ss; int sl = 0;
    if (super_parse_addr_w(addr, &ss, &sl) != 0) {
      return super_err(super_strdup(
          (addr && addr[0]) ? "bad address (want host:port)" : "bad address (empty)"));
    }
    SOCKET fd = socket(ss.ss_family, SOCK_STREAM, IPPROTO_TCP);
    if (fd == INVALID_SOCKET) return super_sys_err_wsa("socket", addr);
    if (connect(fd, (struct sockaddr *)&ss, sl) != 0) {
      return super_sys_err_wsa_close(fd, "connect", addr);
    }
    return super_int((int64_t)(uintptr_t)fd);
  }
  if (strcmp(hn, "sys_tcp_read") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    int64_t n = nargs > 1 ? super_as_i(args[1]) : 4096;
    if (n < 1) n = 1;
    if (n > (1 << 20)) n = 1 << 20;
    char *buf = (char *)malloc((size_t)n);
    if (!buf) sup_oom();
    int got = recv(fd, buf, (int)n, 0);
    SuperVal out = got < 0 ? super_sys_err_wsa("read", NULL) : super_bytes((const uint8_t *)buf, got);
    free(buf);
    return out;
  }
  if (strcmp(hn, "sys_tcp_write") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    size_t n;
    const uint8_t *s = super_payload(nargs > 1 ? args[1] : SUPER_NULL, &n);
    int w = send(fd, (const char *)s, (int)n, 0);
    if (w < 0) return super_sys_err_wsa("write", NULL);
    return super_int((int64_t)w);
  }
  if (strcmp(hn, "sys_tcp_shutdown") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    int how = nargs > 1 ? (int)super_as_i(args[1]) : 2;
    int h = how == 0 ? SD_RECEIVE : how == 1 ? SD_SEND : SD_BOTH;
    if (shutdown(fd, h) != 0) return super_sys_err_wsa("shutdown", NULL);
    return super_bool(1);
  }
  if (strcmp(hn, "sys_fd_close") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    return super_bool(fd != INVALID_SOCKET && closesocket(fd) == 0);
  }
  if (strcmp(hn, "sys_socket_set_nonblock") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    int on = nargs > 1 ? (args[1].tag == SUPER_TAG_BOOL ? args[1].as.b : (int)super_as_i(args[1])) : 1;
    if (super_set_nonblock_w(fd, on) != 0) return super_sys_err_wsa("set_nonblock", NULL);
    return super_bool(1);
  }
  if (strcmp(hn, "sys_socket_set_timeout") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    int64_t rms = nargs > 1 ? super_as_i(args[1]) : 0;
    int64_t wms = nargs > 2 ? super_as_i(args[2]) : 0;
    DWORD tv;
    if (rms > 0) {
      tv = (DWORD)rms;
      setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, (const char *)&tv, sizeof tv);
    }
    if (wms > 0) {
      tv = (DWORD)wms;
      setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, (const char *)&tv, sizeof tv);
    }
    return super_bool(1);
  }
  if (strcmp(hn, "sys_fd_local_addr") == 0 || strcmp(hn, "sys_fd_peer_addr") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    struct sockaddr_storage ss; int sl = (int)sizeof ss;
    int rc = strcmp(hn, "sys_fd_local_addr") == 0
                 ? getsockname(fd, (struct sockaddr *)&ss, &sl)
                 : getpeername(fd, (struct sockaddr *)&ss, &sl);
    if (rc != 0) return super_sys_err_wsa(
        strcmp(hn, "sys_fd_local_addr") == 0 ? "local_addr" : "peer_addr", NULL);
    return super_fmt_sockaddr_w((struct sockaddr *)&ss, (socklen_t)sl);
  }
  if (strcmp(hn, "sys_net_poll2") == 0) {
    SOCKET a = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    SOCKET b = nargs > 1 ? super_as_sock(args[1]) : INVALID_SOCKET;
    int ms = nargs > 2 ? (int)super_as_i(args[2]) : -1;
    WSAPOLLFD p[2];
    memset(p, 0, sizeof p);
    p[0].fd = a; p[0].events = POLLIN;
    p[1].fd = b; p[1].events = POLLIN;
    int rc = WSAPoll(p, 2, ms);
    if (rc < 0) return super_sys_err_wsa("poll", NULL);
    int64_t bits = 0;
    if (p[0].revents & (POLLIN | POLLERR | POLLHUP)) bits |= 1;
    if (p[1].revents & (POLLIN | POLLERR | POLLHUP)) bits |= 2;
    return super_int(bits);
  }
  if (strcmp(hn, "sys_udp_bind") == 0) {
    const char *addr = (nargs && args[0].tag == SUPER_TAG_STR && args[0].as.s) ? args[0].as.s : "";
    struct sockaddr_storage ss; int sl = 0;
    if (super_parse_addr_w(addr, &ss, &sl) != 0) return super_err(SUP_LIT("bad address"));
    SOCKET fd = socket(ss.ss_family, SOCK_DGRAM, IPPROTO_UDP);
    if (fd == INVALID_SOCKET) return super_sys_err_wsa("udp_socket", addr);
    /* What SO_REUSEADDR means elsewhere is the default here; here it would share the address. */
    BOOL on = TRUE;
    setsockopt(fd, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (const char *)&on, sizeof on);
    if (bind(fd, (struct sockaddr *)&ss, sl) != 0) {
      return super_sys_err_wsa_close(fd, "udp_bind", addr);
    }
    return super_int((int64_t)(uintptr_t)fd);
  }
  if (strcmp(hn, "sys_udp_send_to") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    size_t n;
    const uint8_t *s = super_payload(nargs > 1 ? args[1] : SUPER_NULL, &n);
    const char *addr = (nargs > 2 && args[2].tag == SUPER_TAG_STR && args[2].as.s) ? args[2].as.s : "";
    struct sockaddr_storage ss; int sl = 0;
    if (super_parse_addr_w(addr, &ss, &sl) != 0) return super_err(SUP_LIT("bad address"));
    int w = sendto(fd, (const char *)s, (int)n, 0, (struct sockaddr *)&ss, sl);
    if (w < 0) return super_sys_err_wsa("udp_send", addr);
    return super_int((int64_t)w);
  }
  if (strcmp(hn, "sys_udp_recv_from") == 0) {
    SOCKET fd = nargs ? super_as_sock(args[0]) : INVALID_SOCKET;
    int64_t n = nargs > 1 ? super_as_i(args[1]) : 4096;
    if (n < 1) n = 1;
    if (n > (1 << 20)) n = 1 << 20;
    /* A datagram larger than the buffer is an error here; it is cut below instead. */
    int room = n < (1 << 16) ? 1 << 16 : (int)n;
    char *buf = (char *)malloc((size_t)room);
    if (!buf) sup_oom();
    struct sockaddr_storage ss; int sl = (int)sizeof ss;
    int got = recvfrom(fd, buf, room, 0, (struct sockaddr *)&ss, &sl);
    if (got > n) got = (int)n;
    if (got < 0) {
      free(buf);
      return super_sys_err_wsa("udp_recv", NULL);
    }
    SuperObj *o = super_obj_alloc(2, 0, NULL);
    super_obj_put(o, SUP_LIT("data"), super_bytes((const uint8_t *)buf, got));
    free(buf);
    super_obj_put(o, SUP_LIT("addr"), super_fmt_sockaddr_w((struct sockaddr *)&ss, (socklen_t)sl));
    return super_obj_val(o);
  }
  return SUPER_UNHANDLED;
}
#else
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <arpa/inet.h>
#if defined(__linux__)
#include <sys/epoll.h>
#endif

static int g_sig_r = -1, g_sig_w = -1;
/* Lock-free atomic, not `volatile sig_atomic_t`: GCC 15 drops buffer stores in
   other branches of `super_host_net` when it reads a volatile here (GCC 14 and 16 do not). */
static _Atomic int g_sig_last = 0;

/* "bind 127.0.0.1:8080: Address already in use (os error 98)"; without an address only the reason. */
static SuperVal super_sys_err(const char *op, const char *detail) {
  const char *why = super_os_error(errno);
  if (!detail || !detail[0]) return super_err(why);
  size_t n = strlen(op) + strlen(detail) + strlen(why) + 4;
  char *o = (char *)sup_new(n);
  snprintf(o, n, "%s %s: %s", op, detail, why);
  sup_drop(why);
  return super_err(o);
}

/* Closing the file may change `errno`. */
static SuperVal super_sys_err_close(int fd, const char *op, const char *detail) {
  int e = errno;
  close(fd);
  errno = e;
  return super_sys_err(op, detail);
}

static void super_sig_handler(int signo) {
  g_sig_last = signo;
  if (g_sig_w >= 0) {
    unsigned char b = (unsigned char)signo;
    if (write(g_sig_w, &b, 1) < 0) { /* the pipe is full: the signal is known already */ }
  }
}

static int super_set_nonblock(int fd, int on) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl < 0) return -1;
  if (on) fl |= O_NONBLOCK;
  else fl &= ~O_NONBLOCK;
  return fcntl(fd, F_SETFL, fl);
}

static int super_parse_addr(const char *addr, struct sockaddr_storage *ss, socklen_t *len) {
  char host[256];
  const char *colon = strrchr(addr, ':');
  if (!colon || colon == addr) return -1;
  size_t hl = (size_t)(colon - addr);
  if (hl >= sizeof host) return -1;
  memcpy(host, addr, hl);
  host[hl] = 0;
  int port = atoi(colon + 1);
  /* Port 0 is valid: ephemeral bind (getsockname reports the assigned port). */
  if (port < 0 || port > 65535) return -1;
  memset(ss, 0, sizeof *ss);
  if (strcmp(host, "localhost") == 0) {
    struct sockaddr_in *in = (struct sockaddr_in *)ss;
    in->sin_family = AF_INET;
    in->sin_port = htons((uint16_t)port);
    in->sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    *len = sizeof *in;
    return 0;
  }
  struct addrinfo hints, *res = NULL;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = AF_UNSPEC;
  hints.ai_socktype = SOCK_STREAM;
  char portbuf[16];
  snprintf(portbuf, sizeof portbuf, "%d", port);
  if (getaddrinfo(host, portbuf, &hints, &res) != 0 || !res) return -1;
  memcpy(ss, res->ai_addr, res->ai_addrlen);
  *len = (socklen_t)res->ai_addrlen;
  freeaddrinfo(res);
  return 0;
}

static SuperVal super_fmt_sockaddr(const struct sockaddr *sa, socklen_t len) {
  char host[NI_MAXHOST], serv[NI_MAXSERV], out[NI_MAXHOST + NI_MAXSERV + 2];
  if (getnameinfo(sa, len, host, sizeof host, serv, sizeof serv,
                  NI_NUMERICHOST | NI_NUMERICSERV) != 0) {
    return super_err(SUP_LIT("addr"));
  }
  snprintf(out, sizeof out, "%s:%s", host, serv);
  return super_str(super_strdup(out));
}

static int super_wants_color(void) {
  const char *fc = getenv("FORCE_COLOR");
  if (fc && fc[0] && strcmp(fc, "0") != 0) return 1;
  if (getenv("NO_COLOR")) return 0;
  return isatty(STDERR_FILENO);
}

static SuperVal super_host_net(const char *hn, SuperVal *args, int nargs) {
  /* Which host functions exist beyond this prelude: none. */
  if (strcmp(hn, "sys_has") == 0) return super_bool(0);
  if (strcmp(hn, "sys_req_enter") == 0) return super_int((int64_t)sup_req_enter());
  if (strcmp(hn, "sys_req_leave") == 0) {
    size_t mark = nargs ? (size_t)super_as_i(args[0]) : SUP_REQ_NESTED;
    sup_req_leave(mark);
    if (mark != SUP_REQ_NESTED) {
      /* Per-request diagnostics reset after rewind (alloc_probe / soak). */
      sup_req.arena_bytes = 0;
      /* promoted_objs / stay_objs accumulate across leave for the process probe;
         leave only clears the bump. Counters are zeroed on the next top-level enter
         when cur returns to the same mark baseline — see escape_region docs. */
    }
    return super_bool(1);
  }
  if (strcmp(hn, "sys_req_keep_str") == 0) {
    return super_str(nargs && args[0].tag == SUPER_TAG_STR ? sup_req_keep_str(args[0].as.s) : SUP_LIT(""));
  }
  if (strcmp(hn, "sys_req_promote") == 0) {
    if (!nargs) return SUPER_NULL;
    return super_req_promote(args[0]);
  }
  if (strcmp(hn, "sys_req_stats") == 0) {
    SuperObj *o = super_obj_alloc_durable(3, 1, NULL);
    super_obj_put(o, SUP_LIT("arena_bytes"), super_int((int64_t)sup_req.arena_bytes));
    super_obj_put(o, SUP_LIT("promoted_objs"), super_int((int64_t)sup_req.promoted_objs));
    super_obj_put(o, SUP_LIT("stay_objs"), super_int((int64_t)sup_req.stay_objs));
    return super_obj_val(o);
  }
  if (strcmp(hn, "sys_conn_enter") == 0) return super_int((int64_t)sup_conn_enter());
  if (strcmp(hn, "sys_conn_leave") == 0) {
    size_t mark = nargs ? (size_t)super_as_i(args[0]) : 0;
    return super_int(sup_conn_leave(mark));
  }
  if (strcmp(hn, "sys_conn_stats") == 0) {
    SuperObj *o = super_obj_alloc_durable(4, 1, NULL);
    super_obj_put(o, SUP_LIT("arena_bytes"), super_int((int64_t)sup_conn.arena_bytes));
    super_obj_put(o, SUP_LIT("reclaimed_bytes"), super_int((int64_t)sup_conn.reclaimed_bytes));
    super_obj_put(o, SUP_LIT("enter_count"), super_int((int64_t)sup_conn.enter_count));
    super_obj_put(o, SUP_LIT("leave_count"), super_int((int64_t)sup_conn.leave_count));
    return super_obj_val(o);
  }
  if (strcmp(hn, "sys_wants_color") == 0) return super_bool(super_wants_color());
  if (strcmp(hn, "sys_isatty_fd") == 0) {
    int fd = nargs > 0 ? (int)super_as_i(args[0]) : STDERR_FILENO;
    return super_bool(isatty(fd));
  }
  if (strcmp(hn, "sys_signal_arm") == 0) {
    if (g_sig_r >= 0) { close(g_sig_r); close(g_sig_w); g_sig_r = g_sig_w = -1; }
    int fds[2];
    if (pipe(fds) != 0) return super_err(SUP_LIT("pipe"));
    g_sig_r = fds[0]; g_sig_w = fds[1];
    super_set_nonblock(g_sig_r, 1);
    super_set_nonblock(g_sig_w, 1);
    g_sig_last = 0;
    int count = 0;
    if (nargs > 0 && args[0].tag == SUPER_TAG_ARR && args[0].as.arr) {
      SuperArr *a = args[0].as.arr;
      for (size_t i = 0; i < a->len; i++) {
        int64_t s = 0;
        if (a->kind == 2 && a->i64s) s = a->i64s[i];
        else if (a->kind == 0 && a->items) s = super_as_i(a->items[i]);
        if (s > 0) {
          signal((int)s, super_sig_handler);
          count++;
        }
      }
    }
    if (count == 0) {
      signal(SIGINT, super_sig_handler);
      signal(SIGTERM, super_sig_handler);
    }
    return super_int(g_sig_r);
  }
  if (strcmp(hn, "sys_signal_fd") == 0) return super_int(g_sig_r);
  if (strcmp(hn, "sys_signal_signaled") == 0) return super_bool(g_sig_last != 0);
  if (strcmp(hn, "sys_signal_close") == 0) {
    if (g_sig_r < 0) return super_bool(0);
    close(g_sig_r); close(g_sig_w);
    g_sig_r = g_sig_w = -1;
    g_sig_last = 0;
    return super_bool(1);
  }
  if (strcmp(hn, "sys_signal_inject") == 0) {
    int s = nargs ? (int)super_as_i(args[0]) : SIGTERM;
    if (g_sig_w < 0) return super_err(SUP_LIT("signal not armed"));
    g_sig_last = s;
    unsigned char b = (unsigned char)s;
    if (write(g_sig_w, &b, 1) < 0) return super_err(SUP_LIT("inject"));
    return super_bool(1);
  }
  if (strcmp(hn, "sys_signal_recv") == 0) {
    if (g_sig_r < 0) return super_err(SUP_LIT("signal not armed"));
    super_set_nonblock(g_sig_r, 0);
    unsigned char b = 0;
    ssize_t n = read(g_sig_r, &b, 1);
    super_set_nonblock(g_sig_r, 1);
    if (n <= 0) return super_err(SUP_LIT("signal pipe"));
    int last = g_sig_last;
    int s = last ? last : (int)b;
    return super_int(s);
  }
  if (strcmp(hn, "sys_tcp_listen") == 0) {
    const char *addr = (nargs && args[0].tag == SUPER_TAG_STR && args[0].as.s) ? args[0].as.s : "";
    struct sockaddr_storage ss; socklen_t sl = 0;
    if (super_parse_addr(addr, &ss, &sl) != 0) {
      return super_err(super_strdup(
          (addr && addr[0]) ? "bad address (want host:port)" : "bad address (empty)"));
    }
    int fd = socket(ss.ss_family, SOCK_STREAM, 0);
    if (fd < 0) return super_sys_err("socket", addr);
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
    if (bind(fd, (struct sockaddr *)&ss, sl) != 0) {
      return super_sys_err_close(fd, "bind", addr);
    }
    if (listen(fd, 128) != 0) {
      return super_sys_err_close(fd, "listen", addr);
    }
    return super_int(fd);
  }
  if (strcmp(hn, "sys_tcp_accept") == 0) {
    int lfd = nargs ? (int)super_as_i(args[0]) : -1;
    int cfd = accept(lfd, NULL, NULL);
    if (cfd < 0) {
      return super_sys_err("accept", NULL);
    }
    return super_int(cfd);
  }
  if (strcmp(hn, "sys_tcp_connect") == 0) {
    const char *addr = (nargs && args[0].tag == SUPER_TAG_STR && args[0].as.s) ? args[0].as.s : "";
    struct sockaddr_storage ss; socklen_t sl = 0;
    if (super_parse_addr(addr, &ss, &sl) != 0) {
      return super_err(super_strdup(
          (addr && addr[0]) ? "bad address (want host:port)" : "bad address (empty)"));
    }
    int fd = socket(ss.ss_family, SOCK_STREAM, 0);
    if (fd < 0) return super_sys_err("socket", addr);
    if (connect(fd, (struct sockaddr *)&ss, sl) != 0) {
      return super_sys_err_close(fd, "connect", addr);
    }
    return super_int(fd);
  }
  if (strcmp(hn, "sys_tcp_read") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    int64_t n = nargs > 1 ? super_as_i(args[1]) : 4096;
    if (n < 1) n = 1;
    if (n > (1 << 20)) n = 1 << 20;
    uint8_t few[1 << 16], *buf = n <= (int64_t)sizeof few ? few : (uint8_t *)malloc((size_t)n);
    if (!buf) sup_oom();
    ssize_t got = read(fd, buf, (size_t)n);
    SuperVal out = got < 0 ? super_sys_err("read", NULL) : super_bytes(buf, got);
    if (buf != few) free(buf);
    return out;
  }
  if (strcmp(hn, "sys_tcp_write") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    size_t n;
    const uint8_t *s = super_payload(nargs > 1 ? args[1] : SUPER_NULL, &n);
    ssize_t w = write(fd, s, n);
    if (w < 0) return super_sys_err("write", NULL);
    return super_int((int64_t)w);
  }
  if (strcmp(hn, "sys_tcp_shutdown") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    int how = nargs > 1 ? (int)super_as_i(args[1]) : 2;
    int h = how == 0 ? SHUT_RD : how == 1 ? SHUT_WR : SHUT_RDWR;
    if (shutdown(fd, h) != 0) return super_sys_err("shutdown", NULL);
    return super_bool(1);
  }
  if (strcmp(hn, "sys_fd_close") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    return super_bool(fd >= 0 && close(fd) == 0);
  }
  if (strcmp(hn, "sys_socket_set_nonblock") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    int on = nargs > 1 ? (args[1].tag == SUPER_TAG_BOOL ? args[1].as.b : (int)super_as_i(args[1])) : 1;
    if (super_set_nonblock(fd, on) != 0) return super_sys_err("set_nonblock", NULL);
    return super_bool(1);
  }
  if (strcmp(hn, "sys_socket_set_timeout") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    int64_t rms = nargs > 1 ? super_as_i(args[1]) : 0;
    int64_t wms = nargs > 2 ? super_as_i(args[2]) : 0;
    /* Zero or less clears the deadline. */
    struct timeval rd = {.tv_sec = (time_t)(rms > 0 ? rms / 1000 : 0), .tv_usec = (suseconds_t)(rms > 0 ? rms % 1000 * 1000 : 0)};
    struct timeval wr = {.tv_sec = (time_t)(wms > 0 ? wms / 1000 : 0), .tv_usec = (suseconds_t)(wms > 0 ? wms % 1000 * 1000 : 0)};
    if (setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &rd, sizeof rd) != 0 ||
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &wr, sizeof wr) != 0)
      return errno == EBADF || errno == ENOTSOCK ? super_err(SUP_LIT("bad socket fd")) : super_err(super_os_error(errno));
    return super_bool(1);
  }
  if (strcmp(hn, "sys_fd_local_addr") == 0 || strcmp(hn, "sys_fd_peer_addr") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    struct sockaddr_storage ss; socklen_t sl = sizeof ss;
    int rc = strcmp(hn, "sys_fd_local_addr") == 0
                 ? getsockname(fd, (struct sockaddr *)&ss, &sl)
                 : getpeername(fd, (struct sockaddr *)&ss, &sl);
    if (rc != 0) return super_sys_err(
        strcmp(hn, "sys_fd_local_addr") == 0 ? "local_addr" : "peer_addr", NULL);
    return super_fmt_sockaddr((struct sockaddr *)&ss, sl);
  }
  if (strcmp(hn, "sys_net_poll2") == 0) {
    int a = nargs ? (int)super_as_i(args[0]) : -1;
    int b = nargs > 1 ? (int)super_as_i(args[1]) : -1;
    int ms = nargs > 2 ? (int)super_as_i(args[2]) : -1;
    struct pollfd p[2] = {
      { .fd = a, .events = POLLIN, .revents = 0 },
      { .fd = b, .events = POLLIN, .revents = 0 },
    };
    int rc = poll(p, 2, ms);
    if (rc < 0) return super_sys_err("poll", NULL);
    int64_t bits = 0;
    if (p[0].revents & (POLLIN | POLLERR | POLLHUP)) bits |= 1;
    if (p[1].revents & (POLLIN | POLLERR | POLLHUP)) bits |= 2;
    return super_int(bits);
  }
  if (strcmp(hn, "sys_epoll_create") == 0) {
#if defined(__linux__)
    int fd = epoll_create1(EPOLL_CLOEXEC);
    if (fd < 0) return super_err(SUP_LIT("epoll"));
    return super_int(fd);
#else
    return super_err(SUP_LIT("epoll unsupported"));
#endif
  }
  if (strcmp(hn, "sys_epoll_close") == 0) {
    int fd = nargs ? (int)super_as_i(args[0]) : -1;
    return super_bool(fd >= 0 && close(fd) == 0);
  }
  if (strcmp(hn, "sys_epoll_ctl") == 0) {
#if defined(__linux__)
    int ep = nargs ? (int)super_as_i(args[0]) : -1;
    int op = nargs > 1 ? (int)super_as_i(args[1]) : 0;
    int sock = nargs > 2 ? (int)super_as_i(args[2]) : -1;
    uint32_t events = nargs > 3 ? (uint32_t)super_as_i(args[3]) : 0;
    uint64_t token = nargs > 4 ? (uint64_t)super_as_i(args[4]) : 0;
    struct epoll_event ev;
    memset(&ev, 0, sizeof ev);
    ev.events = events;
    ev.data.u64 = token;
    if (epoll_ctl(ep, op, sock, op == EPOLL_CTL_DEL ? NULL : &ev) != 0)
      return super_err(SUP_LIT("epoll_ctl"));
    return super_bool(1);
#else
    return super_err(SUP_LIT("epoll unsupported"));
#endif
  }
  if (strcmp(hn, "sys_epoll_wait") == 0) {
#if defined(__linux__)
    int ep = nargs ? (int)super_as_i(args[0]) : -1;
    int max = nargs > 1 ? (int)super_as_i(args[1]) : 16;
    int ms = nargs > 2 ? (int)super_as_i(args[2]) : -1;
    if (max < 1) max = 1;
    if (max > 4096) max = 4096;
    struct epoll_event *evs = (struct epoll_event *)calloc((size_t)max, sizeof *evs);
    if (!evs) return super_err(SUP_LIT("oom"));
    int n = epoll_wait(ep, evs, max, ms);
    if (n < 0) { free(evs); return super_err(SUP_LIT("epoll_wait")); }
    SuperArr *a = super_arr_alloc((size_t)n);
    for (int i = 0; i < n; i++) {
      SuperObj *o = super_obj_alloc(2, 0, NULL);
      super_obj_put(o, SUP_LIT("token"), super_int((int64_t)evs[i].data.u64));
      super_obj_put(o, SUP_LIT("events"), super_int((int64_t)evs[i].events));
      super_arr_push(a, super_obj_val(o));
    }
    free(evs);
    return super_arr(a);
#else
    return super_err(SUP_LIT("epoll unsupported"));
#endif
  }
  return SUPER_UNHANDLED;
}
#endif /* wasm / Windows / POSIX */

"###;
