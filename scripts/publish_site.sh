#!/usr/bin/env bash
# Regenerate the site in docs/. With SUPER_MANDARA_ROOT also publish it into that checkout.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# The generator belongs to the library of this checkout, not to an installed one.
export SUPER_STD="${SUPER_STD:-$ROOT/stdlib}"
"${SUPER:-super}" run "$ROOT/benchmarks/report_page.sr"
echo "Preview:  python3 -m http.server 8765 --bind 127.0.0.1 --directory $ROOT/docs"
if [[ -n "${SUPER_MANDARA_ROOT:-}" ]]; then
  echo "Mandara:  python3 -m http.server 8765 --bind 127.0.0.1 --directory $SUPER_MANDARA_ROOT/super"
fi
