"""Offline Lada adapter tests. Only explicitly enabled tests run the models."""

import importlib.util
import os
import sys
import tempfile
import threading
import unittest
from fractions import Fraction
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch


def load_adapter():
    path = Path(__file__).with_name("entrypoint.py")
    spec = importlib.util.spec_from_file_location("lada_adapter", path)
    module = importlib.util.module_from_spec(spec)
    with patch.dict(sys.modules, hinomo_ipc=Mock()), patch.object(sys, "path", sys.path[:]):
        spec.loader.exec_module(module)
    return module


adapter = load_adapter()


class AdapterTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        env = patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="apple_mps", HINOMO_DATA_DIR=str(self.root))
        env.start()
        self.addCleanup(env.stop)
        self.session = Mock(cancelled=threading.Event())
        self.spec = dict(params={}, private_mode=True, source_media=__file__,
                         output_path=str(self.root / "out.mkv"))

    def test_mps_only_managed_models(self):
        for params in ({"device": "cuda"}, {"device": "cpu"}, {"dry_run_restore": True},
                       {"model": "other"}, {"model_path": str(self.root)}, {"allow_download": 1}):
            with self.subTest(params=params), self.assertRaises(adapter.EngineFailure):
                adapter.parse_request({**self.spec, "params": params})
        with self.assertRaises(adapter.EngineFailure):
            adapter.parse_request({**self.spec, "output_path": str(self.root / "out.mp4")})
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="cuda"), self.assertRaises(adapter.EngineFailure):
            adapter.parse_request(self.spec)

    def test_offline_and_private_forbid_downloads(self):
        with patch.object(adapter.video, "download_weight") as download:
            for private, offline, allow in ((True, "0", True), (False, "1", True), (False, "0", False)):
                spec = {**self.spec, "private_mode": private, "params": {"allow_download": allow}}
                with patch.dict(os.environ, HINOMO_OFFLINE=offline), self.assertRaises(adapter.EngineFailure) as exc:
                    adapter.prepare_models(self.session, adapter.parse_request(spec))
                self.assertEqual(exc.exception.code, "MODEL_MISSING")
        download.assert_not_called()

    def test_forward_counter_rejects_cpu(self):
        counts = dict(restorer=0)
        record = adapter._count_forward(counts, "restorer")
        with self.assertRaises(adapter.EngineFailure):
            record(None, (SimpleNamespace(device=SimpleNamespace(type="cpu")),), None)
        record(None, (SimpleNamespace(device=SimpleNamespace(type="mps")),), None)
        self.assertEqual(counts["restorer"], 1)

    def test_reader_uses_only_supported_pyav_arguments_and_restores_class(self):
        class Original:
            def __init__(self, filename):
                self.file = filename

        av = Mock()
        module = SimpleNamespace(VideoReader=Original)
        with patch.dict(sys.modules, {"lada.utils": SimpleNamespace(video_utils=module)}):
            with self.assertRaisesRegex(RuntimeError, "stop"), adapter.video_reader(av):
                reader = module.VideoReader("clip.mkv")
                self.assertIs(reader.__enter__().container, av.open.return_value)
                av.open.assert_called_once_with("clip.mkv")
                stream = SimpleNamespace(start_time=450000, time_base=Fraction(1, 90000))
                reader.container.streams.video = [stream]
                reader.seek(100_000_000)
                reader.container.seek.assert_called_once_with(459000, backward=True, stream=stream)
                raise RuntimeError("stop")
            self.assertIs(module.VideoReader, Original)

    def test_cancel_during_weight_preparation_stops_before_model_import(self):
        self.session.cancelled.set()
        with patch.object(adapter, "prepare_models"), patch.object(adapter, "load_models") as load:
            self.assertFalse(adapter.run(self.session, adapter.parse_request(self.spec)))
        load.assert_not_called()
        self.assertFalse(Path(self.spec["output_path"]).exists())

    def test_matroska_video_end_excludes_pts_origin_and_longer_audio(self):
        av = MagicMock()
        source = av.open.return_value.__enter__.return_value
        source.format.name = "matroska,webm"
        stream = SimpleNamespace(start_time=5000, time_base=Fraction(1, 1000), duration=None,
                                 metadata={"DURATION": "00:00:07.002000000"})
        source.streams.video = [stream]
        meta = SimpleNamespace(video_file="offset.mkv", duration=8.1)
        self.assertEqual(adapter.video_duration(av, meta), Fraction(2002, 1000))
        stream.metadata.clear()
        self.assertIsNone(adapter.video_duration(av, meta))

    @unittest.skipUnless(importlib.util.find_spec("av") and importlib.util.find_spec("numpy"), "requires PyAV")
    def test_keyframe_preroll_and_exclusive_end_in_ffv1(self):
        import av
        import numpy as np

        request = adapter.parse_request({**self.spec, "clip_range": dict(start_ms=100, end_ms=300)})
        pipeline = Mock()
        pipeline.video_meta_data = SimpleNamespace(
            video_fps_exact=Fraction(10), video_width=32, video_height=24,
            start_pts=50, time_base=Fraction(1, 1000),
        )
        frames = []
        for index in range(5):
            tensor = Mock()
            tensor.cpu.return_value.numpy.return_value = np.full((24, 32, 3), [index, 30, 90], dtype=np.uint8)
            frames.append((tensor, index * 100 + 50))
        pipeline.__iter__ = Mock(return_value=iter(frames))
        counts = {"detector": 2, "restorer": 0}
        self.assertTrue(adapter.encode_frames(self.session, request, pipeline, av, counts))
        pipeline.start.assert_called_once_with(start_ns=100_000_000)
        pipeline.stop.assert_called_once()
        self.assertIn("BasicVSR++=0", self.session.progress.call_args.args[2])
        with av.open(str(request["output"])) as source:
            self.assertEqual(source.streams.video[0].codec_context.name, "ffv1")
            pixels = [frame.to_ndarray(format="bgr24")[0, 0].tolist() for frame in source.decode(video=0)]
        self.assertEqual(pixels, [[1, 30, 90], [2, 30, 90]])

    @unittest.skipUnless(importlib.util.find_spec("av") and importlib.util.find_spec("numpy"), "requires PyAV")
    def test_vfr_pts_and_last_packet_duration_in_ffv1(self):
        import av
        import numpy as np

        for clip, expected, duration in [
            (None, [0, 100, 390, 530], 787),
            (dict(start_ms=100, end_ms=470), [0, 290], 370),
        ]:
            with self.subTest(clip=clip):
                request = adapter.parse_request({**self.spec, "clip_range": clip,
                                                 "output_path": str(self.root / f"{duration}.mkv")})
                pipeline = Mock()
                pipeline.video_meta_data = SimpleNamespace(
                    video_fps_exact=Fraction(30000, 1001), video_width=32, video_height=24,
                    frames_count=4, start_pts=450000, time_base=Fraction(1, 90000), duration=0.787,
                )
                tensor = Mock()
                tensor.cpu.return_value.numpy.return_value = np.zeros((24, 32, 3), dtype=np.uint8)
                pipeline.__iter__ = Mock(return_value=iter(
                    (tensor, 450000 + ms * 90) for ms in (0, 100, 390, 530)
                ))
                counts = {"detector": 1, "restorer": 0}
                self.assertTrue(adapter.encode_frames(self.session, request, pipeline, av, counts))
                with av.open(str(request["output"])) as source:
                    self.assertEqual([f.pts for f in source.decode(video=0)], expected)
                    self.assertEqual(source.duration, duration * 1000)


