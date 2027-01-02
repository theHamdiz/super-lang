//! 06_mergesort — top-down merge sort of 50000 u64, verify + checksum
const N: usize = 50_000;

/// Merges the sorted halves of `a` from both ends at once: `i` counts the values that the front took from
/// the left half, `j` those that the back took from the right one. No half can run out before the middle,
/// and there is no branch on a value.
fn merge(a: &[u64], out: &mut [u64]) {
    let (left, right) = a.split_at(a.len() / 2);
    let (front, back) = out.split_at_mut(left.len());
    let (mut i, mut j) = (0, 0);
    for (k, (first, last)) in front.iter_mut().zip(back.iter_mut().rev()).enumerate() {
        // SAFETY: at most k values were taken from either side of a half, and k < left.len() <= right.len().
        let (x, y, u, v) = unsafe {
            (
                *left.get_unchecked(i),
                *right.get_unchecked(k - i),
                *left.get_unchecked(left.len() - 1 - k + j),
                *right.get_unchecked(right.len() - 1 - j),
            )
        };
        *first = x.min(y);
        i += (x <= y) as usize;
        *last = u.max(v);
        j += (u <= v) as usize;
    }
    if a.len() % 2 == 1 {
        back[0] = if i < j { left[i] } else { right[left.len() - i] };
    }
}

/// Sorts `a` into itself, or into `other` when `into_other`. The halves are sorted into the opposite one.
fn mergesort(a: &mut [u64], other: &mut [u64], into_other: bool) {
    let (n, half) = (a.len(), a.len() / 2);
    if n <= 3 {
        let (low, high) = (a[0].min(a[half]), a[0].max(a[half]));
        let (mid, top) = (high.min(a[n - 1]), high.max(a[n - 1]));
        let out = if into_other { other } else { a };
        out[n - 1] = top;
        out[half] = if n < 3 { top } else { low.max(mid) };
        out[0] = low.min(mid);
        return;
    }
    mergesort(&mut a[..half], &mut other[..half], !into_other);
    mergesort(&mut a[half..], &mut other[half..], !into_other);
    if into_other { merge(a, other) } else { merge(other, a) }
}

fn main() {
    let mut rng: u64 = 395799;
    let mut a: Vec<u64> = (0..N)
        .map(|_| {
            rng = (rng.wrapping_mul(1103515245).wrapping_add(12345)) % 2147483648;
            rng & 0xffff_ffff
        })
        .collect();
    let mut other = vec![0u64; N];
    mergesort(&mut a, &mut other, false);
    let mut cs: i64 = 0;
    for &v in &a {
        cs ^= (v & 0xffff_ffff) as i64;
        cs = cs.wrapping_mul(131).wrapping_add((v >> 32) as i64);
    }
    println!("CHECKSUM={}", cs ^ i64::from(a.is_sorted()));
}
