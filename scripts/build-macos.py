#!/usr/bin/env python3
"""Build and verify a local Apple Silicon app and disk image without an Apple account."""

import hashlib
import json
import os
import platform
import plistlib
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UI = ROOT / "apps" / "desktop"
NOTICES = {"LICENSE", "NOTICE", "THIRD-PARTY-NOTICES.md", "THIRD-PARTY-NOTICES-macOS.md"}
EXECUTABLE = "hinomo-desktop"


def run(*args, cwd=ROOT, env=None):
    subprocess.run(args, cwd=cwd, env=env, check=True)


def path_remaps():
    home = Path.home()
    cargo = Path(os.environ.get("CARGO_HOME") or home / ".cargo")
    rustup = Path(os.environ.get("RUSTUP_HOME") or home / ".rustup")
    prefixes = [
        (home, "user"), (ROOT, "src"), (cargo, "cargo"), (rustup, "rustup"),
        (cargo / "registry/src", "deps"), (cargo / "git/checkouts", "git"),
    ]
    if os.environ.get("TMPDIR"):
        prefixes.append((Path(os.environ["TMPDIR"]), "tmp"))
    remaps = {}
    for path, label in prefixes:
        # Cargo runs from src-tauri. macOS may resolve /var to /private/var.
        absolute = (UI / "src-tauri" / path).absolute()
        for prefix in (absolute, absolute.resolve()):
            if prefix != Path("/"):
                remaps[str(prefix)] = f"/build/{label}"
    # rustc uses the last matching rule, so nested roots must come last.
    return sorted(remaps.items(), key=lambda item: len(item[0]))


def build_environment(remaps):
    env = os.environ.copy()
    # Respect Cargo's flag precedence. Encoded arguments can contain spaces.
    flags = env.get("CARGO_ENCODED_RUSTFLAGS")
    if flags is None:
        raw = next((env[key] for key in (
            "RUSTFLAGS", "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS"
        ) if key in env), "")
        flags = "\x1f".join(raw.split())
    additions = [f"--remap-path-prefix={prefix}={alias}" for prefix, alias in remaps]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(([flags] if flags else []) + additions)
    return env


def path_markers(remaps):
    prefixes = {prefix for prefix, _ in remaps}
    prefixes.update(("/Users/", "/home/", "/.cargo/", "/.rustup/", "/var/folders/"))
    return {prefix.encode(encoding) for prefix in prefixes for encoding in ("utf-8", "utf-16-le")}


def bundle_files():
    tauri = UI / "src-tauri"
    config = json.loads((tauri / "tauri.macos.conf.json").read_text(encoding="utf-8"))
    files = {
        "Contents/Info.plist": None,
        f"Contents/MacOS/{EXECUTABLE}": None,
        "Contents/_CodeSignature/CodeResources": None,
        "Contents/Resources/icon.icns": tauri / "icons/icon.icns",
    }
    entries = config["bundle"]["resources"]
    if not NOTICES.issubset(entries.values()):
        raise SystemExit("Missing license or notice in macOS resources")
    for source, destination in entries.items():
        path = Path(destination)
        engine_file = destination.startswith("engines/") and path.suffix in {".py", ".json", ".toml", ".lock"}
        if (source != "../../../" + destination or ".." in path.parts
                or path.as_posix() != destination or not (engine_file or destination in NOTICES)):
            raise SystemExit(f"Unexpected macOS resource mapping: {destination}")
        files["Contents/Resources/" + destination] = ROOT / destination
    return files


def check_bundle(path, files, markers):
    if path.is_symlink() or not path.is_dir():
        raise SystemExit("Expected a regular app bundle")
    directories = {p.as_posix() for name in files for p in Path(name).parents}
    missing = set(files)
    for entry in path.rglob("*"):
        name = entry.relative_to(path).as_posix()
        if entry.is_symlink():
            raise SystemExit(f"Unexpected app symlink: {name}")
        if entry.is_dir() and name in directories:
            continue
        if name not in files or not entry.is_file():
            raise SystemExit(f"Unexpected app entry: {name}")
        missing.remove(name)
        data = entry.read_bytes()
        if any(marker in data for marker in markers):
            raise SystemExit(f"Local build path in app file: {name}")
        source = files[name]
        if source is not None and (source.is_symlink() or data != source.read_bytes()):
            raise SystemExit(f"Incorrect app resource: {name}")
    if missing:
        raise SystemExit(f"Missing app files: {sorted(missing)}")


def verify_app(path, files, markers):
    check_bundle(path, files, markers)
    run("codesign", "--verify", "--deep", "--strict", "--verbose=2", path)
    with (path / "Contents/Info.plist").open("rb") as plist:
        info = plistlib.load(plist)
    if info["CFBundleExecutable"] != EXECUTABLE:
        raise SystemExit("Unexpected app executable")
    run("lipo", "-verify_arch", "arm64", path / "Contents/MacOS" / EXECUTABLE)
    return info["CFBundleShortVersionString"]


def checksum(image):
    digest = hashlib.sha256()
    with image.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return f"{digest.hexdigest()}  {image.name}\n".encode("ascii")


