# Part IV — Ten Benchmark Programs and the C They Become

*Super 0.1.0*

This part prints the ten programs of Super's benchmark suite in full and reads the C that `super build` makes from each of them. It is the place to look when you want to know what a line of Super costs in a native program.

Each program is one file with a `main` and a few helpers. None of them reads any input: all random numbers come from the same small generator (`state * 1103515245 + 12345`, modulo 2³¹), so every run prints the same line `CHECKSUM=<integer>`. The checksum shown in each chapter was printed by `super run` and by the native program.

The measured times are in `docs/REPORT.md`. This part gives none.

## How to read the C

`super emit-c` writes the C for a program without compiling it:

```bash
super emit-c -r benchmarks/01_nbody/algo.sr -o nbody.c
```

The file starts with several thousand lines of runtime: text, maps, printing, the checks. Your own code is at the end, after the line `/* --- unboxed instances --- */`. Local names become `l0_i`, `l1_f` and so on: the letter is the type (`i` integer, `f` float, `s` text, `ai` array of integers, `af` array of floats).

These things come back in every chapter:

| In the C | Where it comes from |
|---|---|
| `int64_t *restrict l0_ai, int64_t l0_ai_n` | A parameter that holds an array of `i64`: a pointer and a length. `restrict` promises the C compiler that no other parameter reaches the same block. The promise holds because an array that a function changes is never reachable through a second parameter. |
| `sup_ix(i, n)` | The bounds check: one unsigned comparison. It returns `i`, or it ends the program with the message `index … is out of bounds`. Super writes one for each `a[i]`; the C compiler removes those it can prove. |
| `sup_irem(a, b)`, `sup_idiv(a, b)` | `%` and `/` on integers, with the check for a zero divisor. When the divisor is a constant, the C compiler drops the check. |
| `sup_hold(p)`, `sup_drop(p)` | A second owner takes a block; an owner lets go of it. The last `sup_drop` releases the block. |
| `sup_zeroed(n, size)`, `sup_room(n, size)` | A new block for an array, filled with zeros or not yet filled. |
| `[[unsequenced]]` | A C23 attribute on a helper that only computes a number from its arguments, so the C compiler may merge or move calls to it. |
| `static inline __attribute__((always_inline))` | Small helpers, and functions marked `#inline`. |

The C compiler gets `-O3 -flto -march=native -funroll-loops` and a few more flags in the `release` profile. Two flags are there in every profile: `-fwrapv`, so that integer overflow wraps, and `-ffp-contract=off`, so that a multiplication and an addition are not merged into one rounding. `release` does not use `-ffast-math`; only the `fast` profile does (Appendix A.4).

## 23. 01_nbody

### 23.1 The problem and its data

64 bodies in a plane attract each other for 500 steps of `dt = 0.001`. The term `0.01` added to each squared distance keeps two close bodies from flying apart. For each body the program adds up the pull of all the others, then changes the velocity; after all velocities, it moves the bodies.

The data is five arrays of 64 floats: `x`, `y`, `vx`, `vy`, `m`. The inner loop reads `x[j]`, `y[j]` and `m[j]` one after the other, which is the order they have in memory. All five together take 2,560 bytes.

### 23.2 The program — `benchmarks/01_nbody/algo.sr`

<!-- source: benchmarks/01_nbody/algo.sr -->

### 23.3 The C

- **The arrays are in the stack frame of `main`.** `[0.0; 64]` has a small, fixed size and never leaves the function, so it becomes a local C array that starts at a multiple of 64 bytes. The program does not allocate for them.
- **`dt` is gone.** It never changes, so its value stands in the formula: `l36_f = (t8_f + (l26_f * 0.001));`.
- **`ax, ay = 0.0, 0.0` are two C variables** of type `double`, and so are `dx`, `dy`, `inv` and `inv3`.
- **`sqrt` is the C function `sqrt`**, reached through two helpers that are always inlined.
- **`(0..n).map(…).sum()` is one loop** with one running total. No array is built for the result of `map`.

### 23.4 The checksum

`CHECKSUM=13388893`

It adds `floor(x * 1000)`, `floor(y * 1000)` and `floor(vx * 1000000)` over all bodies. The larger factor on `vx` makes a small error in the velocities visible. Floats are sensitive to the order of additions, so a version of this program in another language has to add in the same order to get the same integer.

---

## 24. 02_mandelbrot_parallel

### 24.1 The problem and its data

For each point of a 1024 × 1024 grid over the complex plane, count the steps until the iteration `z = z² + c` leaves the circle of radius 2, up to 128 steps. The result is the sum of all counts. Rows are independent of each other, but some take far longer than others.

