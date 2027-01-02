# 06_mergesort - top-down merge sort of 50000 uint64, verify + checksum
const N = 50_000

type Values = ptr UncheckedArray[uint64]

# Merges the sorted halves of `a` from both ends at once: `i` counts the values that the front took from
# the left half, `j` those that the back took from the right one. No half can run out before the middle,
# and there is no branch on a value.
proc merge(a, dest: Values; n: int) =
  let half = n div 2
  let right = cast[Values](addr a[half])
  var i, j = 0
  for k in 0..<half:
    let x = a[i]
    let y = right[k - i]
    dest[k] = min(x, y)
    i += int(x <= y)
    let u = a[half - 1 - k + j]
    let v = right[n - half - 1 - j]
    dest[n - 1 - k] = max(u, v)
    j += int(u <= v)
  if n mod 2 == 1: dest[half] = if i < j: a[i] else: right[half - i]

# Sorts `a` into `dest`, which is `a` itself or `other`. The halves are sorted into the opposite one.
proc mergesort(a, other, dest: Values; n: int) =
  let half = n div 2
  if n <= 3:
    let low = min(a[0], a[half])
    let high = max(a[0], a[half])
    let mid = min(high, a[n - 1])
    let top = max(high, a[n - 1])
    dest[n - 1] = top
    dest[half] = if n < 3: top else: max(low, mid)
    dest[0] = min(low, mid)
    return
  let source = if dest == a: other else: a
  template second(v: Values): Values = cast[Values](addr v[half])
  mergesort(a, other, source, half)
  mergesort(a.second, other.second, source.second, n - half)
  merge(source, dest, n)

proc main() =
  var a {.noinit, global.}, other {.noinit, global.}: array[N, uint64]
  var rng = 395799'u64
  for v in a.mitems:
    rng = (rng * 1103515245 + 12345) mod 2147483648'u64
    v = rng and 0xffffffff'u64
  let values = cast[Values](addr a)
  mergesort(values, cast[Values](addr other), values, N)
  var cs = 0
  var ok = 1
  for i, v in a:
    cs = cs xor int(v and 0xffffffff'u64)
    cs = cs *% 131 +% int(v shr 32)
    if i > 0 and v < a[i - 1]: ok = 0
  echo "CHECKSUM=", cs xor ok

main()
