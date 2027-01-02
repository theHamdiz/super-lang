# Part IV — Ten Benchmark Programs and the C They Become

*Super 0.1.0*

This part prints the first ten of the twenty programs in Super's benchmark suite in full and reads the C that `super build` makes from each of them. It is the place to look when you want to know what a line of Super costs in a native program.

Each program is one file with a `main` and a few helpers. They are written for speed, like the versions in the other languages that they are compared with; ordinary code can be simpler. None of them reads any input: all random numbers come from the same small generator (`state * 1103515245 + 12345`, modulo 2³¹), so every run prints the same line `CHECKSUM=<integer>`. The checksum shown in each chapter was printed by `super run` and by the native program.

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
| `uint8_t *restrict l0_au8` | The same for a `[u8]`. Each element takes the space of its declared type; a number that does not fit ends the program (`sup_fit_u8`). |
| `sup_ix(i, n)` | The bounds check: one unsigned comparison. It returns `i`, or it ends the program with the message `index … is out of bounds`. |
| `if (sup_span(first, last, n)) { … } else { … }` | A loop whose indexes can be checked before it begins. The loop stands there twice: without checks for the case that all of them fit, and as it was written for the other, so that it stops at the right element. |
| `sup_irem(a, b)`, `sup_idiv(a, b)` | `%` and `/` on integers, with the check for a zero divisor. When the divisor is a constant, the C compiler drops the check. |
| `sup_hold(p)`, `sup_drop(p)` | A second owner takes a block; an owner lets go of it. The last `sup_drop` releases the block. |
| `sup_zeroed(n, size)`, `sup_room(n, size)` | A new block for an array, filled with zeros or not yet filled. |
| `[[unsequenced]]` | A C23 attribute on a helper that only computes a number from its arguments, so the C compiler may merge or move calls to it. |
| `static inline __attribute__((always_inline))` | Small helpers, and functions marked `#inline`. |

The C compiler gets `-O3 -flto -march=native -funroll-loops` and a few more flags in the `release` profile. Two flags are there in every profile: `-fwrapv`, so that integer overflow wraps, and `-ffp-contract=off`, so that a multiplication and an addition are not merged into one rounding. `release` does not use `-ffast-math`; only the `fast` profile does (Appendix A.4).

## 23. 01_nbody

### 23.1 The problem and its data

64 bodies in a plane attract each other for 500 steps of `dt = 0.001`. The term `0.01` added to each squared distance keeps two close bodies from flying apart. In each step the program adds up the pull on every body, then changes the velocities, then moves the bodies.

The data is five arrays of 64 floats: `x`, `y`, `vx`, `vy`, `m`, and two more for the pull, `ax` and `ay`. The outer loop goes over the bodies that pull and the inner one over those that are pulled. So the inner loop adds to 64 different places instead of to one sum. Floats have to be added in the order in which they are written, so the C compiler could not split up one sum, but it can work on several places at once.

### 23.2 The program — `benchmarks/01_nbody/algo.sr`

<!-- source: benchmarks/01_nbody/algo.sr -->

### 23.3 The C

- **The arrays are in the stack frame of `main`.** `[0.0; 64]` has a small, fixed size and never leaves the function, so it becomes a local C array that starts at a multiple of 64 bytes. The program does not allocate for them, not even for the two that it makes in each step.
- **The index checks stand before the loops.** `sup_span` compares both ends of a loop with the lengths of the arrays; the loop itself has no check and becomes vector instructions.
- **`dt` is gone.** It never changes, so its value `0.001` stands in the formulas.
- **`sqrt` is the C function `sqrt`**, reached through two helpers that are always inlined.
- **`(0..n).map(…).sum()` is one loop** with one running total. No array is built for the result of `map`.

### 23.4 The checksum

`CHECKSUM=13388893`

It adds `floor(x * 1000)`, `floor(y * 1000)` and `floor(vx * 1000000)` over all bodies. The larger factor on `vx` makes a small error in the velocities visible. Floats are sensitive to the order of additions, so a version of this program in another language has to add in the same order to get the same integer.

---

## 24. 02_mandelbrot_parallel

### 24.1 The problem and its data

For each point of a 1024 × 1024 grid over the complex plane, count the steps until the iteration `z = z² + c` leaves the circle of radius 2, up to 128 steps. The result is the sum of all counts. Rows are independent of each other, but some take far longer than others.

