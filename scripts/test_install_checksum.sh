#!/usr/bin/env bash
# Installer regression: corrupt archives must abort before extraction, and a good one must
# install the CLI, the runtime library and the standard library.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
for script in install.sh install.ps1; do
  cmp -s "$ROOT/$script" "$ROOT/docs/$script" || {
    echo "docs/$script is out of sync with $script"
    exit 1
  }
done
# shellcheck disable=SC2016 # the sed pattern matches a literal `${SUPER_VERSION:-…}`
VERSION="$(sed -n 's/^SUPER_VERSION="${SUPER_VERSION:-\(.*\)}"$/\1/p' "$ROOT/install.sh")"
[ -n "$VERSION" ] || { echo "install.sh has no default SUPER_VERSION"; exit 1; }
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin" "$WORK/home"

cat >"$WORK/bin/uname" <<'SH'
#!/bin/sh
case "${1:-}" in
  -s) echo Linux ;;
  -m) echo x86_64 ;;
  *) echo Linux ;;
esac
SH

cat >"$WORK/bin/curl" <<SH
#!/bin/sh
dest=
url=
while [ "\$#" -gt 0 ]; do
  case "\$1" in
    -o) dest=\$2; shift 2 ;;
    http*) url=\$1; shift ;;
    *) shift ;;
  esac
done
[ -n "\$dest" ] || exit 2
case "\$url" in
  */SHA256SUMS)
    printf '%064d  super-$VERSION-x86_64-unknown-linux-gnu.tar.gz\\n' 0 >"\$dest"
    ;;
  *)
    printf 'deliberately corrupt archive\\n' >"\$dest"
    ;;
esac
SH
chmod +x "$WORK/bin/uname" "$WORK/bin/curl"

set +e
output="$(
  PATH="$WORK/bin:$PATH" \
  HOME="$WORK/home" \
  SUPER_HOME="$WORK/home/.super" \
  SUPER_BOOTSTRAP_BASE_URL="https://example.invalid" \
  sh "$ROOT/install.sh" 2>&1
)"
status=$?
set -e

if [ "$status" -eq 0 ]; then
  echo "installer accepted a corrupt archive"
  exit 1
fi
case "$output" in
  *"checksum mismatch"*) ;;
  *)
    printf '%s\n' "$output"
    echo "installer did not fail at checksum verification"
    exit 1
    ;;
esac
test ! -e "$WORK/home/.super/bin/super"
echo "OK: corrupt installer checksum rejected"

NAME="super-$VERSION-x86_64-unknown-linux-gnu"
mkdir -p "$WORK/$NAME/bin" "$WORK/$NAME/lib/x86_64-unknown-linux-gnu" "$WORK/$NAME/stdlib"
printf '#!/bin/sh\necho stub\n' >"$WORK/$NAME/bin/super"
chmod +x "$WORK/$NAME/bin/super"
echo rt >"$WORK/$NAME/lib/x86_64-unknown-linux-gnu/libsuper_rt.a"
echo std >"$WORK/$NAME/stdlib/mod.sr"
tar -C "$WORK" -czf "$WORK/$NAME.tar.gz" "$NAME"
cat >"$WORK/bin/curl" <<SH
#!/bin/sh
dest=
url=
while [ "\$#" -gt 0 ]; do
  case "\$1" in
    -o) dest=\$2; shift 2 ;;
    http*) url=\$1; shift ;;
    *) shift ;;
  esac
done
case "\$url" in
  */SHA256SUMS) (cd "$WORK" && sha256sum "$NAME.tar.gz") >"\$dest" ;;
  *) cp "$WORK/$NAME.tar.gz" "\$dest" ;;
esac
SH
PATH="$WORK/bin:$PATH" HOME="$WORK/home" SHELL=/bin/sh SUPER_HOME="$WORK/home/.super" \
  SUPER_BOOTSTRAP_BASE_URL="https://example.invalid" sh "$ROOT/install.sh" >/dev/null
test -x "$WORK/home/.super/bin/super"
test -f "$WORK/home/.super/lib/x86_64-unknown-linux-gnu/libsuper_rt.a"
test -f "$WORK/home/.super/lib/stdlib/mod.sr"
echo "OK: installer places the CLI, the runtime library and the standard library"

