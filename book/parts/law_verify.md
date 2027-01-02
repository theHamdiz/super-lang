## Laws and proofs

A test says what one call returns. A **law** says what every call returns, and `super verify` tries to show that this is so. Take a program `bank.sr`:

```super
// bank.sr
+Account = {
    id: i64
    balance: i64
}

+transfer(@src: Account, @dst: Account, amount: i64) : bool {
    if amount < 0 || src.balance < amount { return false }
    src.balance -= amount
    dst.balance += amount
    true
}
```

Its laws are in `bank.law.sr` beside it. `super verify` finds that file by itself, and the laws can use everything that `bank.sr` can use, its private names too, without a `use`:

```super
// bank.law.sr, next to bank.sr
#law("a transfer neither creates nor destroys money")
transfer_keeps_total(src: Account, dst: Account, amount: i64) {
    from, to = src, dst
    transfer(@from, @to, amount)
    #assert(from.balance + to.balance == src.balance + dst.balance)
}

#law("an empty account cannot pay")
empty_cannot_pay() {
    from, to = Account{id: 1, balance: 0}, Account{id: 2, balance: 5}
    #assert(!transfer(@from, @to, 1))
}

#law("a text in brackets is two bytes longer")
brackets_add_two(s: str) {
    #assert(len("[{s}]") == len(s) + 2)
}
```

A law is a function whose parameters stand for all values of their types. Every `#assert` that it reaches must hold.

```text
proved    transfer_keeps_total — holds for all inputs: the negation is unsatisfiable
checked   empty_cannot_pay — executed; 1 assertion(s) held
bounded   brackets_add_two — holds for all inputs with ASCII texts of up to 4 characters; beyond that, held on 256 of 256 samples (s: str); not proved because it depends on text built from an input, which has no bitvector encoding
super verify: 1 proved, 1 checked, 1 bounded, 0 tested, 0 falsified, 0 unproved (3 laws, 0 proofs, solver auto)
```

### The six outcomes

| Outcome | What it tells you |
|---|---|
| `proved` | The law holds for all inputs |
| `checked` | The law has no parameters. It ran once, and its assertions held. If it asks the clock or for random bytes, it is `tested` |
| `bounded` | The law holds for all inputs up to a size, which the report names. Larger ones were only tried |
| `tested` | The law held for the inputs that were tried. This is evidence, not a proof |
| `falsified` | It does not hold. The report prints inputs that break it (**E0502**) |
| `unproved` | Nothing is known, and the report says why (**E0503**) |

With one of the last two, the command ends with status 1. With `--require-proved`, `bounded` and `tested` are not enough either.

Say somebody writes `src.balance + 1 < amount` in `transfer`, so that an account can go below zero. The total is still right, but the second law notices:

```text
falsified empty_cannot_pay — law `empty_cannot_pay` falsified (E0502); assertion failed: 12:5; #assert(!transfer(@from, @to, 1)); !transfer(@from, @to, 1) = false
```

`super verify` first runs the law with unknown inputs and tries to show that no input breaks an assertion. This works for integers, floats, `bool` and raw bytes, and for structs, sum types and arrays of a known length made of them. For each number it keeps track of what is known: the smallest and the largest value, single bits, a remainder. Often that is enough to rule a mistake out, or to find an input that shows it. Only when it is not does a solver search bit by bit. Arrays and texts can have any length, so it does the same for all of them up to four elements or ASCII characters. Most mistakes show with short ones. Beyond that, and for calls of the runtime that it cannot look into, the law runs in the VM with inputs made up for the purpose: 256 that meet its conditions. They can be of every type that holds data, also lists, maps and trees.

If that is all there is to say, one more step follows: the law runs on *every* input of a small domain, as large as there is time for. No solver can look into a digest, but this law can be run:

```super
use std.sec.hash

#law("texts with the same digest are the same text")
digest_tells_texts_apart(a: str, b: str) {
    #assert((blake3_hex(a) == blake3_hex(b)) == (a == b))
}
```

```text
bounded   digest_tells_texts_apart — holds for all 609961 inputs with texts of up to 4 of the characters "a0 \"é": each of them was run; beyond that, held on 256 of 256 samples (a: str, b: str); not proved because at length 1, `sys_blake3` is applied to an input
```

Laws about floats stop before this step, since a few floats say nothing about those between them, and so do laws that ask for the clock or for random bytes. In all cases the law runs the code of your program, with the same rules: integers wrap around, and a division by zero or an index out of range is a failure.

