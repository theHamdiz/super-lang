#!/usr/bin/env bash
# Assert release tarball names match install.sh detect_target() triples.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${SUPER_VERSION:-0.1.0}"
TARGET="${SUPER_TARGET:-$(rustc -vV | awk '/^host:/{print $2}')}"
OUT="$ROOT/dist"
EXT="tar.gz"
[[ "$TARGET" == *windows* ]] && EXT="zip"
ARCHIVE="$OUT/super-${VERSION}-${TARGET}.${EXT}"
HASH="$OUT/super-${VERSION}-${TARGET}.sha256"

[[ -f "$ARCHIVE" ]] || { echo "missing archive: $ARCHIVE"; exit 1; }
[[ -f "$HASH" ]] || { echo "missing sidecar hash: $HASH"; exit 1; }

# install.sh only accepts triples that ship on the v0.1.0 release.
case "$TARGET" in
  x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu \
  | x86_64-unknown-linux-musl | x86_64-unknown-freebsd \
  | x86_64-apple-darwin | aarch64-apple-darwin \
  | x86_64-pc-windows-gnu) ;;
  *)
    echo "unexpected SUPER_TARGET for installer: $TARGET"
    exit 1
    ;;
esac

if [[ "$EXT" == "zip" ]]; then
  if command -v unzip >/dev/null; then
    manifest="$(unzip -Z1 "$ARCHIVE")"
  else
    # Windows runners have 7-Zip instead.
    manifest="$(7z l -ba -slt "$ARCHIVE" | tr -d '\r' | sed -n 's/^Path = //p' | tr '\134' '/')"
  fi
else
  manifest="$(tar -tzf "$ARCHIVE")"
fi
# No pipe into `grep -q`: it stops at the first match, and with pipefail the
# writer's broken pipe would then read as "not found".
if ! grep -Eq '/bin/super(\.exe)?$' <<<"$manifest"; then
  echo "archive layout missing bin/super at bundle root"
  head <<<"$manifest"
  exit 1
fi
if ! grep -q "/lib/$TARGET/libsuper_rt\.a$" <<<"$manifest"; then
  echo "archive layout missing lib/$TARGET/libsuper_rt.a"
  exit 1
fi

echo "OK: super-${VERSION}-${TARGET}.${EXT}"