Two things make it fast. `par y in 0..H` shares the rows between the cores. Within a row, 32 points are worked on side by side: `cx`, `zx`, `zy` and `inside` hold one entry for each, and a block goes on until its last point has left. A point that is outside counts 0 from then on.

### 24.2 The program — `benchmarks/02_mandelbrot_parallel/algo.sr`

<!-- source: benchmarks/02_mandelbrot_parallel/algo.sr -->

### 24.3 The C

`par y in 0..H` becomes a C function of its own that takes rows as long as there are any, and a call that shares them between threads (shortened here):

```c
struct super_u_main_1_share1 of = { … };
sup_share(super_u_main_1_share1, &of, it1115_lo, it1115_hi);
l0_i += of.l0_i;
```

- **`l0_i += of.l0_i`** is `cs += local`. Each thread adds into a variable of its own, and at the end into the common one under a lock. The compiler recognizes the `+=` on a variable from outside the `par` loop; you write nothing special.
- **The threads belong to Super's runtime.** They start with the first loop that needs them and wait for the next one after that. The program needs no library for it.
- **The loop begins on one thread.** After a few microseconds the runtime knows how long a round takes, and calls as many threads as the rest is worth. A short loop never leaves the first one.
- **`zy2`, `still` and the others are plain C variables**, and the loop over the 32 points has neither a check nor a branch that depends on a point. The C compiler turns it into vector instructions.

### 24.4 The checksum

`CHECKSUM=33883642`

It is the total number of steps. It does not depend on the number of threads, because integers can be added in any order. It does depend on the exact test (`>` and not `>=`) and on computing `zy` before `zx`.

---

## 25. 03_astar_pathfinding

### 25.1 The problem and its data

Forty searches for a shortest path on a 64 × 64 grid in which up to a fifth of the cells are blocked. A step goes up, down, left or right and costs 1. The estimate of the remaining way is the sum of the horizontal and the vertical distance. The cells still to visit wait in a binary heap that the program writes itself.

The grid gets a border of walls, so a neighbour never has to be tested for lying outside. A cell is one number, its place in that larger grid. `cost` holds the best number of steps to each cell so far; a wall has the cost 0, which no path can beat, so walls need no test of their own. An entry of the heap is one number too: the priority times the number of cells, plus the cell. Comparing two entries compares their priorities first.

### 25.2 The program — `benchmarks/03_astar_pathfinding/algo.sr`

<!-- source: benchmarks/03_astar_pathfinding/algo.sr -->

### 25.3 The C

- **`@cost` and `@heap` become `int64_t *restrict`.** A write to one cannot change the other, and the C compiler knows it.
- **The three arrays are made once.** `main` allocates them before the first search, and every search copies `fresh` over `cost`. That loop has its check in front and becomes a block copy.
- **`push` and `pop` keep their checks.** Where they look next depends on what they find, so no test before the loop could cover it. Each check is one comparison that always goes the same way.
- **`child += … ? 1 : 0` has no jump in the machine code.** Which of two children is smaller cannot be guessed, and a wrong guess costs more than the comparison.
- **`SIDES` is a module value.** It is built once when the program starts.

### 25.4 The checksum

`CHECKSUM=1622`

It is the sum of the forty path lengths; a search without a path adds -1. Two equally short paths have the same length, so the result does not depend on which of them the heap finds first.

---

## 26. 04_json_serde

### 26.1 The problem and its data

Write 10,000 orders as one JSON text, parse that text again, and add up what came out. An order has a number, a note, a quantity and a total. The notes hold quotation marks, backslashes, line breaks and letters outside of ASCII, so writing has to escape and reading has to undo it.

`json_encode` and `json_decode` of `std.fmt.json` do this in two lines (chapter 16). This program does it by hand to show what a parser looks like and costs. It works on one buffer of bytes. A note never gets longer when its escapes are undone, so `read_string` writes it over the text that it has just read, and an order only remembers from where to where (`Span`).

### 26.2 The program — `benchmarks/04_json_serde/algo.sr`

<!-- source: benchmarks/04_json_serde/algo.sr -->

### 26.3 The C

- **`[u8]` is `uint8_t *`.** The text takes one byte for each byte. Without the type in `@text: [u8]` the function would take any list of numbers, and the call would convert the buffer there and back; the compiler warns about that (E0308).
- **`Order` and `Span` are C structs**, and `[Order]` is one block with the structs next to each other.
- **`@at` is a pointer to an integer.** Each function moves the place in the text on and stores it when it returns.
- **`put` copies 16 bytes whatever the size is.** A loop with a fixed number of rounds is one instruction.
- **`panic` ends the program with its message.** A parser for a server returns an error with `fail` instead, as `json_decode` does.

