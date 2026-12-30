"""Check desktop runtime inventories against Cargo.lock and the published crate links."""

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = {"hinomo-core", "hinomo-runtime", "hinomo-media", "hinomo-desktop"}


def check_inventory(target, filename):
    cargo = subprocess.check_output([
        "cargo", "tree", "--locked", "--target", target,
        "-p", "hinomo-desktop", "--features", "custom-protocol", "-e", "normal,no-proc-macro",
        "--prefix", "none", "--format", "{p}",
    ], cwd=ROOT, encoding="utf-8")
    packages = {(name, version) for name, version in re.findall(r"^(\S+) v(\S+)", cargo, re.M)
                if name not in WORKSPACE}
    notices = (ROOT / filename).read_text(encoding="utf-8")
    inventory = notices.split("## Runtime Inventory")[1].split("## License texts")[0]
    listed = []
    mpl = []
    for license_name, count, links in re.findall(r"^\| ([^|]+) \| (\d+) \| (.+) \|$", inventory, re.M):
        items = re.findall(r"\[([^ ]+) ([^\]]+)\]\(https://crates\.io/crates/\1/\2\)", links)
        if len(items) != int(count):
            raise SystemExit(f"Invalid links or count for {license_name}")
        listed.extend(items)
        if license_name == "MPL-2.0":
            mpl.extend(items)
    missing, extra = packages - set(listed), set(listed) - packages
    print(f"{target} external={len(packages)} inventory={len(listed)} missing={len(missing)} extra={len(extra)}")
    if missing or extra or len(listed) != len(packages):
        raise SystemExit(f"Inventory mismatch or duplicates. Missing {sorted(missing)}, extra {sorted(extra)}")
    if f"| Rust runtime | {len(packages)} external crates |" not in notices:
        raise SystemExit("Incorrect runtime total")
    if target == "aarch64-apple-darwin":
        if mpl != [("option-ext", "0.2.0")] or "THIRD-PARTY-NOTICES.md" not in notices:
            raise SystemExit("Check the shared MPL source attribution")
        return
    if len(mpl) != 1 or f"One Rust runtime crate, `{' '.join(mpl[0])}`, uses MPL-2.0" not in notices:
        raise SystemExit("Incorrect MPL-2.0 runtime attribution")
    if f"The other {len(packages) - len(mpl)} Rust crates," not in notices:
        raise SystemExit("Incorrect permissive Rust crate count")
    for credit in ("Copyright (c) 2014 Mathijs van de Nes", "(C) 2024 Trifecta Tech Foundation"):
        if credit not in notices:
            raise SystemExit(f"Missing copyright notice for {credit}")


if __name__ == "__main__":
    check_inventory("x86_64-pc-windows-msvc", "THIRD-PARTY-NOTICES.md")
    check_inventory("aarch64-apple-darwin", "THIRD-PARTY-NOTICES-macOS.md")