There is no array. Each row keeps its own count in `local` and adds it to `cs` at the end.

### 24.2 The program — `benchmarks/02_mandelbrot_parallel/algo.sr`

<!-- source: benchmarks/02_mandelbrot_parallel/algo.sr -->

### 24.3 The C

`par y in 0..H` becomes a C loop with an OpenMP line above it (shortened here):

```c
#pragma omp parallel for schedule(guided, 4) … if(((it8_hi - it8_lo)) >= 64) private(…) reduction(+:l0_i)
```

- **`reduction(+:l0_i)`** is `cs += local`. Each thread adds into a copy of its own, and the copies are added together after the loop. The compiler recognizes the `+=` on a variable from outside the `par` loop; you write nothing special.
- **`private(…)`** lists the variables that belong to one round of the loop, such as `cy` and `local`.
- **`schedule(guided, 4)`** hands out blocks of rows that get smaller towards the end, at least four rows at a time, so a thread with cheap rows takes more of them.
- **`if(… >= 64)`** runs a short loop on one thread, because starting threads would cost more than it saves.
- **`break if`** becomes a comparison and a `goto` behind the inner loop. The inner loop has only floats and one integer, no array and no call.

### 24.4 The checksum

`CHECKSUM=33883642`

It is the total number of steps. It does not depend on the number of threads, because integers can be added in any order. It does depend on the exact test (`>` and not `>=`) and on computing `zy` before `zx`.

---

## 25. 03_astar_pathfinding

### 25.1 The problem and its data

Forty searches for a shortest path on a 64 × 64 grid in which up to a fifth of the cells are blocked. A step goes up, down, left or right and costs 1. The estimate of the remaining way is the sum of the horizontal and the vertical distance. The cells still to visit wait in a binary heap that the program writes itself.

A cell is one number, `y * 64 + x`. All data is in flat arrays with one entry per cell: `walkable`, `gscore` (the best cost so far) and `came` (the cell before). The heap is two arrays, the cells in `heap` and their priorities in `hprio`; `hn` is an array with one element, the size of the heap, so that a function can change it through `@hn`.

### 25.2 The program — `benchmarks/03_astar_pathfinding/algo.sr`

<!-- source: benchmarks/03_astar_pathfinding/algo.sr -->

### 25.3 The C

- **`#inline` functions become `static inline` with `always_inline`.** `lcg`, `heur`, `heap_push`, `heap_pop` and `astar` all end up inside `main`.
- **`@heap, @hprio, @hn` become `int64_t *restrict`.** A write to `heap[i]` cannot change `hn[0]`, and the C compiler knows it.
- **The big arrays are made once.** `main` allocates the five arrays of 4,096 entries before the first search, and all searches use the same blocks. `arr_memset` writes over the array that it gets when nobody else holds it, so clearing `gscore` and `came` for each search does not allocate either.
- **`DIRS_DX` and `DIRS_DY` are module values.** They are built once when the program starts, and the loop over the four directions reads them.

### 25.4 The checksum

`CHECKSUM=1622`

It is the sum of the forty path lengths; a search without a path adds -1. Two equally short paths have the same length, so the result does not depend on which of them the heap finds first.

---

## 26. 04_json_serde

### 26.1 The problem and its data

The directory is named after JSON, but this program does not read or write JSON. It draws the three fields of 10,000 made-up records (an id, an amount in cents and a number of items) and adds them into a checksum. It measures integer arithmetic, and it is the smallest program of the ten. Chapters 16 and 18 show real JSON.

There is no array and no record. All data is in local variables.

### 26.2 The program — `benchmarks/04_json_serde/algo.sr`

<!-- source: benchmarks/04_json_serde/algo.sr -->

### 26.3 The C

Apart from the loop counter, the body of the loop is six C statements, one for each line of Super. The first two:

```c
l0_i = sup_irem(((l0_i * 1103515245LL) + 12345LL), 2147483648LL);
l4_i = sup_irem(l0_i, 1000000LL);
```

- **All divisors are constants**, so the C compiler can replace the divisions by multiplications, shifts and masks.
- **Each random number needs the one before it.** The loop is a chain, and neither vector instructions nor threads can speed it up.
- **`print` is outside the loop.** The text `CHECKSUM=…` is built once and released after printing.

### 26.4 The checksum

`CHECKSUM=10980458832`

Every record adds `2 * (id + total_cents + items * 17)`. One random number too many or too few changes all records after it.

---

## 27. 05_parallel_mapreduce

### 27.1 The problem and its data

