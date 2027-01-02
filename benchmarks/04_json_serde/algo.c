/* 04_json_serde — 10k orders written as one JSON text and parsed again (C has no JSON library) */
#define _GNU_SOURCE
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define N 10000
/* The buffers end with this many zeros, so that 64 bytes can be read from any place in a text. */
#define SLACK 64

static const char *WORDS[8] = {
  "plain text", "say \"hi\"", "C:\\temp\\", "line\nbreak",
  "tab\there", "caf\xc3\xa9 au lait", "a/b & <c>", "\x01mark",
};

/* `note` is the place of the note in the buffer that holds all of them. */
typedef struct { uint32_t id, total, qty, note, note_len; } Order;

static uint32_t lcg(void) {
  static uint64_t rng = 4861952;
  rng = (rng * 1103515245 + 12345) % 2147483648ULL;
  return (uint32_t)rng;
}

static void *must(void *p) {
  if (!p) { fputs("out of memory\n", stderr); exit(1); }
  return p;
}

static const char HEX[] = "0123456789abcdef";
/* The letter after the backslash for a byte, and the byte for such a letter. */
static const char ESCAPE[256] = {
  ['"'] = '"', ['\\'] = '\\', ['\n'] = 'n', ['\t'] = 't', ['\r'] = 'r', ['\b'] = 'b', ['\f'] = 'f',
};
static const char UNESCAPE[256] = {
  ['"'] = '"', ['\\'] = '\\', ['/'] = '/', ['n'] = '\n', ['t'] = '\t', ['r'] = '\r', ['b'] = '\b', ['f'] = '\f',
};

/* How many of 64 bytes come before the first that JSON escapes: a quote, backslash or control. */
static size_t plain_bytes(__m512i bytes) {
  __mmask64 quote = _mm512_cmpeq_epi8_mask(bytes, _mm512_set1_epi8('"'));
  __mmask64 slash = _mm512_cmpeq_epi8_mask(bytes, _mm512_set1_epi8('\\'));
  __mmask64 control = _mm512_cmplt_epu8_mask(bytes, _mm512_set1_epi8(' '));
  return _tzcnt_u64(quote | slash | control);
}

/* ---- writing: every function returns the place after what it wrote ---- */

#define PUT(p, literal) ((char *)memcpy(p, literal, sizeof(literal) - 1) + sizeof(literal) - 1)

static char *put_int(char *p, uint32_t v) {
  char digits[10];
  int first = 10;
  do {
    digits[--first] = (char)('0' + v % 10);
    v /= 10;
  } while (v);
  for (int i = first; i < 10; i++) *p++ = digits[i];
  return p;
}

static char *put_string(char *p, const char *s, size_t n) {
  const char *end = s + n;
  p = PUT(p, "\"");
  for (;;) {
    __m512i bytes = _mm512_loadu_si512(s);
    size_t plain = plain_bytes(bytes);
    _mm512_storeu_si512(p, bytes);
    if (plain >= (size_t)(end - s)) return PUT(p + (end - s), "\"");
    p += plain;
    s += plain;
    if (plain == 64) continue;
    unsigned char c = (unsigned char)*s++;
    *p++ = '\\';
    if (ESCAPE[c]) {
      *p++ = ESCAPE[c];
    } else {
      p = PUT(p, "u00");
      *p++ = HEX[c >> 4];
      *p++ = HEX[c & 15];
    }
  }
}

/* An order takes at most 64 bytes and 6 for each byte of the note; what is not used costs no memory. */
static char *encode(const Order *orders, size_t n, const char *notes, size_t notes_len, size_t *len) {
  char *text = must(calloc(64 * n + 6 * notes_len + 2 * SLACK, 1));
  char *p = PUT(text, "{\"orders\":[");
  for (size_t i = 0; i < n; i++) {
    if (i) p = PUT(p, ",");
    p = put_int(PUT(p, "{\"id\":"), orders[i].id);
    p = put_string(PUT(p, ",\"note\":"), notes + orders[i].note, orders[i].note_len);
    p = put_int(PUT(p, ",\"qty\":"), orders[i].qty);
    p = PUT(put_int(PUT(p, ",\"total\":"), orders[i].total), "}");
  }
  p = PUT(p, "]}");
  *p = 0;
  *len = (size_t)(p - text);
  return text;
}

/* ---- parsing: the zero after the text ends every loop ---- */

/* Strings are decoded where they stand, as they never get longer. */
typedef struct { char *text, *at; } Reader;

static void bad(const char *what) {
  fprintf(stderr, "invalid JSON: %s\n", what);
  exit(1);
}

static void skip_space(Reader *r) {
  while (*r->at == ' ' || *r->at == '\n' || *r->at == '\t' || *r->at == '\r') r->at++;
}

/* Whether `c` comes next; if so, it is read. */
static int next_is(Reader *r, char c) {
  skip_space(r);
  if (*r->at != c) return 0;
  r->at++;
  return 1;
}

static void expect(Reader *r, char c) {
  if (!next_is(r, c)) bad("unexpected character");
}

static uint32_t read_int(Reader *r) {
  skip_space(r);
  uint64_t v = 0;
  if (*r->at < '0' || *r->at > '9') bad("expected a number");
  for (; *r->at >= '0' && *r->at <= '9'; r->at++) {
    v = v * 10 + (uint64_t)(*r->at - '0');
    if (v > UINT32_MAX) bad("number too large");
  }
  return (uint32_t)v;
}

