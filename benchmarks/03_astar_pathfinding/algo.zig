// 03_astar — 64×64 grid, 40 queries, binary min-heap (lazy duplicates, as in C)
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const S = 64;
const CELLS = S * S;
const QUERIES = 40;
/// The grid has a border of walls, so that a step never leaves it.
const W = S + 2;
const AREA = W * W;

const Lcg = struct {
    s: u64,
    fn cell(self: *Lcg) u32 {
        self.s = (self.s *% 1103515245 +% 12345) % 2147483648;
        return @intCast(self.s % CELLS);
    }
};

/// The cost of a wall is 0 from the start: no path is shorter.
var fresh: [AREA]u16 = @splat(0);
var cost: [AREA]u16 = undefined;
/// The open cells, nearest first. An entry is priority * AREA + place.
var heap: [CELLS]u32 = undefined;
var len: u32 = 0;

fn push(entry: u32) void {
    var i = len;
    len += 1;
    while (i > 0 and heap[(i - 1) / 2] > entry) {
        heap[i] = heap[(i - 1) / 2];
        i = (i - 1) / 2;
    }
    heap[i] = entry;
}

fn pop() u32 {
    const top = heap[0];
    len -= 1;
    const last = heap[len];
    var i: u32 = 0;
    var child: u32 = 1;
    while (child < len) {
        // For the last child the other one is `last` itself.
        child += @intFromBool(heap[child + 1] < heap[child]);
        if (heap[child] >= last) break;
        heap[i] = heap[child];
        i = child;
        child = 2 * child + 1;
    }
    heap[i] = last;
    return top;
}

fn place(cell: u32) u32 {
    return (cell / S + 1) * W + cell % S + 1;
}

fn distance(a: u32, b: u32) u32 {
    const across = @max(a % W, b % W) - @min(a % W, b % W);
    return across + @max(a / W, b / W) - @min(a / W, b / W);
}

fn astar(start: u32, goal: u32) i64 {
    cost = fresh;
    len = 0;
    cost[start] = 0;
    push(distance(start, goal) * AREA + start);
    while (len > 0) {
        const cur = pop() % AREA;
        if (cur == goal) return cost[cur];
        const steps = cost[cur] + 1;
        for ([_]u32{ cur + 1, cur - 1, cur + W, cur - W }) |next| {
            if (steps < cost[next]) {
                cost[next] = steps;
                push((steps + distance(next, goal)) * AREA + next);
            }
        }
    }
    return -1;
}

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

pub fn main() !void {
    var rng = Lcg{ .s = 10846167 };
    for (0..CELLS) |cell| fresh[place(@intCast(cell))] = std.math.maxInt(u16);
    for (0..CELLS / 5) |_| {
        const cell = rng.cell();
        if (cell != 0 and cell != CELLS - 1) fresh[place(cell)] = 0;
    }
    var cs: i64 = 0;
    for (0..QUERIES) |_| {
        var a = rng.cell();
        var b = rng.cell();
        while (fresh[place(a)] == 0) a = rng.cell();
        while (fresh[place(b)] == 0) b = rng.cell();
        cs += astar(place(a), place(b));
    }
    try emit(cs);
}
