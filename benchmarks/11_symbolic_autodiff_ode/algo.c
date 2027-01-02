/* 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
   then dual-RK4 sensitivities of a stiff-ish ODE */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

enum { OP_CONST, OP_VAR, OP_ADD, OP_SUB, OP_MUL, OP_NEG, OP_SIN };
#define EXPRS 20000
#define POINTS 7
#define LANES 8 /* the points, filled up to a full vector */
#define TRAJ 1024
#define STEPS 1000
#define MAXN 64

typedef struct { double v, d; } Dual;
static inline Dual dadd(Dual a, Dual b) { return (Dual){a.v + b.v, a.d + b.d}; }
static inline Dual dmul(Dual a, Dual b) { return (Dual){a.v * b.v, a.v * b.d + a.d * b.v}; }
static inline Dual dneg(Dual a) { return (Dual){-a.v, -a.d}; }
static inline Dual dscale(Dual a, double k) { return (Dual){a.v * k, a.d * k}; }
static inline Dual dshift(Dual a, double k) { return (Dual){a.v + k, a.d}; }

typedef struct {
  uint8_t op[MAXN], a[MAXN], b[MAXN];
  double cv[MAXN];
  int64_t cnt;
} Tree;

static uint64_t lcg(uint64_t *s) {
  *s = (*s * 1103515245 + 12345) % 2147483648;
  return *s;
}

static const double LEAF[5] = {0.0, 1.0, 2.0, 0.5, -1.0};
static const uint8_t KINDS[10] = {OP_ADD, OP_ADD, OP_ADD, OP_ADD, OP_SUB, OP_MUL, OP_MUL, OP_MUL, OP_NEG, OP_SIN};

static int64_t push(Tree *s, int64_t kind, int64_t a, int64_t b, double c) {
  int64_t n = s->cnt++;
  s->op[n] = kind; s->a[n] = a; s->b[n] = b; s->cv[n] = c;
  return n;
}

static int64_t gen(Tree *t, uint64_t *rng, int depth) {
  int64_t k = lcg(rng) / 256 % 10;
  if (k < 2 || depth == 0) {
    int64_t m = lcg(rng) / 256 % 8;
    return m < 3 ? push(t, OP_VAR, 0, 0, 0.0) : push(t, OP_CONST, 0, 0, LEAF[m - 3]);
  }
  int64_t a = gen(t, rng, depth - 1);
  int64_t b = k < 8 ? gen(t, rng, depth - 1) : 0;
  return push(t, KINDS[k], a, b, 0.0);
}

static int is_const(const Tree *s, int64_t i, double c) { return s->op[i] == OP_CONST && s->cv[i] == c; }

static int64_t simp_node(Tree *s, int64_t kind, double cv, int64_t l, int64_t r) {
  switch (kind) {
    case OP_CONST: return push(s, OP_CONST, 0, 0, cv);
    case OP_VAR: return push(s, OP_VAR, 0, 0, 0.0);
    case OP_ADD:
      if (is_const(s, l, 0.0)) return r;
      if (is_const(s, r, 0.0)) return l;
      if (s->op[l] == OP_CONST && s->op[r] == OP_CONST) return push(s, OP_CONST, 0, 0, s->cv[l] + s->cv[r]);
      return push(s, OP_ADD, l, r, 0.0);
    case OP_SUB:
      if (is_const(s, r, 0.0)) return l;
      if (s->op[l] == OP_CONST && s->op[r] == OP_CONST) return push(s, OP_CONST, 0, 0, s->cv[l] - s->cv[r]);
      if (l == r) return push(s, OP_CONST, 0, 0, 0.0);
      return push(s, OP_SUB, l, r, 0.0);
    case OP_MUL:
      if (is_const(s, l, 0.0) || is_const(s, r, 0.0)) return push(s, OP_CONST, 0, 0, 0.0);
      if (is_const(s, l, 1.0)) return r;
      if (is_const(s, r, 1.0)) return l;
      if (s->op[l] == OP_CONST && s->op[r] == OP_CONST) return push(s, OP_CONST, 0, 0, s->cv[l] * s->cv[r]);
      return push(s, OP_MUL, l, r, 0.0);
    case OP_NEG:
      if (s->op[l] == OP_CONST) return push(s, OP_CONST, 0, 0, -s->cv[l]);
      if (s->op[l] == OP_NEG) return s->a[l];
      return push(s, OP_NEG, l, 0, 0.0);
    default:
      if (is_const(s, l, 0.0)) return push(s, OP_CONST, 0, 0, 0.0);
      return push(s, OP_SIN, l, 0, 0.0);
  }
}

static void simplify(const Tree *t, Tree *s, int64_t *rep) {
  s->cnt = 0;
  for (int64_t i = 0; i < t->cnt; i++)
    rep[i] = simp_node(s, t->op[i], t->cv[i], rep[t->a[i]], rep[t->b[i]]);
}

/* Sine and cosine without a branch, so that all points go through it side by side: the quarter turn n is
   taken off (pi/2 in two parts, exact for |x| < 1e6), then Taylor-like polynomials on [-pi/4, pi/4]. */
