#!/usr/bin/env bash
# Run every test block through the C23 backend and list the files that differ from the VM.
# Usage: scripts/native_parity.sh [path…]   (SUPER=path/to/super, JOBS=n)
set -u
cd "$(dirname "$0")/.."
export SUPER="${SUPER:-target/release/super}" SUPER_STD="$PWD/stdlib" SUPER_TEST_KEEP_GOING=1
[ $# -gt 0 ] || set -- stdlib examples pods
find "$@" -name '*.sr' ! -name '*.law.sr' ! -name '*.proof.sr' ! -path '*/target/*' -print0 |
  xargs -0 -P "${JOBS:-$(nproc)}" -I{} sh -c '
    out=$(timeout 300 "$SUPER" test --native "$1" 2>&1 </dev/null); rc=$?
    [ $rc = 0 ] && exit 0
    printf "== %s (exit %s)\n%s\n" "$1" "$rc" "$(printf "%s" "$out" | head -40)"
    exit 1' _ {}
status=$?
[ $status = 0 ] && echo "native parity: every test file passes"
exit $status
