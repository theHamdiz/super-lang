# How the benchmarks are measured

The published numbers are in [`../docs/REPORT.md`](../docs/REPORT.md) and [`../docs/results.json`](../docs/results.json). They come from one run of the whole suite on one machine, with protocol 2.1.0.

## The rules

- **Same work.** All programs of an algorithm use the same method on the same data and print the same `CHECKSUM=`. A program with another checksum counts as failed.
- **Best effort in every language.** A program may use everything that its language and standard library offer: threads, vector instructions, instructions for SHA-256 and carry-less multiplication, any layout of the data. All of them were tuned with the same care. If you can make one faster, please send the change.
- **No help from the host for Super.** Programs in Super may not call host functions directly ([`laws/LAW-BENCH-001.md`](laws/LAW-BENCH-001.md)), and nothing in the library or the compiler is there for a benchmark only.
- **Weights are fixed**: speed 40 %, memory 25 %, reliability 15 %, compile and run once 10 %, lines of code 10 %. They have not changed since protocol 2.0.0.

## The build settings

| Language | Compiled with | Started with |
|---|---|---|
| C | `cc -O3 -march=native -flto -static`, for 02 also `-fopenmp` | |
| Super | `super build --c --release` | |
| Super JIT | | `super run --jit`, with the native code in the cache |
| Rust | `opt-level=3`, `target-cpu=native`, `lto=fat`, `codegen-units=1`, `panic=abort`, `+crt-static` | |
| Zig | `-OReleaseFast -mcpu=native -fstrip` | |
| Nim | `-d:danger --opt:speed --mm:arc --panics:on`, the C compiler as for C | |
| Kotlin | `kotlinc -include-runtime`, then one run that writes the class cache of Java | `java -XX:+UseSerialGC -XX:TieredStopAtLevel=1 -XX:AOTCache=…` |
| JavaScript | | `bun run` |
| Lua | | `luajit` |
| Python | | `python -I -S` |
| Julia | | `-O3 --check-bounds=no`, one thread except in 02 |

Programs are linked statically where the language can do it, because loading shared libraries takes longer than some of the programs run.

## How a number comes about

- Every program runs 12 times, in turns with the other languages. The first two runs do not count; the published time is the median of the other ten.
- A small compiled program, `harness/launch.sr`, starts each one and reads its wall time and the most memory it had at one time from the system; the median over all runs counts. The time of the start is part of the result. Julia is the exception: it warms up inside of its process and reports the time of the work alone.
- Many programs are over after one or two milliseconds. Differences of a few per cent between them mean nothing.
- The machine needs an x86-64 processor with AVX-512, BMI2, PCLMULQDQ and the SHA instructions. Some programs do not run without them.
- Close other programs first. Load on the machine changes the order of languages that are close to each other.

## Measuring yourself

From the root of the repository, with the toolchains of all eleven languages installed:

```bash
super run benchmarks/runner.sr -- --only 01_nbody   # one algorithm, a minute
super run benchmarks/runner.sr                      # everything
super run benchmarks/runner.sr -- --rescore         # new scores from results.json, without running anything
```

The results go to `benchmarks/results.json` and `benchmarks/REPORT.md`. The versions of all tools are in `results.json` under `toolchains`.

## Checking the published files

```bash
cd benchmarks
sha256sum -c SHA256SUMS
sha256sum -c data/SHA256SUMS
super test harness
```

`data/results.json` is the same file as `../docs/results.json`.