### 26.4 The checksum

`CHECKSUM=10980458832`

It adds up the length of the text, and for every order twice the sum of its number, total and quantity, the length of its note and the last byte of it. A wrong escape changes the length of the text or a note.

---

## 27. 05_parallel_mapreduce

### 27.1 The problem and its data

Count words in 64 KiB of generated text. The text is made of ten words (`alpha` to `juliet`) in random order, separated by spaces. The program finds each word, computes a hash of it and counts it in a table; the first three letters of a word are counted a second time under their own hash. The text is counted in 32 parts, whose tables are added up, as if every part had a worker of its own. Then the program looks for the highest count.

Despite the name of the directory, the program runs on one thread. Starting others takes longer than the work.

The text is a `[u8]`. A table is one array with 65,536 entries. An entry is one number, the key in its upper half and the count in the lower one, so finding a key and its count reads one place in memory. A key goes to the slot of its lowest 16 bits; if another key is there, to the next one. `used` lists the slots that are taken, so emptying the table does not have to look at the others.

### 27.2 The program — `benchmarks/05_parallel_mapreduce/algo.sr`

<!-- source: benchmarks/05_parallel_mapreduce/algo.sr -->

### 27.3 The C

- **A method with `@self` gets a pointer to the struct**, copies it to local variables, and stores it back before it returns. So the loops work on registers.
- **`text` is passed without `@`**, as a pointer and a length. Nothing is copied: `scan` only reads.
- **`x >>> 32` is a shift without the sign**, so a hash with its highest bit set stays a positive number.
- **`h ^ text[i]` works on a byte as on any number.** Reading an element makes a 64-bit integer of it.

### 27.4 The checksum

`CHECKSUM=1422520636761`

It combines the total of all counts, the highest count and the key that has it. Of two keys with the same count the smaller one wins, so the result does not depend on the order in the table.

---

## 28. 06_mergesort_radix

### 28.1 The problem and its data

Sort 50,000 random integers with a merge sort and check that the result is in order. There is no radix sort in this version, although the directory is named after both.

There are two arrays with the same values. `sort_into(@a, @out, …)` sorts the halves into `a` and merges them into `out`; for the halves the two change places. So nothing is copied back after a merge. `merge` fills the result from both ends at once, and neither half can run out before the middle.

### 28.2 The program — `benchmarks/06_mergesort_radix/algo.sr`

<!-- source: benchmarks/06_mergesort_radix/algo.sr -->

### 28.3 The C

- **Two `@` arrays are two `restrict` pointers.** The call inside of the function passes them in the other order, which costs nothing.
- **The comparison is no jump.** `took = x <= y ? 1 : 0` and `min(x, y)` become instructions that choose a value. With random numbers, a jump would be guessed wrong half of the time.
- **`merge` keeps its checks**, because `i` and `j` move with the data.
- **The recursion is a C function that calls itself.** Its arguments are pointers and integers.

### 28.4 The checksum

`CHECKSUM=3556374819638513243`

A running value is multiplied by 131 and mixed with each element in turn, so the order of the elements counts. At the end it is combined with `ok`, which is 1 when every element is at least as large as the one before.

---

## 29. 07_crc32_lz4_compress

### 29.1 The problem and its data

Compute the CRC-32 checksum (the one used by ZIP and PNG files) of a block of 4,096 bytes and of nine such blocks, 36,864 bytes. A loop over the block adds a few random numbers. There is no LZ4 compression in this version.

The data is one `[u8]`. `crc32_bytes_range` comes from `std.fmt.compress`; it reads a part of a buffer without copying it.

### 29.2 The program — `benchmarks/07_crc32_lz4_compress/algo.sr`

<!-- source: benchmarks/07_crc32_lz4_compress/algo.sr -->

### 29.3 The C

- **`crc32_bytes_range` calls the runtime**, which has one CRC-32 for every program. It multiplies 16 bytes at a time where the processor can do that, and looks up eight bytes at a time in tables elsewhere.
- **The inner loop over 64 bytes becomes one vector copy.** Both of its checks stand in front of it.
- **The array is a block of 36,864 bytes**, filled with zeros by the system.

### 29.4 The checksum

`CHECKSUM=5987620402`

It is the sum of the two CRC values and a number below 1,000 from the loop with the random numbers. CRC-32 is a standard, so you can check both values with any other tool that computes it.

