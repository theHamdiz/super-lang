#!/usr/bin/env sh
set -eu
ROOT="$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)"
exec "${SUPER:-super}" run "$ROOT/scripts/check_numbers.sr" "$@"