@unittest.skipUnless(os.getenv("HINOMO_TEST_LADA_MPS") == "1", "explicit local MPS model test")
class ModelTests(unittest.TestCase):
    def test_detector_and_direct_basicvsrpp(self):
        # A synthetic pattern need not trigger YOLO. Check the two networks independently.
        session = Mock(cancelled=threading.Event())
        with tempfile.TemporaryDirectory() as scratch:
            request = adapter.parse_request(dict(
                params={"allow_download": False}, private_mode=True,
                source_media=__file__, output_path=str(Path(scratch) / "unused.mkv"),
            ))
            root = adapter.prepare_models(session, request)
            with patch.dict(os.environ):
                device, detector, restorer, _, counts = adapter.load_models(root, scratch)
                import torch
                coords = torch.arange(16)
                cells = (coords[:, None] * 19 + coords[None, :] * 37) % 256
                pattern = torch.stack((cells, 255 - cells, cells.flip(0)), dim=-1).byte()
                pattern = pattern.repeat_interleave(16, 0).repeat_interleave(16, 1)
                frames = [pattern, pattern.roll(4, 1)]
                results = detector.inference_and_postprocess(detector.preprocess(frames), frames)
                self.assertEqual(len(results), 2)
                restored = restorer.restore(frames)
                self.assertEqual(len(restored), 2)
                self.assertEqual(counts, {"detector": 1, "restorer": 1})
                for prediction, original in zip(restored, frames):
                    self.assertEqual(prediction.device.type, "mps")
                    self.assertEqual(prediction.shape, original.shape)
                    self.assertTrue((prediction != original.to(device)).any().item())


