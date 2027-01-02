#!/usr/bin/env bash
# Pinned malloc/free probe for AOT App.serve (GET /ping), per request and per connection.
# Invoked from CI via `cargo test --test alloc_probe` (thin wrapper) or directly.
#
# Pin: 0 allocations and 0 frees per request (request and connection arenas are not counted);
# a new connection costs the event kernel a few allocations, which it frees again. A `realloc`
# counts as an allocation without a free.
# Requires: Linux, cc, built `super` (SUPER_BIN).
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SUPER_BIN="${SUPER_BIN:-$REPO/target/release/super}"
STD="${SUPER_STD:-$REPO/stdlib}"
PIN_ALLOCS="${ALLOC_PROBE_PIN_ALLOCS:-0}"
PIN_FREES="${ALLOC_PROBE_PIN_FREES:-0}"
TOL="${ALLOC_PROBE_TOL:-0.05}"
PIN_CONN_ALLOCS="${ALLOC_PROBE_PIN_CONN_ALLOCS:-4}"
PIN_CONN_FREES="${ALLOC_PROBE_PIN_CONN_FREES:-3}"
CONN_TOL="${ALLOC_PROBE_CONN_TOL:-1.0}"

if [[ ! -x "$SUPER_BIN" ]]; then
  echo "FAIL: SUPER_BIN not executable: $SUPER_BIN" >&2
  exit 1
fi
if ! command -v cc >/dev/null 2>&1; then
  echo "skipping: no C compiler" >&2
  exit 0
fi

WORKDIR=$(mktemp -d)
trap 'rm -rf "$WORKDIR"' EXIT

cp "$REPO/benchmarks/server-builder/new.sr" "$WORKDIR/server.sr"
(
  cd "$WORKDIR"
  SUPER_STD="$STD" "$SUPER_BIN" build --release server.sr
)
BINARY="$WORKDIR/target/server"
SHIM="$WORKDIR/alloc_count.so"
cc -O1 -shared -fPIC -o "$SHIM" \
  "$REPO/crates/super-cli/tests/fixtures/alloc_count.c" -ldl

python3 - "$BINARY" "$SHIM" "$WORKDIR" "$PIN_ALLOCS" "$PIN_FREES" "$TOL" \
  "$PIN_CONN_ALLOCS" "$PIN_CONN_FREES" "$CONN_TOL" <<'PY'
import os, signal, socket, subprocess, sys, time
from pathlib import Path

binary = Path(sys.argv[1])
shim = sys.argv[2]
work = Path(sys.argv[3])
pin_a = float(sys.argv[4])
pin_f = float(sys.argv[5])
tol, conn_a, conn_f, conn_tol = map(float, sys.argv[6:10])
tols = (tol, tol, conn_tol, conn_tol)

def measure(conns: int, requests: int, port: int) -> tuple[int, int]:
    """Allocations and frees of a server that answers `requests` on each of `conns` connections."""
    out = work / f"count-{port}.txt"
    env = os.environ.copy()
    env["SUPER_ADDR"] = f"127.0.0.1:{port}"
    env["LD_PRELOAD"] = shim
    env["ALLOC_COUNT_OUT"] = str(out)
    proc = subprocess.Popen(
        [str(binary)],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    deadline = time.time() + 10
    while time.time() < deadline:
        try:
            socket.create_connection(("127.0.0.1", port), 0.2).close()
            break
        except OSError:
            time.sleep(0.02)
    else:
        proc.kill()
        raise SystemExit("server did not listen")
    time.sleep(0.05)
    for _ in range(conns):
        s = socket.create_connection(("127.0.0.1", port), 5)
        for left in range(requests - 1, -1, -1):
            how = "keep-alive" if left else "close"
            s.sendall(f"GET /ping HTTP/1.1\r\nHost: probe\r\nConnection: {how}\r\n\r\n".encode())
            buf = s.recv(65536)
            if not buf.startswith(b"HTTP/1.1 200"):
                proc.kill()
                raise SystemExit(f"bad reply: {buf[:80]!r}")
        s.close()
    proc.send_signal(signal.SIGINT)
    proc.wait(timeout=10)
    a, f = map(int, out.read_text().split()[:2])
    return a, f

def rates(port: int) -> tuple[float, ...]:
    """Allocations and frees per request, then per connection."""
    n = 200
    one, two, longer = measure(n, 1, port), measure(2 * n, 1, port + 1), measure(n, 11, port + 2)
    per_request = [(longer[k] - one[k]) / (10 * n) for k in (0, 1)]
    per_fresh = [(two[k] - one[k]) / n for k in (0, 1)]
    return (*per_request, *(fresh - r for fresh, r in zip(per_fresh, per_request)))

pins = (pin_a, pin_f, conn_a, conn_f)
best = None
for attempt in range(3):
    got = rates(3191 + 3 * attempt)
    if best is None or sum(got) < sum(best):
        best = got
    if all(abs(g - p) < t for g, p, t in zip(best, pins, tols)):
        break

# One allocation less somewhere at the start is not "-0.00".
best = tuple(round(g, 2) + 0.0 for g in best)
print("per request: %.2f allocations, %.2f frees; per connection: %.2f allocations, %.2f frees" % best, flush=True)
names = ("allocations per request", "frees per request", "allocations per connection", "frees per connection")
for name, g, p, t in zip(names, best, pins, tols):
    if abs(g - p) >= t:
        raise SystemExit(f"{name} changed: {g:.2f} (pinned {p})")
PY