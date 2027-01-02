## Numerical methods — `std.math` beyond the basics

Chapter 22 used the everyday part of `std.math`. These modules are for heavier work:

| Module | What it has |
| --- | --- |
| `std.math.linalg` | dense, diagonal and sparse (CSR) matrices; LU, Cholesky and QR; the iterative solvers `cg`, `gmres`, `bicgstab` |
| `std.math.special` | `gamma`, `erf`, `beta`, `zeta`, Bessel functions, Lambert W |
| `std.math.ad` | derivatives of functions, without writing them down |
| `std.math.optimize` | minima and roots: `brent`, `nelder_mead`, `bfgs`, `l_bfgs`, `adamw`, linear and quadratic programs |
| `std.math.integrate` | areas (`quad_gk`, `tanh_sinh`) and differential equations (`rk4`, `dopri5`, and `rosenbrock4` and `bdf2` for stiff ones) |
| `std.math.interp`, `std.math.poly` | splines, polynomials, Chebyshev series |
| `std.math.fft` | Fourier transforms of any length |
| `std.math.stats`, `std.math.rand` | statistics; random numbers from a seed, and evenly spread points (`Halton`, `Sobol`) |
| `std.math.algebra` | sums with less rounding error (`kahan_sum`, `neumaier_sum`), `softmax`, numbers modulo a prime |

**Derivatives.** A `Dual64` carries a value and its rate of change through a calculation. Write the function without types, and it works for plain numbers and for duals:

```super
use std.math.ad.{Dual64}
use std.math.special.{gamma}

+curve(x) => x * x + x

+main() {
    print(curve(3.0))
    at_three = curve(Dual64{v: 3.0, d: 1.0})
    print("value {at_three.v}, slope {at_three.d}")
    print(gamma(5.0))
}
```

```text
$ super run slope.sr
12
value 12, slope 7
24
```

The solvers in `optimize` and `integrate` take the function as a `ReverseTape`, a recording of its steps, because they need values and derivatives of the same function. You make one with `ReverseTape.new()`, `@t.input()` and steps such as `@t.n_mul(a, b)`; `tape_poly` makes one from the coefficients of a polynomial. Here is the lowest point of `x² - 4x + 7`:

```super
use std.math.ad.{tape_poly}
use std.math.optimize.{brent_min}

+main() {
    best = brent_min(tape_poly([7.0, -4.0, 1.0]), 0.0, 5.0, 0.000001, 100)
    print("x = {round_to(best.x[0], 3)}, value = {round_to(best.fx, 3)}")
}

round_to(x: f64, digits: i64) : f64 {
    scale = 1.0
    for 0..digits { scale *= 10.0 }
    (x * scale + 0.5).to_int() / scale
}
```

```text
$ super run lowest.sr
x = 2, value = 3
```

**Linear equations.** Factor the matrix once, then solve for as many right-hand sides as you like:

```super
use std.math.linalg.{dense, lu}

+main() {
    // 2x + y = 5  and  x + 3y = 10
    factors = lu(dense(2, 2, [2.0, 1.0, 1.0, 3.0]))
    print(factors.solve([5.0, 10.0]))
}
```

```text
$ super run equations.sr
[1, 3]
```