def publish_image(image, destination):
    # The staged pair lives on the destination filesystem. Remove the old
    # checksum from view before switching the image, then publish its new hash.
    if image.name != destination.name or image.parent == destination.parent:
        raise SystemExit("Stage the DMG under its final name in a separate directory")
    sidecar = destination.with_suffix(".dmg.sha256")
    pending = image.with_suffix(".dmg.sha256")
    previous = image.parent / "previous.dmg"
    old_hash = image.parent / "previous.sha256"
    for path in (destination, sidecar):
        if path.is_symlink() or (path.exists() and not path.is_file()):
            raise SystemExit(f"Unexpected existing release entry: {path.name}")
    pending.write_bytes(checksum(image))
    if destination.exists():
        os.link(destination, previous)
    if sidecar.exists():
        sidecar.replace(old_hash)
    try:
        image.replace(destination)
        pending.replace(sidecar)
        if sidecar.read_bytes() != checksum(destination):
            raise SystemExit("DMG checksum verification failed")
    except BaseException:
        sidecar.unlink(missing_ok=True)
        if previous.exists():
            previous.replace(destination)
            if old_hash.exists() and old_hash.read_bytes() == checksum(destination):
                old_hash.replace(sidecar)
        else:
            destination.unlink(missing_ok=True)
        raise
    return sidecar


def supports_diskutil_images():
    # Older CI hosts can lack the image subcommand. Only probe its help,
    # never retry an actual failed image operation with a different utility.
    for command, option in [(("create", "from"), b"--volumeName"), (("attach",), b"--mountPoint")]:
        result = subprocess.run(
            ["diskutil", "image", *command, "--help"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        if result.returncode or option not in result.stdout:
            return False
    return True


def eject_image(mount, modern):
    # diskutil eject can fail to resolve a mount path containing Korean
    # characters. Match the mounted filesystem to its block device directly.
    if not os.path.ismount(mount) or not os.statvfs(mount).f_flag & os.ST_RDONLY:
        raise SystemExit(f"Expected a read-only mount at {mount}")
    device = mount.stat().st_dev
    for node in Path("/dev").glob("disk[0-9]*"):
        try:
            info = node.lstat()
        except FileNotFoundError:
            continue
        if stat.S_ISBLK(info.st_mode) and info.st_rdev == device:
            if modern:
                run("diskutil", "eject", node)
            else:
                run("hdiutil", "detach", node)
            return
    raise SystemExit(f"Could not identify the mounted device at {mount}")


def main():
    if sys.platform != "darwin" or platform.machine() != "arm64":
        raise SystemExit("Run from a native arm64 shell on an Apple Silicon Mac.")
    os.environ["PATH"] = os.pathsep.join([
        str(Path.home() / ".cargo/bin"), "/opt/homebrew/bin", os.environ["PATH"],
    ])
    # Keep the disk image next to the exact bundle built by this invocation.
    os.environ["CARGO_TARGET_DIR"] = str(ROOT / "target")
    remaps = path_remaps()
    markers = path_markers(remaps)
    files = bundle_files()
    if not (UI / "node_modules/.bin/tauri").is_file():
        run("npm", "ci", cwd=UI)
    run(sys.executable, ROOT / "scripts/check-runtime-notices.py")
    run("npx", "tauri", "build", "--ci", "--bundles", "app", "--no-sign", "--", "--locked",
        cwd=UI, env=build_environment(remaps))
    run("npx", "astryx", "doctor", "--built", "dist", cwd=UI)
    bundle = ROOT / "target/release/bundle"
    app = bundle / "macos/Hinomo Studio.app"
    run("codesign", "--force", "--sign", "-", "--options", "runtime", "--timestamp=none", app)
    version = verify_app(app, files, markers)
    destination = bundle / "dmg" / f"Hinomo-Studio_{version}_aarch64.dmg"
    destination.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as work:
        stage = Path(work) / "stage"
        stage.mkdir()
        run("ditto", app, stage / app.name)
        (stage / "Applications").symlink_to("/Applications")
        image = Path(work) / destination.name
        modern = supports_diskutil_images()
        if modern:
            run("diskutil", "image", "create", "from", "--volumeName", "Hinomo Studio",
                "--format", "UDZO", stage, image)
        else:
            run("hdiutil", "create", "-volname", "Hinomo Studio", "-fs", "HFS+",
                "-format", "UDZO", "-srcfolder", stage, image)
        run("codesign", "--sign", "-", "--timestamp=none", image)
        run("codesign", "--verify", "--strict", image)
        run("hdiutil", "verify", image)
        mount = Path(work) / "volume"
        mount.mkdir()
        if modern:
            run("diskutil", "image", "attach", "--readOnly", "--nobrowse", "--mountPoint", mount, image)
        else:
            run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, image)
        try:
            if not os.statvfs(mount).f_flag & os.ST_RDONLY:
                raise SystemExit("Expected a read-only disk image")
            verify_app(mount / app.name, files, markers)
            if os.readlink(mount / "Applications") != "/Applications":
                raise SystemExit("Missing Applications shortcut")
        finally:
            eject_image(mount, modern)
        sidecar = publish_image(image, destination)
    print(f"Verified local ad hoc build\n{app}\n{destination}\n{sidecar}")


if __name__ == "__main__":
    main()