static uint32_t read_hex4(Reader *r) {
  uint32_t v = 0;
  for (int i = 0; i < 4; i++) {
    char c = *r->at++;
    int d = c >= '0' && c <= '9' ? c - '0' : (c | 32) >= 'a' && (c | 32) <= 'f' ? (c | 32) - 'a' + 10 : -1;
    if (d < 0) bad("bad \\u escape");
    v = v << 4 | (uint32_t)d;
  }
  return v;
}

static char *put_utf8(char *p, uint32_t c) {
  static const unsigned char lead[5] = {0, 0, 0xc0, 0xe0, 0xf0};
  int n = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  for (int i = n; i-- > 1; c >>= 6) p[i] = (char)(0x80 | (c & 0x3f));
  p[0] = (char)(lead[n] | c);
  return p + n;
}

static char *read_unicode(Reader *r, char *p) {
  uint32_t v = read_hex4(r);
  if (v >= 0xd800 && v < 0xe000) {
    if (v >= 0xdc00 || r->at[0] != '\\' || r->at[1] != 'u') bad("lone surrogate");
    r->at += 2;
    uint32_t low = read_hex4(r);
    if (low < 0xdc00 || low >= 0xe000) bad("lone surrogate");
    v = 0x10000 + ((v - 0xd800) << 10) + (low - 0xdc00);
  }
  return put_utf8(p, v);
}

/* Reads a string, whose length goes to `len`. */
static char *read_string(Reader *r, uint32_t *len) {
  expect(r, '"');
  char *start = r->at, *p = start;
  for (;;) {
    __m512i bytes = _mm512_loadu_si512(r->at);
    size_t plain = plain_bytes(bytes);
    if (p != r->at) _mm512_mask_storeu_epi8(p, _bzhi_u64(~0ULL, (unsigned)plain), bytes);
    p += plain;
    r->at += plain;
    if (plain == 64) continue;
    char c = *r->at++;
    if (c == '"') break;
    if (c != '\\') bad("string without an end");
    c = *r->at++;
    char byte = UNESCAPE[(unsigned char)c];
    if (byte) *p++ = byte;
    else if (c == 'u') p = read_unicode(r, p);
    else bad("unknown escape");
  }
  *len = (uint32_t)(p - start);
  return start;
}

static Order read_order(Reader *r) {
  Order o = {0};
  expect(r, '{');
  if (next_is(r, '}')) return o;
  do {
    uint32_t n;
    const char *key = read_string(r, &n);
    expect(r, ':');
#define KEY(name) (n == sizeof(name) - 1 && memcmp(key, name, sizeof(name) - 1) == 0)
    if (KEY("id")) o.id = read_int(r);
    else if (KEY("total")) o.total = read_int(r);
    else if (KEY("qty")) o.qty = read_int(r);
    else if (KEY("note")) o.note = (uint32_t)(read_string(r, &o.note_len) - r->text);
    else bad("unknown key");
  } while (next_is(r, ','));
  expect(r, '}');
  return o;
}

/* The notes of the orders are in `text` afterwards. */
static Order *decode(char *text, size_t len, size_t *count) {
  Reader r = {text, text};
  Order *orders = NULL;
  size_t n = 0, cap = 0;
  expect(&r, '{');
  uint32_t key_len;
  const char *key = read_string(&r, &key_len);
  if (key_len != 6 || memcmp(key, "orders", 6) != 0) bad("unknown key");
  expect(&r, ':');
  expect(&r, '[');
  if (!next_is(&r, ']')) {
    do {
      if (n == cap) {
        cap = cap ? 2 * cap : 16;
        orders = must(realloc(orders, cap * sizeof *orders));
      }
      orders[n++] = read_order(&r);
    } while (next_is(&r, ','));
    expect(&r, ']');
  }
  expect(&r, '}');
  skip_space(&r);
  if (r.at != text + len) bad("text after the end");
  *count = n;
  return orders;
}

int main(void) {
  Order *made = must(malloc(N * sizeof *made));
  char *notes = must(calloc(N * 32 + SLACK, 1));
  size_t end = 0;
  for (int i = 0; i < N; i++) {
    Order *o = &made[i];
    o->id = lcg() % 1000000;
    o->total = lcg() % 100000;
    o->qty = lcg() % 8 + 1;
    const char *a = WORDS[lcg() / 256 % 8], *b = WORDS[lcg() / 256 % 8];
    o->note = (uint32_t)end;
    end = (size_t)(stpcpy(stpcpy(stpcpy(notes + end, a), ", "), b) - notes);
    o->note_len = (uint32_t)end - o->note;
  }

  size_t len, n;
  char *text = encode(made, N, notes, end, &len);
  Order *orders = decode(text, len, &n);
  int64_t cs = (int64_t)len;
  for (size_t i = 0; i < n; i++) {
    const Order *o = &orders[i];
    cs += 2 * ((int64_t)o->id + o->total + o->qty * 17) + o->note_len;
    cs += (unsigned char)text[o->note + o->note_len - 1];
  }
  printf("CHECKSUM=%lld\n", (long long)cs);
  free(made);
  free(notes);
  free(text);
  free(orders);
  return 0;
}