@unittest.skipUnless(os.getenv("HINOMO_TEST_LADA_MPS") == "1", "explicit local MPS pipeline test")
class PipelineTests(unittest.TestCase):
    mosaic = (slice(142, 242), slice(260, 380))

    def pixelated_still_life(self):
        """Draw three shaded spheres and pixelate the central 120×100 patch in 10×10 blocks."""
        import cv2
        import numpy as np

        height, width = 384, 640
        y, x = np.indices((height, width), dtype=np.float32)
        rng = np.random.default_rng(1219)

        def texture(n):
            return cv2.resize(rng.standard_normal((n, 2 * n)), (width, height), interpolation=cv2.INTER_CUBIC)

        grain = 2 * texture(12) + texture(35) + rng.normal(0, 1.6, (height, width))
        rgb = np.array([214, 201, 180]) - (0.15 * y + 0.05 * x)[..., None]
        table = 0.22 * (y - 233) + 3 * np.sin(0.31 * y + 0.04 * x)
        rgb[y > 233] = [144, 101, 71] + table[y > 233, None]
        for cx, cy, radius, color in [
            (447, 224, 68, [39, 111, 104]),
            (266, 180, 105, [166, 82, 22]),
            (339, 266, 53, [96, 37, 21]),
        ]:
            u, v = (x - cx) / radius, (y - cy) / radius
            shadow = np.exp(-(0.7 * (u - 0.46) ** 2 + 19 * (v - 0.91) ** 2))
            rgb *= 1 - 0.57 * shadow[..., None]
            z = np.sqrt(np.maximum(0, 1 - u * u - v * v))
            diffuse = np.maximum(0, -0.54 * u - 0.7 * v + 0.46 * z)
            highlight = np.maximum(0, -0.32 * u - 0.41 * v + 0.851 * z) ** 55
            rgb[z > 0] = (0.36 + 0.91 * diffuse[z > 0, None]) * color + 82 * highlight[z > 0, None] + 6

        frame = cv2.cvtColor(np.clip(rgb + grain[..., None], 0, 255).astype(np.uint8), cv2.COLOR_RGB2BGR)
        patch = frame[self.mosaic]
        cells = cv2.resize(patch, (12, 10), interpolation=cv2.INTER_AREA)
        patch[:] = cv2.resize(cells, (120, 100), interpolation=cv2.INTER_NEAREST)
        return frame

    def test_automatic_detection_through_basicvsrpp_and_ffv1(self):
        """Exercise the unmodified detector, scene grouping, restoration and blending."""
        import av
        import numpy as np

        session = Mock(cancelled=threading.Event())
        with tempfile.TemporaryDirectory() as scratch, patch.dict(os.environ):
            source = Path(scratch) / "blocks.mkv"
            output = Path(scratch) / "restored.mkv"
            pattern = self.pixelated_still_life()
            frames = [pattern] * 4
            height, width = pattern.shape[:2]
            with av.open(str(source), "w") as sink:
                stream = sink.add_stream("ffv1", rate=4)
                context = stream.codec_context
                context.width, context.height, context.pix_fmt = width, height, "bgr0"
                for index, pixels in enumerate(frames):
                    frame = av.VideoFrame.from_ndarray(pixels, format="bgr24").reformat(format="bgr0")
                    frame.pts, frame.time_base = index, Fraction(1, 4)
                    for packet in stream.encode(frame):
                        sink.mux(packet)
                for packet in stream.encode(None):
                    sink.mux(packet)

            request = adapter.parse_request(dict(
                params={"allow_download": False}, private_mode=True,
                source_media=str(source), output_path=str(output),
            ))
            root = adapter.prepare_models(session, request)
            device, detector, restorer, padding, counts = adapter.load_models(root, scratch)
            from lada.restorationpipeline.frame_restorer import FrameRestorer

            pipeline = FrameRestorer(device, str(source), 30, adapter.MODEL, detector, restorer, padding)
            with adapter.video_reader(av):
                self.assertTrue(adapter.encode_frames(session, request, pipeline, av, counts))
            self.assertEqual(counts, {"detector": 1, "restorer": 1})

            with av.open(str(output)) as video:
                self.assertEqual(video.streams.video[0].codec_context.name, "ffv1")
                self.assertEqual(len(video.streams.audio), 0)
                restored = [frame.to_ndarray(format="bgr24") for frame in video.decode(video=0)]
            self.assertEqual(len(restored), len(frames))
            for index, (before, after) in enumerate(zip(frames, restored)):
                with self.subTest(frame=index):
                    self.assertEqual(after.shape, before.shape)
                    changed = np.any(after != before, axis=2)
                    self.assertGreater(changed[self.mosaic].mean(), 0.5, "mosaic mostly unchanged")
                    # Allow the 256px crop and a small margin for box rounding and feathering.
                    changed[48:336, 176:464] = False
                    self.assertFalse(changed.any(), "pixels far outside the mosaic were modified")


if __name__ == "__main__":
    unittest.main()