A condition narrows a law down. Inputs that do not meet it are not part of the law:

```super
#law("halving and doubling an even number gives it back")
half_twice(n: i64) {
    ensure n % 2 == 0 else { return }
    #assert((n / 2) * 2 == n)
}
```

A parameter whose type has a condition (chapter 15) brings it along. A law about a `Month` is a law about the numbers from 1 to 12, and needs no `ensure` for that.

### Loops

A loop may take any number of rounds, and nobody can try them all. So say what is true in *every* round. `#invariant` is a line in the body of the loop, and its condition holds whenever a round gets there:

```super
square(n: i64) : i64 {
    sum = 0
    odd = 1
    for i in 0..n {
        #invariant(sum == i * i && odd == 2 * i + 1)
        sum += odd
        odd += 2
    }
    sum
}

#law("the first n odd numbers add up to n * n")
odd_numbers_make_squares(n: i64) {
    ensure n >= 0 else { return }
    #assert(square(n) == n * n)
}
```

```text
proved    odd_numbers_make_squares — holds for all inputs: the negation is unsatisfiable
```

`super verify` shows two things: the condition holds in the first round, and if it holds in one round, it holds in the next. So it holds in all of them, and behind the loop as well, where `i` has reached `n`. What the loop changes is unknown there except for what you say about it: without `odd == 2 * i + 1` nothing would tell what is added to `sum`.

A `for` over a range ends by itself. For any other loop, name a number that becomes less in every round and never goes below zero. Then the loop cannot go on forever:

```super
gcd(a: i64, b: i64) : i64 {
    x, y = a, b
    while y != 0 {
        #invariant(x > 0 && y >= 0)
        #decreases(y)
        rest = x % y
        x = y
        y = rest
    }
    x
}

#law("the greatest common divisor is above zero")
gcd_is_positive(a: i64, b: i64) {
    ensure a > 0 && b >= 0 else { return }
    #assert(gcd(a, b) > 0)
}
```

If a claim is wrong, you get the numbers for which it is:

```text
falsified odd_numbers_make_squares — law `odd_numbers_make_squares` falsified (E0502); counterexample: n=1; panicked: `#invariant(sum == i * i + 1 && odd == 2 * i + 1)` is false
```

If it is right but says too little, the law is no more than `tested` or `bounded`, and the report says that what the loop says about its rounds is not enough. A claim can never make a false law pass.

A program does without these lines. They are checked for mistakes when it is compiled, and are not in it. That is why they may only look at values. This is an error:

```text
error[E0001]: `#invariant` changes a variable
```

So is a `return` or a `break` in a claim, and a variable that the claim changes for itself: put such a calculation into a function and call it. And if a claim calls a function that changes a `state`, `super verify` refuses the law, because the program without the claim would do something else. The same holds for the contracts below.

### Contracts

Often the law is about one function: what it expects, and what it promises. Then you can write it on the function itself:

```super
+Account = {
    id: i64
    balance: i64 = 0

    #requires(amount > 0 && amount <= self.balance)
    #ensures(self.balance == old_self.balance - amount)
    #ensures(result == self.balance)
    withdraw(@self, amount: i64) : i64 {
        self.balance -= amount
        self.balance
    }
}

#requires(low <= high)
#ensures(result >= low && result <= high)
+limit(x: i64, low: i64, high: i64) : i64 {
    if x < low { return low }
    if x > high { return high }
    x
}

#ensures(result >= 0 && result <= 100)
percent(part: i64, whole: i64) : i64 {
    if whole == 0 { return 0 }
    limit(part * 100 / whole, 0, 100)
}
```

`result` is what the function returns. For a parameter with `@`, its name is the value after the call, and `old_` in front of it gives the value before.

`super verify` turns every `#ensures` into a law:

```text
proved    Account.withdraw.contract — holds for all inputs, by rewriting
proved    limit.contract — holds for all inputs: the negation is unsatisfiable
proved    percent.contract — holds for all inputs: the negation is unsatisfiable
```

`#requires` is a duty of the caller. It is checked at every call, also in a release build:

```text
error: panic: withdraw: requires(amount > 0 && amount <= self.balance) is false
```

A panic is a failure in a law as well. If `percent` could call `limit` with its limits the wrong way round, `percent.contract` would be `falsified`, with the numbers that lead there. So the checks at run time stay as a safety net, and the contracts of the callers show that they never strike.

