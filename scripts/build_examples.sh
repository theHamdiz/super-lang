#!/usr/bin/env bash
# Build every example and benchmark program as a native release program. `super test` does not show what only a build finds.
set -euo pipefail
ROOT="$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)"
SUPER="${SUPER_BIN:-$ROOT/target/release/super}"
OUT="$(mktemp -d)"
trap 'rm -rf -- "$OUT"' EXIT
failed=0
for dir in "$ROOT"/examples/*/; do
  name="$(basename "$dir")"
  # A program of 325 KB that takes the C compiler minutes; `super check` covers it.
  if [[ "$name" == stress_c23_outline ]]; then continue; fi
  args=()
  if [[ ! -f "$dir/Pod.toml" ]]; then
    main="$(find "$dir" -name '*.sr' ! -name '*.law.sr' | sort | head -1)"
    [[ -n "$main" ]] || continue
    grep -qE '^\+?main\(' "$main" || continue
    args=("$main")
  fi
  if (cd "$dir" && "$SUPER" build --release "${args[@]}" -o "$OUT/$name") </dev/null >"$OUT/log" 2>&1; then
    echo "ok   $name"
  else
    echo "FAIL $name"
    tail -20 "$OUT/log"
    failed=1
  fi
done
for src in "$ROOT"/benchmarks/[0-9]*/algo.sr; do
  name="$(basename "$(dirname "$src")")"
  if "$SUPER" build --release "$src" -o "$OUT/$name" </dev/null >"$OUT/log" 2>&1; then
    echo "ok   $name"
  else
    echo "FAIL $name"
    tail -20 "$OUT/log"
    failed=1
  fi
done
exit "$failed"
