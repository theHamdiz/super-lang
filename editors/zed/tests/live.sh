#!/usr/bin/env bash
# Install the extension as `install.sh` does and open a file in a running Zed. Checks that Zed
# takes the grammar, knows the language and starts `super lsp`, which has to find a mistake.
#
# For a machine without a user, such as CI: it writes to the data and settings folders of Zed.
# Needs `zed`, `super`, `tree-sitter`, a display and Vulkan (Mesa's software driver will do).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}/zed"
work="$(mktemp -d)"
log="$work/zed.log"
export ZED_ALLOW_EMULATED_GPU=1

say() { echo "ok   $1"; }
give_up() {
  echo "FAILED: $1" >&2
  tail -n 80 "$log" "$data/logs/Zed.log" "$work/lsp.log" 2>/dev/null >&2 || true
  exit 1
}
eventually() {
  local what="$1"; shift
  for _ in $(seq 1 240); do
    if "$@" >/dev/null 2>&1; then say "$what"; return; fi
    sleep 0.5
  done
  give_up "$what"
}

# A `super` that keeps what Zed and the server say to each other.
real="$(command -v super)"
mkdir -p "$work/bin"
cat > "$work/bin/super" <<EOF
#!/bin/sh
echo "started: \$*" >> "$work/lsp.log"
tee -a "$work/asked.log" | "$real" "\$@" | tee -a "$work/lsp.log"
EOF
chmod +x "$work/bin/super"

mkdir -p "$data/extensions" "$work/pod"
SUPER_BIN="$work/bin/super" bash "$here/../install.sh" || true
printf '[pod]\nname = "editor"\nversion = "0.1.0"\n' > "$work/pod/Pod.toml"
printf 'main() {\n    size: i64 = "no"\n    print(size)\n}\n' > "$work/pod/main.sr"

settings="${XDG_CONFIG_HOME:-$HOME/.config}/zed/settings.json"
python3 - "$settings" <<'PY'
import json, sys
from pathlib import Path
path = Path(sys.argv[1])
data = json.loads(path.read_text()) if path.exists() else {}
path.parent.mkdir(parents=True, exist_ok=True)
data["session"] = {"trust_all_worktrees": True}
data["telemetry"] = {"diagnostics": False, "metrics": False}
path.write_text(json.dumps(data, indent=2))
PY

zed --foreground "$work/pod" "$work/pod/main.sr" > "$log" 2>&1 &
zed_pid=$!
trap 'kill "$zed_pid" 2>/dev/null || true; pkill -P "$zed_pid" 2>/dev/null || true' EXIT

python3 - "$data/extensions/index.json" <<'PY' || give_up "the index of Zed"
import json, sys, time
for _ in range(120):
    try:
        index = json.load(open(sys.argv[1]))
        if "super" in index["extensions"] and "Super" in index["languages"]:
            break
    except (OSError, ValueError, KeyError):
        pass
    time.sleep(0.5)
else:
    sys.exit(1)
PY
say "the extension and its language are in Zed's index"
eventually "Zed starts super lsp" grep -q '^started: lsp' "$work/lsp.log"
eventually "Zed opens the file with the server" grep -aq 'textDocument/didOpen' "$work/asked.log"
eventually "the server marks the mistake" grep -aq 'E0201' "$work/lsp.log"
if grep -ahiE '\bsuper\b|super[-_](lsp|icons)' "$log" "$data/logs/Zed.log" 2>/dev/null | grep -iE 'error|failed|panic' | grep -v 'E0201'; then
  give_up "Zed reports an error about Super"
fi
say "Zed reports no error about Super"
if command -v import >/dev/null; then import -window root "${SCREENSHOT:-$work/zed.png}" || true; fi