Count words in 64 KiB of generated text. The text is made of ten words (`alpha` to `juliet`) in random order, separated by spaces. The program finds each word, computes a hash of it and counts it in a table; words of three letters or more are counted a second time under the hash of their first three letters. Then it looks for the highest count.

Despite the name of the directory, the program runs on one thread.

The text is an array of 65,536 integers, one for each byte. The table is two arrays of the same length, `keys` and `counts`. A key goes to the slot `key % BUCKETS`; if another key is there, to the next one. A count of 0 marks a free slot.

### 27.2 The program — `benchmarks/05_parallel_mapreduce/algo.sr`

<!-- source: benchmarks/05_parallel_mapreduce/algo.sr -->

### 27.3 The C

- **Every element is an `int64_t`.** The compiler does not choose a smaller type for you, not even for bytes and small counts. The text therefore takes 512 KiB, and so does each array of the table.
- **`bump(@keys, @counts, …)` gets two `restrict` pointers** and changes the arrays in place.
- **`fnv(bytes, …)` gets a pointer and a length.** Passing the array without `@` does not copy it: `fnv` only reads.
- **`w[wi]` is a text of one character.** `ord(w[wi])` makes that text, reads its code and releases it. The loops over the counted bytes, which run more often, work on integers only.
- **The `when` on two conditions** is two booleans and a chain of comparisons. No pair is built in memory.

### 27.4 The checksum

`CHECKSUM=1422520636761`

It combines the total of all counts, the highest count and the key that has it. Of two keys with the same count the smaller one wins, so the result does not depend on the order in the table.

---

## 28. 06_mergesort_radix

### 28.1 The problem and its data

Sort 50,000 random integers with a merge sort and check that the result is in order. The function sorts the left half, sorts the right half and merges the two. There is no radix sort in this version, although the directory is named after both.

`a` is the array to sort. `tmp` has the same length; `merge_sorted` asks for it.

### 28.2 The program — `benchmarks/06_mergesort_radix/algo.sr`

<!-- source: benchmarks/06_mergesort_radix/algo.sr -->

### 28.3 The C

This program is a good place to see ownership at work. `mergesort` takes an array and returns it, without a single `@`: the line for the left half is `a = mergesort(a, tmp, lo, mid)`.

- **The array is never copied.** In the C, `mergesort` takes hold of the block (`sup_hold`), hands it down, gets it back and lets go of the old name (`sup_drop`). What moves is a pointer and a count of owners; the 50,000 numbers stay in one block.
- **`merge_sorted` is part of the runtime.** It copies the left half aside, into the stack frame up to 256 numbers and into a temporary block above that, and merges back into `a`. The compiler gives it the array itself, not a copy.
- **The recursion is a C function that calls itself.** Its arguments are pointers and integers.

### 28.4 The checksum

`CHECKSUM=3556374819638513243`

A running value is multiplied by 131 and mixed with each element in turn, so the order of the elements counts. At the end it is combined with `ok`, which is 1 when every element is at least as large as the one before.

---

## 29. 07_crc32_lz4_compress

### 29.1 The problem and its data

Compute the CRC-32 checksum (the one used by ZIP and PNG files) of two texts: a block of 4,096 bytes, made by doubling a 64-byte text six times, and a text of nine such blocks, 36,864 bytes. A loop over the block adds a few random numbers. There is no LZ4 compression in this version.

The data is two texts. `crc32_str` comes from `std.fmt.compress`, which is written in Super.

### 29.2 The program — `benchmarks/07_crc32_lz4_compress/algo.sr`

<!-- source: benchmarks/07_crc32_lz4_compress/algo.sr -->

### 29.3 The C

- **`payload = payload + block` appends in place.** Nobody else holds the old value of `payload`, so the compiler turns the line into a call that makes the text longer. The block grows when it has to.
- **`block = block + block` builds a new text** each time, because both sides of the `+` are the text itself, and releases the old one.
- **The CRC loop does three things per byte**: mix the byte in, look up one of 256 table entries, shift by eight bits. The table is a module value in `std.fmt.compress` and is built once.
- **`crc32_str` first turns the text into an array of integers**, one per byte, and releases the array at the end.

### 29.4 The checksum

`CHECKSUM=5987620402`

It is the sum of the two CRC values and a number below 1,000 from the loop with the random numbers. CRC-32 is a standard, so you can check both values with any other tool that computes it.

---

## 30. 08_ecs_simulation

### 30.1 The problem and its data

2,000 things move in a field of 600 × 600 for 20 steps. Each step moves everything and turns around whatever left the field; sorts all things into cells of size 10; and takes one point from each thing that has more than three others within a distance of 2. To find them it looks only at the nine cells around a thing.

