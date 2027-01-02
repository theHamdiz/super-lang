/* Host calls served by the runtime library (crates/super-rt/src/bridge.rs, which describes the
   encoding). Used only in programs linked with it. */
void super_rt_start(int argc, char **argv);
void super_rt_failed(void);
const uint8_t *super_rt_call(const char *name, const uint8_t *args, size_t len, int nargs, size_t *out_len);

enum {
  SUP_W_NULL, SUP_W_FALSE, SUP_W_TRUE, SUP_W_INT, SUP_W_FLOAT, SUP_W_STR, SUP_W_BYTES, SUP_W_ARR,
  SUP_W_F64S, SUP_W_I64S, SUP_W_MAP, SUP_W_STRUCT, SUP_W_SUM, SUP_W_RANGE, SUP_W_DUR, SUP_W_ERR
};

/* Lives as long as the thread, so its storage never comes from a request arena. */
typedef struct { uint8_t *data; size_t n, cap; } SupWireOut;
static void sup_w_raw(SupWireOut *b, const void *bytes, size_t n) {
  if (b->cap - b->n < n) {
    size_t cap = b->cap ? b->cap : 256;
    while (cap - b->n < n) cap *= 2;
    uint8_t *data = (uint8_t *)realloc(b->data, cap);
    if (!data) sup_oom();
    b->data = data;
    b->cap = cap;
  }
  if (n) memcpy(b->data + b->n, bytes, n);
  b->n += n;
}
static void sup_w_u8(SupWireOut *b, uint8_t v) { sup_w_raw(b, &v, 1); }
static void sup_w_u64(SupWireOut *b, uint64_t v) { sup_w_raw(b, &v, sizeof v); }
static void sup_w_text(SupWireOut *b, const char *s) {
  size_t n = s ? strlen(s) : 0;
  sup_w_u64(b, n);
  sup_w_raw(b, s, n);
}
static void sup_w_val(SupWireOut *b, SuperVal v, const char *host, int depth) {
  if (depth > 200) sup_panicf("", "a value passed to `%s` is nested too deeply", host);
  switch (v.tag) {
    case SUPER_TAG_NULL: sup_w_u8(b, SUP_W_NULL); return;
    case SUPER_TAG_BOOL: sup_w_u8(b, v.as.b ? SUP_W_TRUE : SUP_W_FALSE); return;
    case SUPER_TAG_INT: sup_w_u8(b, SUP_W_INT); sup_w_u64(b, (uint64_t)v.as.i); return;
    case SUPER_TAG_DUR: sup_w_u8(b, SUP_W_DUR); sup_w_u64(b, (uint64_t)v.as.i); return;
    case SUPER_TAG_FLOAT: sup_w_u8(b, SUP_W_FLOAT); sup_w_raw(b, &v.as.f, sizeof v.as.f); return;
    case SUPER_TAG_STR: sup_w_u8(b, SUP_W_STR); sup_w_text(b, v.as.s); return;
    case SUPER_TAG_ERR: sup_w_u8(b, SUP_W_ERR); sup_w_text(b, v.as.s); return;
    case SUPER_TAG_RANGE:
      sup_w_u8(b, SUP_W_RANGE);
      sup_w_u64(b, (uint64_t)v.as.range->start);
      sup_w_u64(b, (uint64_t)v.as.range->end);
      return;
    case SUPER_TAG_ARR:
    case SUPER_TAG_BYTES: {
      const SuperArr *a = v.as.arr;
      static const uint8_t kinds[] = { SUP_W_ARR, SUP_W_F64S, SUP_W_I64S, SUP_W_BYTES };
      sup_w_u8(b, kinds[a->kind]);
      sup_w_u64(b, a->len);
      if (a->kind == 0) for (size_t i = 0; i < a->len; ++i) sup_w_val(b, a->items[i], host, depth + 1);
      else sup_w_raw(b, super_arr_data(a), a->len * super_arr_width(a->kind));
      return;
    }
    case SUPER_TAG_OBJ: {
      const SuperObj *o = v.as.obj;
      bool sum = o->is_map == SUPER_IS_SUM;
      bool named = o->is_map == SUPER_IS_STRUCT && o->name;
      sup_w_u8(b, sum ? SUP_W_SUM : named ? SUP_W_STRUCT : SUP_W_MAP);
      if (sum || named) sup_w_text(b, o->name);
      if (sum) { sup_w_text(b, o->variant); sup_w_u64(b, o->tag); }
      sup_w_u64(b, o->n);
      for (uint32_t i = 0; i < o->n; ++i) { sup_w_text(b, o->keys[i]); sup_w_val(b, o->vals[i], host, depth + 1); }
      return;
    }
    default: sup_panicf("", "cannot pass a function to `%s`", host);
  }
}

