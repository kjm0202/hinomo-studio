#!/usr/bin/env python3
"""Run the desktop suite on a Mac runner without a physical media engine."""

import os
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    # The Windows GPU suite also identifies end-to-end exports that require
    # VideoToolbox hardware when run on macOS. Keep a single list of these.
    gpu_script = (ROOT / "scripts/run-gpu-verification.ps1").read_text(encoding="utf-8")
    gpu_list = gpu_script.split("$nvencTests = @(", 1)[1].split(")", 1)[0]
    deferred = re.findall(r"'([^']+)'", gpu_list)
    if not deferred:
        raise SystemExit("Missing hardware test list")
    if not os.environ.get("HINOMO_TEST_ARCHIVES"):
        deferred.append("installer::tests::original_archives")
    cargo = ["cargo", "test", "--workspace", "--locked", "--no-fail-fast", "--"]
    listing = subprocess.check_output([*cargo, "--list"], cwd=ROOT, text=True)
    names = set(re.findall(r"^(.+): test$", listing, re.M))
    stale = set(deferred) - names
    if stale:
        raise SystemExit(f"Update the deferred test list for {sorted(stale)}")
    print(f"Filtered {len(deferred)} hardware or archive tests. "
          "Cargo lists additional opt-in hardware tests as ignored.", flush=True)
    skip = [arg for name in deferred for arg in ("--skip", name)]
    subprocess.run([*cargo, *skip, "--test-threads=4"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