---

## 30. 08_ecs_simulation

### 30.1 The problem and its data

2,000 things move in a field of 600 × 600 for 20 steps. Each step moves everything and turns around whatever left the field; sorts all things into cells of size 10; and takes one point from each thing that has more than three others within a distance of 2. To find them it looks only at the nine cells around a thing.

Each property has an array of its own: `px`, `py`, `vx`, `vy` and `hp`. In every step the positions are copied in the order of their cells to `sx` and `sy`; `first[c]` says where cell `c` begins. The things of three cells in a row then stand next to each other, and 16 of them are compared at once. The arrays have 16 places to spare for the last group.

### 30.2 The program — `benchmarks/08_ecs_simulation/algo.sr`

<!-- source: benchmarks/08_ecs_simulation/algo.sr -->

### 30.3 The C

- **`if … { 1 } else { 0 }` becomes a comparison without a jump**, and the loop over 16 things becomes a few vector instructions.
- **`first[cells[i] + 1]` keeps its checks**: which cell a thing is in is only known when the program runs. The loops over `it` have theirs in front.
- **`order[at], sx[at], sy[at] = i, px[i], py[i]`** reads all values on the right before it writes the first one on the left.
- **`i_min` and `i_max` are marked `[[unsequenced]]`** and always inlined, although the program does not ask for it. The compiler sees that they only compute with their arguments.
- **Nothing is allocated in a step.** The arrays are made once.

### 30.4 The checksum

`CHECKSUM=11972521`

It adds the points of all things and their positions, multiplied by ten and rounded down. An error in the search for neighbours changes the points, and an error in the movement changes the positions.

---

## 31. 09_matmul_tiled

### 31.1 The problem and its data

Multiply two matrices of 256 × 256 floats. The result is one number: the square root of the sum of the squares of all elements.

A matrix is one flat array of 65,536 floats, row after row; the element in row `i` and column `j` is at `i * N + j`. The program goes through `b` in tiles of 32 × 32. The rows of a tile lie 2 KiB apart, and places at such distances share a few lines of the cache and push each other out. So each tile is copied to a place of its own first.

### 31.2 The program — `benchmarks/09_matmul_tiled/algo.sr`

<!-- source: benchmarks/09_matmul_tiled/algo.sr -->

### 31.3 The C

- **`tile` and `sum` are arrays in the stack frame**, as they are small and never leave `main`.
- **The loops with 32 rounds become vector instructions.** The checks for `c[col + it]` and `tile[k * TILE + it]` are two comparisons before the loop.
- **`aik` is a local `double`.** It is read once per round of the middle loop.
- **A product and a sum stay two roundings**, as in every program (`-ffp-contract=off`). So the checksum is the same on processors that could do both in one step.

### 31.4 The checksum

`CHECKSUM=16065614`

It is the square root, multiplied by 1,000 and rounded down. A wrong index changes it.

---

## 32. 10_sha256_merkle_tree

### 32.1 The problem and its data

Build a hash tree over 1,024 leaves with SHA-256. A leaf is the hash of a message of 64 bytes. Each node above is the hash of its two children, 32 + 32 bytes. The levels have 1,024, 512, 256 … nodes, down to one root. That makes 2,047 hashes. SHA-256 adds a second block of 64 bytes to a message of 64 bytes, so each hash works through two blocks.

All hashes of a level stand in one `[u8]`, one after the other. Two neighbours are then already the message for the node above them, and the next level can go over the beginning of the same buffer.

### 32.2 The program — `benchmarks/10_sha256_merkle_tree/algo.sr`

<!-- source: benchmarks/10_sha256_merkle_tree/algo.sr -->

### 32.3 The C

- **`sha2_256_range(level, from, to)` reads the message where it stands.** The runtime does the hashing, with the instructions of the processor for SHA-256 where it has them.
- **`level` is read and changed in one statement.** The hash is a value of its own that is finished before `bytes_copy_range` writes, so no part of the message is overwritten too early.
- **`bytes_copy_range` is a loop in `std.core.bytes`.** With 32 bytes it becomes one load and one store.
- **Each hash is a small block** that is released at the end of the round. The tree needs no other memory than the one buffer.

### 32.4 The checksum

`CHECKSUM=4258982549689610983`

It folds the 32 numbers of the root into one integer. SHA-256 is a standard, so any other implementation must arrive at the same root. A single wrong bit in any leaf changes it.