`#ensures` costs nothing when the program runs. It is not checked then.

Often there is nothing special to promise except that the function returns at all. That is `#never_panics`:

```super
#requires(len(xs) > 0)
#never_panics
+average(xs: [i64]) : i64 => xs.sum() / len(xs)

#never_panics
+first(xs: [i64]) : i64 => xs[0]
```

```text
$ super verify average.sr
bounded   average.contract — holds for all inputs with arrays of up to 4 elements; …
falsified first.contract — law `first.contract` falsified (E0502); counterexample: xs=[]; panicked: index 0 is out of bounds for length 0
```

Division by zero, an index outside of the list, `panic` and a recursion without an end all count. Samples alone are not enough for this one: a law that only ends as `tested` fails.

### Limits for memory

`#memory(limit)` states how many bytes a call may have in use at once, above what was there when it began. The limit may depend on the arguments:

```super
#memory(16 * len(xs) + 256)
+doubled(xs: [i64]) : [i64] {
    out = []
    for xs { @out.push(it * 2) }
    out
}

#memory(1024)
+report(xs: [i64]) : i64 {
    text = ""
    for xs { text += "{it}, " }
    len(text)
}

+main() {
    print(doubled([1, 2, 3]))
    print(report((0..100_000).map(it)))
}
```

```text
$ super build --release mem.sr && ./target/mem
[2, 4, 6]
error: panic: report: `memory(1024)` is broken, bytes in use at once: 1191952
```

`doubled` keeps to its limit, and `report` collects a text that it could have counted piece by piece. A native program compares the bytes exactly. In the VM values take more room, so there a call is stopped at 128 times the limit. `super verify` does not prove these limits: `super test --native` is the place for them. How many bytes each kind of value takes is in `docs/MEMORY_MODEL.md`, and the tests of Super itself hold the compilers to these numbers.

On a function with type parameters, `#ensures` is decided for `i64`. For another type, write a law about it.

### Laws that can fail

A law guards only the functions that it calls. A law that repeats the code, or says `x == x`, passes whatever happens to the program. Useful laws are

- round trips: reading what was written gives the same value;
- sums and limits that must not change;
- known results, such as the published test values of a hash function;
- what happens with wrong input.

To see whether a law is any good, break the program on purpose, as above, and run it again.

### Proofs

When a law is too hard to decide in one step, a `#proof` gives intermediate steps. This one belongs to a law in `sums.law.sr`:

```super
// sums.law.sr
#law("the order of two numbers does not matter")
add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}
```

```super
// sums.proof.sr, next to sums.law.sr
#proof(add_comm)
prove_add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}
```

```text
$ super verify sums.law.sr
proved    add_comm — holds for all inputs, by rewriting [1 lemma(s)]
```

Every `#assert` in a proof must be proved itself. Then the law may use it. The law is still checked, so a wrong proof cannot make a false law pass.

Laws are in files that end in `.law.sr`, proofs in files that end in `.proof.sr`. The idea behind the two files is that people decide what must hold, and an assistant may write the proofs and the code. If `super verify` finds a counterexample, the code is wrong until a person decides that the law is.

### Every day

```bash
super verify                   # or: super v
super verify --require-proved
super verify --locked-laws     # on the build server
super verify --json            # for other programs
```

In a Pod, `super verify` writes a fingerprint of every law into `laws.lock`. With `--locked-laws` it writes nothing and fails when a law, or a helper function in the same law file, no longer matches. So nobody can weaken a law unnoticed. White space and comments may change.

`--timeout MS` limits the time for one law; without it, 10 seconds. Some laws that end as `tested` are proved when they get more: the outcomes that the documentation lists for the standard library were found with `--timeout 120000`. Several laws are decided at the same time; `--jobs N` sets how many. Those that print, read the input, open windows or start other programs wait for the others and run one at a time. In `Pod.toml`:

```toml
[verify]
require-on-release = true
```

makes `super build --release` and `super install` stop when a law fails.

Laws and proofs are only for `super verify`. They are not part of any program that you build.

### What a proof does not cover

`proved` relies on the compiler to bytecode, on the VM and on the verifier itself. `checked`, `bounded` and `tested` rely on the runtime functions that the law calls as well. No outcome says anything about the C compiler, or about floats in the `fast` profile. `SPECIFICATION.md`, section 7.1, has the full list.