# The tools for editors start without `super` on the PATH, also through a link.
ln -s "$WORK/home/.super/bin/super-lsp" "$WORK/lsp"
for tool in "$WORK/home/.super/bin/super-lsp" "$WORK/home/.super/bin/super-mcp" "$WORK/lsp"; do
  test "$(PATH=/usr/bin:/bin "$tool")" = stub
done
echo "OK: super-lsp and super-mcp find super beside them"

# The PATH of an earlier installation in another directory is replaced, the rest stays.
for shell in sh fish; do
  case "$shell" in
    fish) profile="$WORK/home/.config/fish/config.fish" ;;
    *) profile="$WORK/home/.profile" ;;
  esac
  mkdir -p "$(dirname "$profile")"
  printf 'before\n\n# >>> super path >>>\nold /gone/bin\n# <<< super path <<<\n\nafter\n' >"$profile"
  for _ in 1 2; do
    PATH="$WORK/bin:$PATH" HOME="$WORK/home" SHELL="/bin/$shell" SUPER_HOME="$WORK/home/.super" \
      SUPER_BOOTSTRAP_BASE_URL="https://example.invalid" sh "$ROOT/install.sh" >/dev/null
  done
  grep -qx before "$profile"
  grep -qx after "$profile"
  grep -qF "$WORK/home/.super/bin" "$profile"
  test "$(grep -c '>>> super path >>>' "$profile")" = 1
  if grep -q /gone/bin "$profile"; then
    echo "installer left the PATH of another installation in place"
    exit 1
  fi
done
echo "OK: installer updates the PATH of an earlier installation"

# A program that cannot start here must not replace the one that can.
printf '#!/bin/sh\necho "GLIBC_9.99 not found" >&2\nexit 1\n' >"$WORK/$NAME/bin/super"
tar -C "$WORK" -czf "$WORK/$NAME.tar.gz" "$NAME"
if output="$(
  PATH="$WORK/bin:$PATH" HOME="$WORK/home" SHELL=/bin/sh SUPER_HOME="$WORK/home/.super" \
    SUPER_BOOTSTRAP_BASE_URL="https://example.invalid" sh "$ROOT/install.sh" 2>&1
)"; then
  echo "installer accepted a program that does not start"
  exit 1
fi
case "$output" in
  *"GLIBC_9.99 not found"*) ;;
  *) printf '%s\n' "$output"; exit 1 ;;
esac
test "$("$WORK/home/.super/bin/super")" = stub
echo "OK: installer keeps the old version when the new one does not start"

# SUPER_REF builds a branch from source and does not look at the releases.
rm -rf "$WORK/home/.super" "$WORK/bin/curl"
mkdir -p "$WORK/repo/stdlib"
echo std >"$WORK/repo/stdlib/mod.sr"
git -C "$WORK/repo" init -q -b next
git -C "$WORK/repo" add .
git -C "$WORK/repo" -c user.name=test -c user.email=test@example.invalid commit -qm test
cat >"$WORK/bin/cargo" <<'SH'
#!/bin/sh
mkdir -p target/release
printf '#!/bin/sh\necho built\n' >target/release/super
echo rt >target/release/libsuper_rt.a
SH
printf '#!/bin/sh\necho "host: x86_64-unknown-linux-gnu"\n' >"$WORK/bin/rustc"
chmod +x "$WORK/bin/cargo" "$WORK/bin/rustc"
install_ref() {
  PATH="$WORK/bin:$PATH" HOME="$WORK/home" SHELL=/bin/sh SUPER_HOME="$WORK/home/.super" \
    SUPER_REPO="$WORK/repo" SUPER_REF="$1" sh "$ROOT/install.sh" >/dev/null 2>&1
}
if install_ref missing; then
  echo "installer built another branch than the one it was asked for"
  exit 1
fi
install_ref next
test "$("$WORK/home/.super/bin/super")" = built
test -f "$WORK/home/.super/lib/x86_64-unknown-linux-gnu/libsuper_rt.a"
echo "OK: SUPER_REF builds and installs a branch"