typedef struct { const uint8_t *p; } SupWire;
static uint64_t sup_r_u64(SupWire *r) {
  uint64_t v;
  memcpy(&v, r->p, sizeof v);
  r->p += sizeof v;
  return v;
}
static const char *sup_r_text(SupWire *r) {
  size_t n = (size_t)sup_r_u64(r);
  const char *s = sup_text(r->p, n);
  r->p += n;
  return s;
}
/* Type and case names outlive every request. */
static const char *sup_r_name(SupWire *r) {
  static _Thread_local struct SupName { struct SupName *next; char text[]; } *names;
  size_t n = (size_t)sup_r_u64(r);
  const char *at = (const char *)r->p;
  r->p += n;
  for (struct SupName *k = names; k; k = k->next) if (strlen(k->text) == n && memcmp(k->text, at, n) == 0) return k->text;
  struct SupName *k = (struct SupName *)malloc(sizeof *k + n + 1);
  if (!k) sup_oom();
  memcpy(k->text, at, n);
  k->text[n] = 0;
  k->next = names;
  names = k;
  return k->text;
}
static SuperVal sup_r_val(SupWire *r) {
  uint8_t tag = *r->p++;
  switch (tag) {
    case SUP_W_FALSE: return super_bool(0);
    case SUP_W_TRUE: return super_bool(1);
    case SUP_W_INT: return super_int((int64_t)sup_r_u64(r));
    case SUP_W_DUR: {
      SuperVal v = { .tag = SUPER_TAG_DUR, .as = { .i = (int64_t)sup_r_u64(r) } };
      return v;
    }
    case SUP_W_FLOAT: {
      double f;
      memcpy(&f, r->p, sizeof f);
      r->p += sizeof f;
      return super_float(f);
    }
    case SUP_W_STR: return super_str(sup_r_text(r));
    case SUP_W_ERR: {
      SuperVal v = { .tag = SUPER_TAG_ERR, .as = { .s = sup_r_text(r) } };
      return v;
    }
    case SUP_W_RANGE: {
      int64_t start = (int64_t)sup_r_u64(r);
      return super_range(start, (int64_t)sup_r_u64(r));
    }
    case SUP_W_ARR: {
      size_t n = (size_t)sup_r_u64(r);
      SuperArr *a = super_arr_alloc(n);
      for (size_t i = 0; i < n; ++i) { SuperVal v = sup_r_val(r); a->items[i] = v; a->len = i + 1; }
      return super_arr(a);
    }
    case SUP_W_F64S:
    case SUP_W_I64S:
    case SUP_W_BYTES: {
      size_t n = (size_t)sup_r_u64(r);
      int kind = tag == SUP_W_F64S ? 1 : tag == SUP_W_I64S ? 2 : 3;
      SuperArr *a = super_arr_alloc_kind(kind, n, n);
      size_t size = n * super_arr_width(kind);
      if (size) memcpy(super_arr_data(a), r->p, size);
      a->soft = kind != 3;
      r->p += size;
      return super_arr(a);
    }
    case SUP_W_MAP:
    case SUP_W_STRUCT:
    case SUP_W_SUM: {
      const char *name = tag == SUP_W_MAP ? nullptr : sup_r_name(r);
      const char *variant = tag == SUP_W_SUM ? sup_r_name(r) : nullptr;
      uint32_t of = tag == SUP_W_SUM ? (uint32_t)sup_r_u64(r) : 0;
      uint32_t n = (uint32_t)sup_r_u64(r);
      uint32_t kind = tag == SUP_W_MAP ? SUPER_IS_MAP : tag == SUP_W_SUM ? SUPER_IS_SUM : SUPER_IS_STRUCT;
      SuperObj *o = super_obj_alloc(n ? n : 1u, kind, name);
      o->variant = variant;
      o->tag = of;
      o->n = 0;
      for (uint32_t i = 0; i < n; ++i) {
        const char *key = sup_r_text(r);
        super_obj_put(o, key, sup_r_val(r));
      }
      return super_obj_val(o);
    }
    default: return SUPER_NULL;
  }
}

static SuperVal super_rt_host(const char *name, SuperVal *args, int nargs) {
  static bool started = false;
  if (!started) {
    started = true;
    super_rt_start(super_argc, super_argv);
    sup_last_words = super_rt_failed;
  }
  /* The library writes to the same descriptors, past the buffer of C. */
  fflush(stdout);
  if (ferror(stdout)) _exit(141);
  static _Thread_local SupWireOut wire;
  wire.n = 0;
  sup_w_u8(&wire, 0); /* never a null pointer */
  wire.n = 0;
  for (int i = 0; i < nargs; ++i) sup_w_val(&wire, args[i], name, 0);
  size_t len = 0;
  const uint8_t *reply = super_rt_call(name, wire.data, wire.n, nargs, &len);
  if (wire.cap > (1u << 20)) { free(wire.data); wire = (SupWireOut){ 0 }; }
  if (!reply) sup_panicf("", "no function or method named `%s`", name);
  SupWire r = { .p = reply };
  return sup_r_val(&r);
}
/* Functions the C runtime has too, but whose handles or buffers the library must own. */
static bool sup_rt_owns(const char *name) {
  static const char *const own[] = {
    "sys_stdout_", "sys_stderr_", "sys_stdin_", "sys_stdio_", "sys_write_str", "sys_term_", "sys_tui_",
    "sys_epoll_", "sys_fd_", "sys_has", "sys_isatty_", "sys_net_", "sys_signal_", "sys_socket_",
    "sys_tcp_", "sys_udp_", "sys_wants_color",
  };
  if (strncmp(name, "sys_", 4) != 0) return false;
  for (size_t i = 0; i < sizeof own / sizeof *own; ++i) {
    if (own[i][4] == name[4] && strncmp(name, own[i], strlen(own[i])) == 0) return true;
  }
  return false;
}
