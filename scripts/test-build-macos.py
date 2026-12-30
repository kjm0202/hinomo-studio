"""Exercise macOS bundle verification without invoking a compiler or disk image tools."""

import hashlib
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("build_macos", Path(__file__).with_name("build-macos.py"))
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)


class BuildTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def test_flags_keep_cargo_precedence_and_remap_nested_paths_last(self):
        home = self.root / "사용자 공간"
        cargo = home / "cargo cache"
        with patch.object(build, "ROOT", home / "repo"), patch.dict(os.environ, {
            "HOME": str(home), "CARGO_HOME": str(cargo), "RUSTFLAGS": "-C opt-level=2",
        }, clear=True):
            remaps = build.path_remaps()
            flags = build.build_environment(remaps)["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
            self.assertEqual(flags[:2], ["-C", "opt-level=2"])
            self.assertIn(f"--remap-path-prefix={home / 'repo'}=/build/src", flags)
            self.assertLess(flags.index(f"--remap-path-prefix={home}=/build/user"),
                            flags.index(f"--remap-path-prefix={cargo / 'registry/src'}=/build/deps"))
            self.assertNotIn("CARGO_ENCODED_RUSTFLAGS", os.environ)
            os.environ["CARGO_ENCODED_RUSTFLAGS"] = "-C\x1flink-arg=/path with spaces"
            flags = build.build_environment(remaps)["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
            self.assertEqual(flags[:2], ["-C", "link-arg=/path with spaces"])
            self.assertNotIn("opt-level=2", flags)

    def test_configured_resources_and_metadata_are_accounted_for(self):
        files = build.bundle_files()
        missing = [name for name, source in files.items() if source is not None and not source.is_file()]
        self.assertEqual(missing, [])
        for name in build.NOTICES | {"icon.icns"}:
            self.assertIn("Contents/Resources/" + name, files)
        for name in ("Info.plist", "MacOS/hinomo-desktop", "_CodeSignature/CodeResources"):
            self.assertIn("Contents/" + name, files)

    def test_mac_engine_resources_match_the_supported_adapters(self):
        extras = {
            "mosaic-kukkiri-kiyo-v4": ("weights.json",),
            "mosaic-kukkiri-kiyo-ltx-v12": ("weights.json",),
            "mosaic-lada-basicvsrpp": (),
            "watermark-lama": (),
            "watermark-propainterx": ("frames.py",),
            "watermark-diffueraser": ("video.py", "weights.json"),
            "upscale-tspan": (),
            "upscale-flashvsr-plus": (),
            "upscale-seedvr2-3b": (),
            "upscale-seedvr2-7b": (),
            "stt-kotoba-whisper": ("recognize.py",),
            "stt-whisperx": ("whisperx_mps.py", "weights.json"),
        }
        expected = {
            "sdk/apple_flashvsr.py", "sdk/apple_mps.py", "sdk/cli_progress.py", "sdk/hinomo_ipc.py",
            "sdk/upscale_output.py",
            "sdk/seedvr2_runner.py", "sdk/upscale_weights.json", "sdk/watermark_detect.py",
        }
        for engine, helpers in extras.items():
            expected.add(f"{engine}/entrypoint.py")
            expected.update(f"{engine}/macos-arm64/{name}" for name in ("pyproject.toml", "uv.lock", *helpers))
        prefix = "Contents/Resources/engines/"
        bundled = {name[len(prefix):] for name in build.bundle_files() if name.startswith(prefix)}
        self.assertEqual(bundled, expected)

    def test_rejects_extra_missing_or_changed_bundle_entries(self):
        app = self.root / "sample.app"
        source = self.root / "NOTICE"
        source.write_bytes(b"expected")
        resource = app / "Contents/Resources/NOTICE"
        resource.parent.mkdir(parents=True)
        files = {"Contents/Resources/NOTICE": source}
        with self.assertRaisesRegex(SystemExit, "Missing app files"):
            build.check_bundle(app, files, set())
        resource.write_bytes(b"altered")
        with self.assertRaisesRegex(SystemExit, "Incorrect app resource"):
            build.check_bundle(app, files, set())
        resource.write_bytes(source.read_bytes())
        build.check_bundle(app, files, set())
        extra = app / "Contents/hidden"
        extra.write_bytes(b"unexpected")
        with self.assertRaisesRegex(SystemExit, "Unexpected app entry"):
            build.check_bundle(app, files, set())
        extra.unlink()
        resource.unlink()
        resource.symlink_to(source)
        with self.assertRaisesRegex(SystemExit, "symlink"):
            build.check_bundle(app, files, set())

    def test_scan_catches_utf8_and_unaligned_utf16_paths(self):
        markers = build.path_markers([("/volumes/외장 디스크/repo", "/build/src")])
        executable = self.root / "app"
        for path in ("/Users/example/file", "/volumes/외장 디스크/repo/file", "/volumes/외장 디스크/repo"):
            for encoding in ("utf-8", "utf-16-le"):
                executable.write_bytes(b"x" + path.encode(encoding))
                with self.subTest(path=path, encoding=encoding), self.assertRaisesRegex(SystemExit, "Local build path"):
                    build.check_bundle(self.root, {"app": None}, markers)
        executable.write_bytes(b"/build/deps/package/file.rs")
        build.check_bundle(self.root, {"app": None}, markers)

    def staged_pair(self):
        dest = self.root / "sample.dmg"
        dest.write_bytes(b"old")
        sidecar = dest.with_suffix(".dmg.sha256")
        sidecar.write_bytes(build.checksum(dest))
        staged = self.root / "pending" / dest.name
        staged.parent.mkdir()
        staged.write_bytes(b"new")
        return staged, dest, sidecar

    def test_new_image_replaces_stale_checksum(self):
        staged, dest, sidecar = self.staged_pair()
        sidecar.write_bytes(b"incorrect")
        self.assertEqual(build.publish_image(staged, dest), sidecar)
        self.assertEqual(dest.read_bytes(), b"new")
        digest = hashlib.sha256(b"new").hexdigest()
        self.assertEqual(sidecar.read_bytes(), f"{digest}  sample.dmg\n".encode())

    def test_first_publication_creates_both_files(self):
        staged, dest, sidecar = self.staged_pair()
        dest.unlink()
        sidecar.unlink()
        build.publish_image(staged, dest)
        self.assertEqual(dest.read_bytes(), b"new")
        self.assertEqual(sidecar.read_bytes(), build.checksum(dest))

    def test_invalid_new_checksum_leaves_no_partial_first_release(self):
        staged, dest, sidecar = self.staged_pair()
        dest.unlink()
        sidecar.unlink()
        with patch.object(build, "checksum", side_effect=[b"bad", b"actual"]), \
                self.assertRaisesRegex(SystemExit, "verification failed"):
            build.publish_image(staged, dest)
        self.assertFalse(dest.exists())
        self.assertFalse(sidecar.exists())

    def test_failed_second_rename_restores_the_original_pair(self):
        staged, dest, sidecar = self.staged_pair()
        replace = Path.replace

        def fail_publish(path, target):
            if path == staged.with_suffix(".dmg.sha256"):
                self.assertFalse(sidecar.exists())
                raise OSError("simulated publish failure")
            return replace(path, target)

        with patch.object(Path, "replace", fail_publish), self.assertRaisesRegex(OSError, "simulated"):
            build.publish_image(staged, dest)
        self.assertEqual(dest.read_bytes(), b"old")
        self.assertEqual(sidecar.read_bytes(), build.checksum(dest))


if __name__ == "__main__":
    unittest.main()