static inline Dual sin_cos(double x) {
  double n = rint(x * 0.6366197723675814);
  double r = fma(-n, 6.123233995736766e-17, fma(-n, 1.5707963267948966, x)), z = r * r;
  double s = -1.66666666666666324348e-01 + z * (8.33333333332248946124e-03 + z * (-1.98412698298579493134e-04 +
             z * (2.75573137070700676789e-06 + z * (-2.50507602534068634195e-08 + z * 1.58969099521155010221e-10))));
  double c = 4.16666666666666019037e-02 + z * (-1.38888888888741095749e-03 + z * (2.48015872894767294178e-05 +
             z * (-2.75573143513906633035e-07 + z * (2.08757232129817482790e-09 - z * 1.13596475577881948265e-11))));
  s = r + r * z * s;
  c = 1.0 - 0.5 * z + z * z * c;
  int64_t q = (int64_t)n;
  double a = q & 1 ? c : s, b = q & 1 ? s : c;
  return (Dual){q & 2 ? -a : a, (q + 1) & 2 ? -b : b};
}

/* Value and derivative of one node at all the points. */
typedef struct { double v[LANES], d[LANES]; } Duals;

static void eval_duals(const Tree *t, const double x[LANES], Duals *e) {
  for (int64_t i = 0; i < t->cnt; i++) {
    const Duals *a = &e[t->a[i]], *b = &e[t->b[i]];
    Duals r;
#define EACH(value, slope) for (int p = 0; p < LANES; p++) { r.v[p] = value; r.d[p] = slope; } break
    switch (t->op[i]) {
      case OP_CONST: EACH(t->cv[i], 0.0);
      case OP_VAR: EACH(x[p], 1.0);
      case OP_ADD: EACH(a->v[p] + b->v[p], a->d[p] + b->d[p]);
      case OP_SUB: EACH(a->v[p] - b->v[p], a->d[p] - b->d[p]);
      case OP_MUL: EACH(a->v[p] * b->v[p], a->v[p] * b->d[p] + a->d[p] * b->v[p]);
      case OP_NEG: EACH(-a->v[p], -a->d[p]);
      default: EACH(sin_cos(a->v[p]).v, sin_cos(a->v[p]).d * a->d[p]);
    }
    e[i] = r;
  }
}

typedef struct { double sin, half_cos; } Forcing;
static Forcing forcing(double t) { return (Forcing){sin(t), 0.5 * cos(t)}; }

/* y' = -lam (y - sin t) + cos(t) / 2 */
static inline Dual rhs(Forcing f, Dual y, Dual lam) {
  return dshift(dneg(dmul(lam, dshift(y, -f.sin))), f.half_cos);
}

/* One step of all trajectories at once: they share the time, and so the forcing. */
static void rk4_step(double t, double h, const double *restrict lam, double *restrict yv, double *restrict yd) {
  double hh = 0.5 * h, h6 = h / 6.0;
  Forcing f1 = forcing(t), f2 = forcing(t + hh), f4 = forcing(t + h);
  for (int j = 0; j < TRAJ; j++) {
    Dual ld = {lam[j], 1.0}, y = {yv[j], yd[j]};
    Dual k1 = rhs(f1, y, ld);
    Dual k2 = rhs(f2, dadd(y, dscale(k1, hh)), ld);
    Dual k3 = rhs(f2, dadd(y, dscale(k2, hh)), ld);
    Dual k4 = rhs(f4, dadd(y, dscale(k3, h)), ld);
    y = dadd(y, dscale(dadd(dadd(dadd(k1, dscale(k2, 2.0)), dscale(k3, 2.0)), k4), h6));
    yv[j] = y.v;
    yd[j] = y.d;
  }
}

int main(void) {
  uint64_t rng = 20240611;
  Tree t, s;
  int64_t rep[MAXN] = {0};
  Duals ev[MAXN], sev[MAXN];
  double x[LANES];
  for (int p = 0; p < LANES; p++) x[p] = (p - 3) / 4.0;
  int64_t orig_nodes = 0, simp_nodes = 0, mismatch = 0;
  double acc_v = 0.0, acc_d = 0.0;
  for (int e = 0; e < EXPRS; e++) {
    t.cnt = 0;
    gen(&t, &rng, 4);
    int64_t n = t.cnt;
    simplify(&t, &s, rep);
    int64_t m = s.cnt;
    orig_nodes += n;
    simp_nodes += m;
    eval_duals(&t, x, ev);
    eval_duals(&s, x, sev);
    for (int p = 0; p < POINTS; p++) {
      double vo = ev[n - 1].v[p], dro = ev[n - 1].d[p], vs = sev[rep[n - 1]].v[p], ds = sev[rep[n - 1]].d[p];
      if (fabs(vo - vs) > 0.000000001 * (1.0 + fabs(vo))) mismatch++;
      if (fabs(dro - ds) > 0.000000001 * (1.0 + fabs(dro))) mismatch++;
      acc_v += vs;
      acc_d += ds;
    }
  }

  double lam[TRAJ], yv[TRAJ], yd[TRAJ], sum_y = 0.0, sum_dy = 0.0, h = 0.002;
  for (int j = 0; j < TRAJ; j++) { lam[j] = 10.0 + j * 0.25; yv[j] = 1.0; yd[j] = 0.0; }
  for (int k = 0; k < STEPS; k++) rk4_step(k * h, h, lam, yv, yd);
  for (int j = 0; j < TRAJ; j++) { sum_y += yv[j]; sum_dy += yd[j]; }

  int64_t q = (int64_t)floor(acc_v * 10000.0);
  int64_t qd = (int64_t)floor(acc_d * 10000.0);
  int64_t y1 = (int64_t)floor(sum_y * 1000000.0);
  int64_t y2 = (int64_t)floor(sum_dy * 1000000000.0);
  int64_t cs = orig_nodes + simp_nodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17;
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