Each property has an array of its own: `px`, `py`, `vx`, `vy` and `hp`. The cells are linked lists in two arrays of integers: `heads[cell]` is the first thing in a cell and `next[i]` the one after `i`; -1 ends the list.

### 30.2 The program — `benchmarks/08_ecs_simulation/algo.sr`

<!-- source: benchmarks/08_ecs_simulation/algo.sr -->

### 30.3 The C

- **Each `@` array is a `restrict` pointer.** `integrate` gets four of them, so the C compiler knows that a write to `px` does not change `vx`.
- **`heads` and `next` are passed to `collide` without `@`.** They too arrive as pointers, and nothing is copied, because `collide` only reads them.
- **`px[it], py[it], vx[it], vy[it] = npx, npy, nvx, nvy`** reads all four values on the right before it writes the first one on the left. In the C these are plain `double` variables.
- **`clamp_cell` and `in_grid` are marked `[[unsequenced]]`** and always inlined, although the program does not ask for it. The compiler sees that they only compute with their arguments.
- **The arrays of 2,000 elements are in the stack frame of `main`.** `heads`, with 4,096 elements, is a block. The steps allocate nothing.

### 30.4 The checksum

`CHECKSUM=11972521`

It adds the points of all things and their positions, multiplied by ten and rounded down. An error in the search for neighbours changes the points, and an error in the movement changes the positions.

---

## 31. 09_matmul_tiled

### 31.1 The problem and its data

Multiply two matrices of 256 × 256 floats. The result is one number: the square root of the sum of the squares of all elements.

A matrix is one flat array of 65,536 floats, row after row; the element in row `i` and column `j` is at `i * n + j`. The loops run in the order `i`, `k`, `j`. With this order the inner loop goes through one row of `b` and one row of `c` from left to right. The order known from school, `i`, `j`, `k`, would jump a whole row ahead in `b` at each step.

The program does not divide the matrices into tiles, and the compiler does not do it either.

### 31.2 The program — `benchmarks/09_matmul_tiled/algo.sr`

<!-- source: benchmarks/09_matmul_tiled/algo.sr -->

### 31.3 The C

- **Three loops stay three loops**, in the order in which the program has them. The compiler does not rearrange them.
- **`@a, @b, @c` are three `double *restrict`**, so the C compiler may assume that writing a row of `c` leaves `b` as it is.
- **`aik` is a local `double`.** It is read once per round of the middle loop.
- **`c[i * n + j] += …` computes the index once**, in a variable of its own, and uses it for reading and for writing.
- **`#simd` on the last loop** makes the compiler check that nothing in the loop stands in the way: no early exit, no inner loop, no text. The C for the loop is the same as without it. Turning a loop into vector instructions is the work of the C compiler, and without `-ffast-math` it has to add floats in the order in which they are written.

### 31.4 The checksum

`CHECKSUM=16065614`

It is the square root, multiplied by 1,000 and rounded down. A wrong index changes it.

---

## 32. 10_sha256_merkle_tree

### 32.1 The problem and its data

Build a hash tree over 1,024 leaves with SHA-256. A leaf is the hash of a message of 64 bytes. Each node above is the hash of its two children, 32 + 32 bytes, and a node without a partner is paired with itself. The levels have 1,024, 512, 256 … nodes, down to one root. That makes 2,047 hashes. SHA-256 adds a second block of 64 bytes to a message of 64 bytes, so each hash works through two blocks.

A message is an array of 64 integers, a hash an array of 32, and a level is an array of hashes.

### 32.2 The program — `benchmarks/10_sha256_merkle_tree/algo.sr`

<!-- source: benchmarks/10_sha256_merkle_tree/algo.sr -->

### 32.3 The C

- **SHA-256 is Super code.** `std.sec.sha2` is compiled with the program. Its helpers for rotating and mixing are one-line C functions with `[[unsequenced]]`, on `int64_t` values that are cut to 32 bits after each step.
- **`level = arr_push(level, …)` appends in place**, because nobody else holds the array. The block doubles when it is full.
- **`a = level[it * 2]` copies no hash.** `a` becomes a second owner of the 32 numbers (`sup_hold`) and lets go of them at the end of the round.
- **`level, n = next, m` moves the new level into `level`.** The old level is released at this point, with all its hashes that nobody else holds.
- **Each hash allocates.** The message, the padded message, the working arrays and the result are blocks of their own, released as soon as they are used up. `sha2_256` is written for clarity; it does not reuse buffers from one call to the next.

### 32.4 The checksum

`CHECKSUM=4258982549689610983`

It folds the 32 numbers of the root into one integer. SHA-256 is a standard, so any other implementation must arrive at the same root. A single wrong bit in any leaf changes it.
