"""kiyo-v4 model preparation without PyTorch, a network connection or real weights."""

import hashlib
import importlib.util
import io
import os
import sys
import tempfile
import threading
import unittest
from fractions import Fraction
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch

import seedvr2_runner as sdk


def load_engine():
    entry = Path(__file__).resolve().parents[1] / "mosaic-kukkiri-kiyo-v4" / "entrypoint.py"
    spec = importlib.util.spec_from_file_location("kiyo_v4", entry)
    module = importlib.util.module_from_spec(spec)
    with patch.object(sys, "path", sys.path.copy()), patch.dict(sys.modules, hinomo_ipc=SimpleNamespace()):
        spec.loader.exec_module(module)
    return module


class AppleKukkiriTests(unittest.TestCase):
    def setUp(self):
        self.engine = load_engine()
        self.temp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.temp / "models" / "kiyo-v4"
        self.source = self.temp / "source.mkv"
        self.source.touch()
        self.session = Mock(cancelled=threading.Event())
        self.enterContext(patch.dict(os.environ, {
            "HINOMO_COMPUTE_BACKEND": "apple_mps", "KUKKIRI_WEIGHTS": str(self.root),
            "HINOMO_OFFLINE": "0", "HF_HUB_OFFLINE": "0", "KUKKIRI_DETECTOR": "v1",
        }))
        self.payloads = {name: name.encode() for name in self.engine._apple_hashes()}
        digests = {name: hashlib.sha256(data).hexdigest() for name, data in self.payloads.items()}
        self.enterContext(patch.object(self.engine, "_apple_hashes", return_value=digests))
        self.urls = {self.engine._APPLE_RELEASE + remote: self.payloads[name]
                     for name, remote in self.engine._APPLE_WEIGHTS.items()}
        self.fetch = self.enterContext(patch.object(sdk.urllib.request, "urlopen", side_effect=AssertionError))
        self.enterContext(patch.object(self.engine, "_check_mps"))
        self.enterContext(patch.object(importlib.util, "find_spec", return_value=object()))
        self.popen = self.enterContext(patch.object(self.engine.subprocess, "Popen", side_effect=AssertionError))

    def request(self, private=False, **params):
        return self.engine.parse_request({
            "source_media": str(self.source), "output_path": str(self.temp / "out.mkv"),
            "private_mode": private, "params": params,
        })

    def prepare(self, **options):
        return self.engine._prepare_apple_weights(self.session, self.request(**options), self.temp / "attempt")

    def populate(self):
        for name, data in self.payloads.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)

    def test_private_offline_and_disabled_download_never_start_the_cli_with_missing_files(self):
        for env, options in [({}, {"private": True}), ({}, {"allow_download": False}),
                             ({"HINOMO_OFFLINE": "1"}, {}), ({"HF_HUB_OFFLINE": "1"}, {})]:
            for skip in (False, True):
                with self.subTest(env=env, options=options, skip=skip), patch.dict(os.environ, env):
                    request = self.request(skip_check=skip, **options)
                    with self.assertRaises(self.engine.EngineFailure) as error:
                        self.engine.run_kukkiri_cli(self.session, request, (None, None, None))
                    self.assertEqual(error.exception.code, "MODEL_MISSING")
        self.fetch.assert_not_called()
        self.popen.assert_not_called()
        self.assertFalse(self.root.exists())

    def test_first_run_fetches_five_verified_files_even_when_precheck_is_disabled(self):
        self.fetch.side_effect = lambda url, **_: io.BytesIO(self.urls[url])
        staged = self.prepare(skip_check=True)
        self.assertEqual(len(self.payloads), 5)
        self.assertCountEqual([call.args[0] for call in self.fetch.call_args_list], self.urls)
        for name, data in self.payloads.items():
            self.assertEqual((self.root / name).read_bytes(), data)
            self.assertEqual((staged / name).read_bytes(), data)

    def test_interrupted_download_reuses_only_completed_files(self):
        def fetch(url, **_):
            if self.fetch.call_count == 2:
                self.session.cancelled.set()
            return io.BytesIO(self.urls[url])

        self.fetch.side_effect = fetch
        self.assertIsNone(self.prepare())
        self.assertEqual(len([p for p in self.root.rglob("*") if p.is_file()]), 1)
        self.assertFalse(list(self.root.rglob("*.part")))
        self.session.cancelled.clear()
        self.fetch.reset_mock()
        self.fetch.side_effect = lambda url, **_: io.BytesIO(self.urls[url])
        staged = self.engine._prepare_apple_weights(self.session, self.request(), self.temp / "retry")
        self.assertEqual(self.fetch.call_count, 4)
        self.assertTrue(all((staged / name).is_file() for name in self.payloads))

    def test_tampering_blocks_the_entire_download_before_any_replacement(self):
        self.populate()
        (self.root / "detector.json").unlink()
        path = self.root / "detectors/detector-v2/detector.safetensors"
        changed = b"x" * path.stat().st_size
        path.write_bytes(changed)
        for private in (False, True):
            with self.assertRaises(self.engine.EngineFailure) as error:
                self.engine._prepare_apple_weights(self.session, self.request(private), self.temp / str(private))
            self.assertEqual(error.exception.code, "MODEL_MISSING")
        self.fetch.assert_not_called()
        self.assertEqual(path.read_bytes(), changed)

    def test_bad_download_never_reaches_the_model_store(self):
        self.fetch.side_effect = lambda *_a, **_kw: io.BytesIO(b"wrong")
        with self.assertRaises(self.engine.EngineFailure) as error:
            self.prepare()
        self.assertEqual(error.exception.code, "MODEL_MISSING")
        self.assertFalse(any(p.is_file() for p in self.root.rglob("*")))

    def test_invalid_manifest_or_policy_never_authorizes_a_download(self):
        engine = load_engine()
        for content in ("{", "{}", '{"../invalid": "bad"}'):
            with patch.object(Path, "read_text", return_value=content):
                with self.assertRaises(engine.EngineFailure) as error:
                    engine._prepare_apple_weights(self.session, self.request(), self.temp / "attempt")
                self.assertEqual(error.exception.code, "UNSUPPORTED")
        with self.assertRaises(self.engine.EngineFailure) as error:
            self.request(allow_download="false")
        self.assertEqual(error.exception.code, "INVALID_INPUT")
        self.fetch.assert_not_called()

    def test_private_cross_volume_workspace_can_copy_verified_weights(self):
        self.populate()
        with patch.object(os, "link", side_effect=OSError("cross-device link")):
            staged = self.prepare(private=True)
        self.assertTrue(all((staged / name).read_bytes() == data for name, data in self.payloads.items()))
        self.fetch.assert_not_called()

    def test_cuda_path_does_not_use_mac_weights_or_change_the_cli_environment(self):
        av = MagicMock()
        av.open.return_value.__enter__.return_value.streams.video = [
            SimpleNamespace(average_rate=Fraction(30), frames=3)
        ]
        self.popen.side_effect = InterruptedError("fake CLI inspected")
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="cuda"), \
                patch.object(self.engine, "needs_nvdec_transcode", return_value=False):
            request = self.request(private=True)
            self.assertNotIn("allow_download", request)
            with self.assertRaisesRegex(InterruptedError, "fake CLI inspected"):
                self.engine.run_kukkiri_cli(self.session, request, (av, None, None))
        self.assertNotIn("--weights", self.popen.call_args.args[0])
        self.assertEqual(self.popen.call_args.kwargs["env"]["KUKKIRI_DETECTOR"], "v1")
        self.fetch.assert_not_called()

    @unittest.skipUnless(importlib.util.find_spec("av") and importlib.util.find_spec("numpy"), "requires PyAV")
    def test_clip_restores_vfr_after_cfr_cli_and_rejects_frame_count_changes(self):
        import av
        import numpy as np

        def write_video(path, timestamps):
            with av.open(str(path), "w", format="matroska") as sink:
                stream = sink.add_stream("ffv1", rate=10)
                ctx = stream.codec_context
                ctx.width, ctx.height, ctx.pix_fmt = 32, 24, "bgr0"
                ctx.time_base = Fraction(1, 1000)
                for i, pts in enumerate(timestamps):
                    pixels = np.full((24, 32, 3), i, dtype=np.uint8)
                    frame = av.VideoFrame.from_ndarray(pixels, format="rgb24")
                    frame.pts, frame.time_base = pts, ctx.time_base
                    for packet in stream.encode(frame):
                        sink.mux(packet)
                for packet in stream.encode(None):
                    sink.mux(packet)

        self.populate()
        write_video(self.source, [5000, 5100, 5390, 5530, 5700])
        request = self.request(private=True)
        request["clip_range"] = dict(start_ms=100, end_ms=675)

        def restore(command, **_):
            prepared = Path(command[command.index("restore") + 1])
            restored = Path(command[command.index("-o") + 1])
            with av.open(str(prepared)) as source:
                frames = list(source.decode(video=0))
                self.assertEqual([f.pts for f in frames], [0, 100, 200])
                self.assertEqual([f.to_ndarray(format="rgb24")[0, 0, 0] for f in frames], [1, 2, 3])
            if count == 3:
                restored.write_bytes(prepared.read_bytes())
            else:
                write_video(restored, range(0, count * 100, 100))
            return SimpleNamespace(stdout=io.BytesIO(), poll=lambda: 0, returncode=0)

        self.popen.side_effect = restore
        for count in (2, 4):
            with self.subTest(count=count), self.assertRaisesRegex(self.engine.EngineFailure, "frames for the clip"):
                self.engine.run(self.session, request)
            self.assertFalse(request["output"].exists())
        count = 3
        self.assertEqual(self.engine.run(self.session, request), 0)
        with av.open(str(request["output"])) as result:
            frames = list(result.decode(video=0))
            self.assertEqual([f.pts for f in frames], [0, 290, 430])
            self.assertEqual([f.duration for f in frames], [290, 140, 145])
            self.assertEqual([f.to_ndarray(format="rgb24")[0, 0, 0] for f in frames], [1, 2, 3])
            self.assertEqual(result.duration, 575000)

    @unittest.skipIf(os.name == "nt", "Windows symlink privileges vary")
    def test_a_linked_detector_folder_is_rejected(self):
        self.root.mkdir(parents=True)
        (self.root / "detectors").symlink_to(self.temp, target_is_directory=True)
        with self.assertRaises(self.engine.EngineFailure) as error:
            self.prepare()
        self.assertEqual(error.exception.code, "INVALID_INPUT")
        self.fetch.assert_not_called()

    def test_cli_receives_only_verified_files_and_derived_files_stay_in_the_attempt(self):
        self.populate()
        extras = ("detector.pth", "restore/detector.pth", "detectors/detector-v2/detector.pth",
                  "detectors/detector-v2/detector.sha256", "detector.json.part", "unrelated.txt")
        for name in extras:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"keep")
        av = MagicMock()
        av.open.return_value.__enter__.return_value.streams.video = [
            SimpleNamespace(average_rate=Fraction(30), frames=3)
        ]

        def inspect(command, env, **_):
            staged = Path(env["KUKKIRI_WEIGHTS"])
            self.assertEqual(str(staged), command[command.index("--weights") + 1])
            self.assertEqual(env["KUKKIRI_DETECTOR"], "v2")
            self.assertEqual(env["KUKKIRI_DEVICE"], "mps")
            self.assertEqual(env["HF_HUB_OFFLINE"], "1")
            self.assertEqual({p.relative_to(staged).as_posix() for p in staged.rglob("*") if p.is_file()},
                             self.payloads.keys())
            (staged / "detector.pth").write_bytes(b"derived")
            self.staged = staged
            raise InterruptedError("fake CLI inspected")

        self.popen.side_effect = inspect
        with self.assertRaisesRegex(InterruptedError, "fake CLI inspected"):
            self.engine.run_kukkiri_cli(self.session, self.request(private=True), (av, None, None))
        self.assertFalse(self.staged.exists())
        self.assertTrue(all((self.root / name).read_bytes() == b"keep" for name in extras))
        self.fetch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
