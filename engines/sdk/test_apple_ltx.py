"""Apple Kiyo LTX contract tests. No model downloads, GPU or inference."""

import hashlib
import importlib.util
import json
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch


ENGINES = Path(__file__).resolve().parents[1]
LTX = ENGINES / "mosaic-kukkiri-kiyo-ltx-v12"
MANIFEST = LTX / "macos-arm64" / "weights.json"


def load_engine(folder):
    spec = importlib.util.spec_from_file_location(folder.name, folder / "entrypoint.py")
    engine = importlib.util.module_from_spec(spec)
    with patch.dict(sys.modules, hinomo_ipc=SimpleNamespace()):
        spec.loader.exec_module(engine)
    return engine


class AppleLtxTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(sys, "path", sys.path.copy()))
        self.ltx = load_engine(LTX)
        self.kiyo = load_engine(ENGINES / "mosaic-kukkiri-kiyo-v4")
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.models = self.tmp / "models" / "kiyo-ltx-v1.2"
        (self.tmp / "source.mkv").touch()
        self.session = Mock(cancelled=threading.Event())
        self.enterContext(patch.dict(os.environ, {
            "HINOMO_COMPUTE_BACKEND": "apple_mps", "KUKKIRI_WEIGHTS": str(self.models),
            "HINOMO_OFFLINE": "0", "HF_HUB_OFFLINE": "0",
        }))
        self.fetch = self.enterContext(patch("urllib.request.urlopen", side_effect=AssertionError))
        self.cli = self.enterContext(patch("subprocess.Popen", side_effect=AssertionError))

    def request(self, private=False, output="out.mkv", **params):
        return self.ltx.parse_request({
            "source_media": str(self.tmp / "source.mkv"), "output_path": str(self.tmp / output),
            "private_mode": private, "params": params,
        })

    def prepare(self, **options):
        return self.kiyo._prepare_apple_weights(
            self.session, self.request(**options), self.tmp / "attempt",
            manifest=MANIFEST, weight_map=self.ltx._APPLE_WEIGHTS,
        )

    def test_only_single_pass_mps_with_ffv1_is_accepted(self):
        for mode in ("auto", "single"):
            req = self.request(staged_mode=mode)
            self.assertEqual((req["model"], req["staged_mode"], req["staged_passes"]), ("kiyo-ltx-v1.2", "single", 1))
        for params in (dict(staged_mode="staged"), dict(output="out.mp4"), dict(device="cuda"),
                       dict(device="cpu"), dict(resume_job_dir="job"), dict(allow_download="false"),
                       dict(dry_run_restore=True)):
            with self.subTest(params=params), self.assertRaises(self.ltx.EngineFailure) as failure:
                self.request(**params)
            self.assertEqual(failure.exception.code, "INVALID_INPUT")

    def test_low_or_unknown_memory_blocks_before_model_access(self):
        for probe in (lambda key: {"SC_PHYS_PAGES": 24 * 2**18, "SC_PAGE_SIZE": 4096}[key], OSError):
            with patch.object(os, "sysconf", side_effect=probe, create=True), self.assertRaises(self.ltx.EngineFailure) as failure:
                self.ltx.run_kukkiri_ltx_cli(self.session, self.request(), (None, None, None))
            self.assertEqual(failure.exception.code, "UNSUPPORTED")
            self.assertIn("36 GiB", str(failure.exception))
        self.fetch.assert_not_called()
        self.cli.assert_not_called()
        self.assertFalse(self.models.exists())

    def test_private_or_disabled_download_never_fetches_missing_ltx_files(self):
        for options in (dict(private=True), dict(allow_download=False)):
            with self.assertRaises(self.kiyo.EngineFailure) as failure:
                self.prepare(**options)
            self.assertEqual(failure.exception.code, "MODEL_MISSING")
        self.fetch.assert_not_called()

    def test_release_files_are_staged_together_at_the_kiyo_prefixed_root(self):
        files = self.kiyo._apple_hashes(MANIFEST, self.ltx._APPLE_WEIGHTS)
        self.assertEqual(len(files), 9)
        payloads = {name: name.encode() for name in files}
        for name, payload in payloads.items():
            path = self.models / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(payload)
        (self.models / "detector.pth").write_bytes(b"unverified")
        hashes = {name: hashlib.sha256(data).hexdigest() for name, data in payloads.items()}
        with patch.object(Path, "read_text", return_value=json.dumps(hashes)):
            staged = self.prepare(private=True)
        self.assertEqual(staged.name, "kiyo-ltx-v1.2")
        self.assertEqual({p.relative_to(staged).as_posix() for p in staged.rglob("*") if p.is_file()}, files.keys())
        self.fetch.assert_not_called()

    def test_cancel_during_cross_volume_verification_stops_before_the_next_file(self):
        name = next(iter(self.kiyo._apple_hashes(MANIFEST, self.ltx._APPLE_WEIGHTS)))
        self.models.mkdir(parents=True)
        (self.models / name).write_bytes(b"x" * (2 * 1024 * 1024))
        staged = self.tmp / "attempt" / self.models.name / name
        self.session.cancelled.is_set = lambda: staged.is_file() and staged.stat().st_size > 0
        with patch.object(os, "link", side_effect=OSError("cross-device link")):
            self.assertIsNone(self.prepare())
        self.assertLess(staged.stat().st_size, (self.models / name).stat().st_size)
        self.fetch.assert_not_called()

    @unittest.skipUnless(sys.platform == "darwin" and importlib.util.find_spec("kukkiri"), "requires macOS Kukkiri")
    def test_pinned_release_paths_match_kukkiri(self):
        from kukkiri import weights

        version = "ltx-v1.2"
        weights.select_detector("v2")
        files = {local: (weights._published(version, key), sha)
                 for key, (local, _, sha) in weights.RELEASES[version][1].items() if not local.endswith(".onnx")}
        self.assertEqual(self.ltx._APPLE_WEIGHTS, {name: path for name, (path, _) in files.items()})
        self.assertEqual(json.loads(MANIFEST.read_text()), {name: sha for name, (_, sha) in files.items()})
        for name in files:
            path = self.models / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        self.assertEqual(weights.missing(self.models, version), [])


if __name__ == "__main__":
    unittest.main()
