#!/usr/bin/env bash
# Build and run a program that needs the runtime library with an unpacked release bundle:
#   scripts/smoke_bundle.sh dist/super-<version>-<target>
set -euo pipefail

SUPER="$(cd "$1" && pwd)/bin/super"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cat > "$WORK/smoke.sr" <<'SR'
use std.db.sqlite

main() {
    db = Sqlite.memory() or err { panic "{err}" }
    db.exec("create table t (n integer); insert into t values (41), (1)") or err { panic "{err}" }
    total = db.value("select sum(n) from t", []) or err { panic "{err}" }
    print("total {total}")
}
SR
cd "$WORK"
unset SUPER_STD SUPER_RT_LIB SUPER_HOME
"$SUPER" build --release smoke.sr
test "$(./target/smoke)" = "total 42"
cat > plain.sr <<'SR'
main() {
    squares = [1, 2, 3, 4].map(it * it)
    print("sum {squares.sum()}")
}

test "a sum" { assert_eq([1, 2, 3].sum(), 6) }
SR
for profile in dev release size fast; do
    "$SUPER" build --profile "$profile" plain.sr
    test "$(./target/plain)" = "sum 30"
done
"$SUPER" test --native plain.sr
"$SUPER" run plain.sr
echo "OK: $1 builds and runs a program with the runtime library"
