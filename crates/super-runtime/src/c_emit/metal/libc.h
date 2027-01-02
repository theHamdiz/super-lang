/* A processor without an operating system: this program brings its own C library.
 *
 * Only what generated programs and the runtime call is here. The functions are in `libc.c` and
 * `math.c`, and the three that know the board are at the end of this file. There is one thread,
 * and there are no files, no sockets and no environment.
 */
#define SUPER_METAL 1
#define SUPER_NO_OS 1
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdarg.h>
#include <limits.h>
#include <float.h>
/* One thread has nothing that is local to it, and nothing sets up a register for it. */
#define _Thread_local

typedef struct SuperFile { int fd; } FILE;
extern FILE super_file[3];
#define stdin (&super_file[0])
#define stdout (&super_file[1])
#define stderr (&super_file[2])
#define EOF (-1)
int fprintf(FILE *f, const char *how, ...) __attribute__((format(printf, 2, 3)));
int printf(const char *how, ...) __attribute__((format(printf, 1, 2)));
int sprintf(char *to, const char *how, ...) __attribute__((format(printf, 2, 3)));
int snprintf(char *to, size_t room, const char *how, ...) __attribute__((format(printf, 3, 4)));
int vsnprintf(char *to, size_t room, const char *how, va_list args);
int sscanf(const char *s, const char *how, ...) __attribute__((format(scanf, 2, 3)));
size_t fwrite(const void *from, size_t size, size_t n, FILE *f);
int fputs(const char *s, FILE *f);
int fputc(int c, FILE *f);
int putc(int c, FILE *f);
int putchar(int c);
int puts(const char *s);
int fflush(FILE *f);
FILE *fopen(const char *path, const char *mode);
int fclose(FILE *f);
int ferror(FILE *f);

void *malloc(size_t n);
size_t malloc_usable_size(void *p);
void *calloc(size_t n, size_t size);
void *realloc(void *p, size_t n);
void free(void *p);
_Noreturn void exit(int code);
_Noreturn void abort(void);
int atexit(void (*f)(void));
char *getenv(const char *name);
int setenv(const char *name, const char *value, int replace);
void qsort(void *base, size_t n, size_t size, int (*order)(const void *, const void *));
double strtod(const char *s, char **end);
long strtol(const char *s, char **end, int base);
int atoi(const char *s);

void *memcpy(void *restrict to, const void *restrict from, size_t n);
void *memmove(void *to, const void *from, size_t n);
void *memset(void *to, int c, size_t n);
int memcmp(const void *a, const void *b, size_t n);
int bcmp(const void *a, const void *b, size_t n);
void *memchr(const void *p, int c, size_t n);
size_t strlen(const char *s);
size_t strnlen(const char *s, size_t n);
int strcmp(const char *a, const char *b);
int strncmp(const char *a, const char *b, size_t n);
char *strcpy(char *restrict to, const char *restrict from);
char *stpcpy(char *restrict to, const char *restrict from);
char *strchr(const char *s, int c);
char *strrchr(const char *s, int c);
char *strstr(const char *s, const char *part);
size_t strspn(const char *s, const char *set);
size_t strcspn(const char *s, const char *set);
char *strerror(int code);

typedef int64_t time_t;
struct timespec { time_t tv_sec; long tv_nsec; };
#define CLOCK_REALTIME 0
#define CLOCK_MONOTONIC 1
int clock_gettime(int clock, struct timespec *out);
int nanosleep(const struct timespec *wait, struct timespec *left);

extern int errno;
#define ENOENT 2
#define EINTR 4
#define ENOMEM 12
#define ENOSYS 38

#define isnan(x) __builtin_isnan(x)
#define isinf(x) __builtin_isinf(x)
#define isfinite(x) __builtin_isfinite(x)
#define signbit(x) __builtin_signbit(x)
#undef INFINITY
#undef NAN
#define INFINITY __builtin_inff()
#define NAN __builtin_nanf("")
double fabs(double x);
double sqrt(double x);
double floor(double x);
double ceil(double x);
double trunc(double x);
double round(double x);
double rint(double x);
double fmod(double x, double y);
double frexp(double x, int *e);
double ldexp(double x, int e);
double exp(double x);
double exp2(double x);
double log(double x);
double log2(double x);
double log10(double x);
double pow(double x, double y);
double cbrt(double x);
double hypot(double x, double y);
double sin(double x);
double cos(double x);
double tan(double x);
double asin(double x);
double acos(double x);
double atan(double x);
double atan2(double y, double x);
double sinh(double x);
double cosh(double x);
double tanh(double x);
float sqrtf(float x);
float floorf(float x);
float ceilf(float x);
float truncf(float x);
float roundf(float x);
float fabsf(float x);
/* Many processors have an instruction for these. Where there is one, a compiler takes it only if it
   does not see the functions above. */
#define sqrt(x) __builtin_sqrt(x)
#define rint(x) __builtin_rint(x)
#define fabs(x) __builtin_fabs(x)
#define trunc(x) __builtin_trunc(x)
#define floor(x) __builtin_floor(x)
#define ceil(x) __builtin_ceil(x)
#define round(x) __builtin_round(x)
#define sqrtf(x) __builtin_sqrtf(x)
#define fabsf(x) __builtin_fabsf(x)
#define truncf(x) __builtin_truncf(x)
#define floorf(x) __builtin_floorf(x)
#define ceilf(x) __builtin_ceilf(x)
#define roundf(x) __builtin_roundf(x)

/* The board. `board.c` has a weak version of each for the machine that the target names; a
 * program that links its own replaces them.
 *
 *   write(fd, bytes, len)   print (1) and error output (2)
 *   now(clock)              nanoseconds: since 1970 (0) or any fixed moment (1)
 *   exit(code)              the program is over
 */
void super_bare_write(int32_t fd, const void *bytes, size_t len);
double super_bare_now(int32_t clock);
void super_bare_exit(int32_t code);
