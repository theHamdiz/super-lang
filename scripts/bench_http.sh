#!/usr/bin/env bash
# HTTP benchmark: latency and throughput at several connection counts, connections held open at
# once, and latency beside slow clients; plain and TLS, one worker and several.
#
#   scripts/bench_http.sh                       # the VM (`super run`)
#   HTTP_BENCH_SERVER=./my-server scripts/bench_http.sh
#                                               # a native build of scripts/bench_http_server.sr
#   HTTP_BENCH_ROWS="closed hold" WORKERS=4 SECONDS_EACH=5 scripts/bench_http.sh
#
# Prints a Markdown table. Needs: cargo, openssl (for the TLS rows). Everything runs on this
# machine over loopback, so the load generator competes with the server for the CPU.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
WORKERS="${WORKERS:-8}"
SECONDS_EACH="${SECONDS_EACH:-8}"
HOLD="${HOLD:-10000 20000 50000}"
ROWS="${HTTP_BENCH_ROWS:-closed rate slow hold}"
SUPER="${SUPER_BIN:-$REPO/target/release/super}"
LOAD="$REPO/target/release/examples/http_load"
export SUPER_STD="${SUPER_STD:-$REPO/stdlib}"

cd "$REPO"
[[ -n "${SUPER_BIN:-}" || -n "${HTTP_BENCH_SERVER:-}" ]] || cargo build -q --release -p super-cli -p super-rt
cargo build -q --release -p super-host --example http_load

# Both ends need a descriptor per connection. Raising the soft limit needs no privilege.
ulimit -n "$(ulimit -Hn)" 2>/dev/null || true

WORK="$(mktemp -d)"
SERVER=""
stop_server() {
  [[ -z "$SERVER" ]] || { kill -TERM "$SERVER" 2>/dev/null || true; wait "$SERVER" 2>/dev/null || true; }
  SERVER=""
}
trap 'stop_server; rm -rf "$WORK"' EXIT

req() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 "$@" 2>/dev/null; }
TLS_OK=1
req -subj "/CN=bench ca" -keyout "$WORK/ca.key" -out "$WORK/ca.pem" &&
  req -subj "/CN=bench" -addext "subjectAltName=DNS:localhost" -addext "basicConstraints=critical,CA:FALSE" \
    -CA "$WORK/ca.pem" -CAkey "$WORK/ca.key" -keyout "$WORK/key.pem" -out "$WORK/cert.pem" || TLS_OK=0

# start_server NAME [option…]: sets ADDR; fails when this server cannot do it.
start_server() {
  local port
  port="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
  ADDR="127.0.0.1:$port"
  if [[ -n "${HTTP_BENCH_SERVER:-}" ]]; then
    "$HTTP_BENCH_SERVER" "$ADDR" "$@" >"$WORK/log" 2>&1 </dev/null &
  else
    "$SUPER" run scripts/bench_http_server.sr -- "$ADDR" "$@" >"$WORK/log" 2>&1 </dev/null &
  fi
  SERVER=$!
  for _ in $(seq 600); do
    if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
      # Workers start one after another.
      sleep 3
      return 0
    fi
    kill -0 "$SERVER" 2>/dev/null || break
    sleep 0.1
  done
  echo "| $* | not available here: $(tail -1 "$WORK/log") |" >&2
  SERVER=""
  return 1
}

# Resident memory of the server and its workers, in MB.
memory() {
  local pids="$SERVER $(pgrep -P "$SERVER" | tr '\n' ' ')" kb=0 p
  for p in $pids; do
    kb=$((kb + $(awk '/^VmRSS/ {print $2}' "/proc/$p/status" 2>/dev/null || echo 0)))
  done
  echo $((kb / 1024))
}

field() { sed -n "s/.*\b$1=\([^ ]*\).*/\1/p" <<<"$LINE"; }

row() { # row SETUP TEST load-options…
  local setup="$1" test="$2"
  shift 2
  LINE="$("$LOAD" "$ADDR" "${TLS_ARGS[@]}" "$@")"
  echo "| $setup | $test | $(field rps) | $(field p50) | $(field p90) | $(field p99) | $(field p99.9) | $(field max) | $(field failed) |"
}

echo "| Setup | Test | Requests/s | p50 ms | p90 ms | p99 ms | p99.9 ms | max ms | failed |"
echo "|---|---|--:|--:|--:|--:|--:|--:|--:|"
HELD=""
for workers in 1 "$WORKERS"; do
  for scheme in http https; do
    options=("workers=$workers" "connections=200000")
    TLS_ARGS=()
    if [[ $scheme == https ]]; then
      [[ $TLS_OK == 1 ]] || continue
      options+=("cert=$WORK/cert.pem" "key=$WORK/key.pem")
      TLS_ARGS=(--tls localhost --ca "$WORK/ca.pem")
    fi
    setup="$scheme, $workers worker$([[ $workers == 1 ]] || echo s)"
    start_server "${options[@]}" || continue
    best=0
    for n in 1 16 64 256 1024; do
      [[ $ROWS == *closed* ]] || break
      row "$setup" "$n connections, as fast as possible" --connections "$n" --seconds "$SECONDS_EACH"
      ((best >= $(field rps))) || best=$(field rps)
    done
    if [[ $ROWS == *rate* || $ROWS == *slow* ]] && ((best == 0)); then
      LINE="$("$LOAD" "$ADDR" "${TLS_ARGS[@]}" --connections 64 --seconds 3)"
      best=$(field rps)
    fi
    if [[ $ROWS == *rate* ]]; then
      for share in 25 50 75; do
        rate=$((best * share / 100))
        row "$setup" "$rate requests/s, fixed ($share % of the best)" --mode rate --rate "$rate" --connections 64 --seconds "$SECONDS_EACH"
      done
    fi
    if [[ $ROWS == *slow* ]]; then
      rate=$((best / 4))
      row "$setup" "$rate requests/s, fixed, beside 1000 dribbling and 200 non-reading clients" \
        --mode rate --rate "$rate" --connections 64 --seconds "$SECONDS_EACH" --dribble 1000 --unread 200
    fi
    if [[ $ROWS == *hold* ]]; then
      for n in $HOLD; do
        before=$(memory)
        # About 28000 ports per source address, and those of earlier rows stay taken for a minute.
        LINE="$("$LOAD" "$ADDR" "${TLS_ARGS[@]}" --mode hold --connections "$n" --threads 8 --sources $((n / 4000 + 1)) & load=$!
          peak=0
          while kill -0 $load 2>/dev/null; do m=$(memory); ((m <= peak)) || peak=$m; sleep 0.3; done
          echo "peak=$peak")"
        LINE="${LINE//$'\n'/ }"
        HELD+="| $setup | $n | $(field connected) | $(field held) | $(field connect_s) | $(field rps) | $(field p50) | $(field p99) | $(field failed) | $before → $(field peak) |"$'\n'
      done
    fi
    stop_server
  done
done
if [[ -n "$HELD" ]]; then
  echo
  echo "| Setup | Connections opened | connected | served twice each | time to open s | Requests/s | p50 ms | p99 ms | failed | server memory MB |"
  echo "|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|"
  echo -n "$HELD"
fi
