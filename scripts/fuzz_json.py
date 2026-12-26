#!/usr/bin/env python3
"""Random values through the JSON encoder of super-host for a while; a real parser reads them back."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    secs = os.environ.get("SUPER_JSON_FUZZ_SECS", "45")
    env = os.environ.copy()
    env["SUPER_JSON_FUZZ_SECS"] = secs
    return subprocess.run(
        [
            "cargo",
            "test",
            "-p",
            "super-host",
            "json::tests::random_values_give_valid_json",
            "--lib",
            "--",
            "--exact",
            "--nocapture",
        ],
        cwd=ROOT,
        env=env,
    ).returncode


if __name__ == "__main__":
    sys.exit(main())