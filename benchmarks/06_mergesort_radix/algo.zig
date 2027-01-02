// 06_mergesort — top-down merge sort of 50000 u64, verify + checksum
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const N = 50_000;

/// Merges the sorted halves of `a` from both ends at once: `i` counts the values that the front took from
/// the left half, `j` those that the back took from the right one. No half can run out before the middle,
/// and there is no branch on a value.
fn merge(a: []const u64, out: []u64) void {
    const left = a[0 .. a.len / 2];
    const right = a[a.len / 2 ..];
    var i: usize = 0;
    var j: usize = 0;
    for (0..left.len) |k| {
        const x = left[i];
        const y = right[k - i];
        out[k] = @min(x, y);
        i += @intFromBool(x <= y);
        const u = left[left.len - 1 - k + j];
        const v = right[right.len - 1 - j];
        out[a.len - 1 - k] = @max(u, v);
        j += @intFromBool(u <= v);
    }
    if (a.len % 2 == 1) out[left.len] = if (i < j) left[i] else right[left.len - i];
}

/// Sorts `a` into `out`, which is `a` itself or `other`. The halves are sorted into the opposite one.
fn mergesort(a: []u64, other: []u64, out: []u64) void {
    const n = a.len;
    const half = n / 2;
    if (n <= 3) {
        const low = @min(a[0], a[half]);
        const high = @max(a[0], a[half]);
        const mid = @min(high, a[n - 1]);
        const top = @max(high, a[n - 1]);
        out[n - 1] = top;
        out[half] = if (n < 3) top else @max(low, mid);
        out[0] = @min(low, mid);
        return;
    }
    const from = if (out.ptr == a.ptr) other else a;
    mergesort(a[0..half], other[0..half], from[0..half]);
    mergesort(a[half..], other[half..], from[half..]);
    merge(from, out);
}

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

var values: [N]u64 = undefined;
var spare: [N]u64 = undefined;

pub fn main() !void {
    var rng: u64 = 395799;
    for (&values) |*v| {
        rng = (rng *% 1103515245 +% 12345) % 2147483648;
        v.* = rng & 0xffff_ffff;
    }
    mergesort(&values, &spare, &values);
    var cs: i64 = 0;
    for (&values) |v| {
        cs ^= @as(i64, @intCast(v & 0xffff_ffff));
        cs = cs *% 131 +% @as(i64, @intCast(v >> 32));
    }
    const ok = std.sort.isSorted(u64, &values, {}, std.sort.asc(u64));
    try emit(cs ^ @intFromBool(ok));
}
