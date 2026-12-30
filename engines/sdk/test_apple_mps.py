import importlib.util
import os
import sys
import tempfile
import threading
import unittest
from fractions import Fraction
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import apple_mps
import seedvr2_runner


class AppleDeviceTests(unittest.TestCase):
    def test_mps_requires_a_real_device_and_disabled_fallback(self):
        torch = SimpleNamespace(
            backends=SimpleNamespace(mps=SimpleNamespace(is_available=lambda: True)), device=str
        )
        for requested in ("cuda", "cpu"):
            with self.assertRaises(RuntimeError):
                apple_mps.require_mps(torch, requested, RuntimeError)
        for setting in ("1", "true", "2", ""):
            with patch.dict(os.environ, PYTORCH_ENABLE_MPS_FALLBACK=setting):
                with self.assertRaises(RuntimeError):
                    apple_mps.require_mps(torch, "auto", RuntimeError)
        with patch.dict(os.environ, PYTORCH_ENABLE_MPS_FALLBACK="0"):
            self.assertEqual(apple_mps.require_mps(torch, "auto", RuntimeError), "mps")
            torch.backends.mps.is_available = lambda: False
            with self.assertRaises(RuntimeError):
                apple_mps.require_mps(torch, "mps", RuntimeError)

    def test_mps_oom_is_distinguished_from_an_unsupported_operation(self):
        error = RuntimeError("MPS backend out of memory (MPS allocated ...)")
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="apple_mps"):
            self.assertTrue(seedvr2_runner.is_out_of_memory(error))
            self.assertFalse(seedvr2_runner.is_out_of_memory(RuntimeError("unimplemented operator")))
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="cuda"):
            self.assertFalse(seedvr2_runner.is_out_of_memory(error))


def load_engine(relative, engine="stt-kotoba-whisper"):
    root = Path(__file__).resolve().parents[1]
    spec = importlib.util.spec_from_file_location("test_adapter", root / engine / relative)
    module = importlib.util.module_from_spec(spec)
    with patch.object(sys, "path", sys.path.copy()), patch.dict(sys.modules, hinomo_ipc=SimpleNamespace()):
        spec.loader.exec_module(module)
    return module


@unittest.skipUnless(importlib.util.find_spec("av") and importlib.util.find_spec("numpy"), "requires PyAV")
class ClipTimingTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="apple_mps"))
        self.session = Mock(cancelled=threading.Event())

    def test_audio_starts_at_nonzero_pts_and_clip_cuts_through_packets(self):
        import av
        import numpy as np

        path = self.root / "audio.mkv"
        values = np.arange(16000, dtype=np.int16)
        with av.open(str(path), "w") as output:
            stream = output.add_stream("pcm_s16le", rate=16000)
            stream.codec_context.layout = "mono"
            for i in range(0, len(values), 1024):
                frame = av.AudioFrame.from_ndarray(values[None, i:i+1024], format="s16", layout="mono")
                frame.sample_rate = 16000
                frame.pts, frame.time_base = 80000 + i, Fraction(1, 16000)
                for packet in stream.encode(frame):
                    output.mux(packet)
            for packet in stream.encode(None):
                output.mux(packet)
        with av.open(str(path)) as source:
            self.assertEqual(source.start_time, 5_000_000)
        for engine in ("stt-whisperx", "stt-kotoba-whisper"):
            with self.subTest(engine=engine):
                adapter = load_engine("entrypoint.py", engine)
                audio = adapter.extract_mono_audio(av, np, path, dict(start_ms=321, end_ms=853))
                np.testing.assert_array_equal(audio, values[321*16:853*16] / 32768)

    def test_nonzero_origin_and_vfr_survive_video_batches(self):
        import av
        import numpy as np

        source = self.root / "video.mkv"
        with av.open(str(source), "w") as output:
            stream = output.add_stream("ffv1", rate=10)
            ctx = stream.codec_context
            ctx.width, ctx.height, ctx.pix_fmt = 32, 24, "bgr0"
            ctx.time_base = Fraction(1, 1000)
            for i, ms in enumerate((0, 100, 390, 530, 700)):
                frame = av.VideoFrame.from_ndarray(np.full((24, 32, 3), i, dtype=np.uint8), format="rgb24")
                frame.pts, frame.time_base = 5000 + ms, ctx.time_base
                for packet in stream.encode(frame):
                    output.mux(packet)
            for packet in stream.encode(None):
                output.mux(packet)

        clip = dict(start_ms=100, end_ms=700)
        modules = (av, None, np)

        def upscale_frame(frame, session):
            return frame.repeat(2, axis=0).repeat(2, axis=1)

        def upscale_batch(frames, session):
            return [upscale_frame(frame, session) for frame in frames]

        for name in ("upscale", "upscale-tspan", "upscale-flashvsr-plus", "watermark-propainterx", "watermark-lama"):
            with self.subTest(engine=name):
                output = self.root / f"{name}.mkv"
                request = dict(source=source, output=output, clip_range=clip)
                if name == "upscale":
                    request.update(target=2, batch_size=2)
                    seedvr2_runner.encode_frames(self.session, name, request, modules, lambda scale: upscale_batch)
                elif name == "upscale-tspan":
                    engine = load_engine("entrypoint.py", name)
                    request = engine.parse_request(dict(
                        source_media=source, output_path=output, clip_range=clip, private_mode=True,
                        params=dict(scale=4, device="mps", output_size=dict(width=54, height=36)),
                    ))
                    with patch.object(engine, "build_spandrel_upscaler", return_value=upscale_frame), \
                            patch.object(apple_mps, "verified_weight", return_value=Path(__file__)) as weight:
                        self.assertEqual(engine.run(self.session, request), 0)
                    self.assertEqual(weight.call_args.args[2], "tspan_2x.pth")
                    self.session.result.assert_called_once_with(output)
                    self.session.progress.assert_called_with(3, 3, engine.PROGRESS_MESSAGE)
                elif name == "upscale-flashvsr-plus":
                    engine = load_engine("entrypoint.py", name)
                    request = engine.parse_request(dict(
                        source_media=source, output_path=output, clip_range=clip, private_mode=True,
                        params=dict(scale=2, device="mps", output_size=dict(width=78, height=50),
                                    dry_run_upscale=True),
                    ))
                    engine.video.run(self.session, name, request, engine.prepare_model, engine.build_upscaler)
                    self.assertEqual(request["scale"], 4)
                elif name == "watermark-propainterx":
                    engine = load_engine("entrypoint.py", name)
                    _, _, params = engine.parse_request(dict(
                        source_media=source, output_path=output, private_mode=True,
                        params=dict(mask_regions=[[0, 0, 0.2, 0.2]], subvideo_length=2),
                    ))
                    with patch.object(engine, "inpaint"), patch.object(engine.wm, "render_mask"):
                        engine.encode(self.session, source, output, clip, params, None, lambda *_: [])
                else:
                    engine = load_engine("entrypoint.py", name)
                    request.update(regions=[], padding=0)
                    engine.encode_frames(self.session, request, modules, lambda: None)
                with av.open(str(output)) as result:
                    frames = list(result.decode(video=0))
                    self.assertEqual([f.pts for f in frames], [0, 290, 430])
                    self.assertEqual([f.duration for f in frames], [290, 140, 170])
                    self.assertEqual([f.to_ndarray(format="rgb24")[0, 0, 0] for f in frames], [1, 2, 3])
                    if name.startswith("upscale"):
                        size = {"upscale": (64, 48), "upscale-tspan": (54, 36), "upscale-flashvsr-plus": (78, 50)}
                        frame = frames[0]
                        self.assertEqual((frame.width, frame.height, frame.format.name), (*size[name], "bgr0"))
                    self.assertEqual(result.duration, 600000)

    def test_fractional_rate_has_no_cumulative_millisecond_drift(self):
        import av
        import numpy as np

        rate = Fraction(30000, 1001)
        path = self.root / "ntsc.mkv"
        with av.open(str(path), "w") as output:
            stream = output.add_stream("ffv1", rate=rate)
            ctx = stream.codec_context
            ctx.width, ctx.height, ctx.pix_fmt = 32, 24, "bgr0"
            writer = seedvr2_runner.VideoWriter(output, stream, rate, preserve_pts=True)
            for i in range(300):
                frame = av.VideoFrame.from_ndarray(np.zeros((24, 32, 3), dtype=np.uint8), format="rgb24")
                writer.write(frame, (i / rate, (i + 1) / rate))
            writer.finish()
        with av.open(str(path)) as source:
            self.assertEqual([f.pts for f in source.decode(video=0)], [round(i * 1000 / rate) for i in range(300)])
            self.assertEqual(source.duration, 10010000)


class KotobaTests(unittest.TestCase):
    def test_clamp_timestamps_to_clip_without_overlap(self):
        adapter = load_engine("macos-arm64/recognize.py")
        result = {"chunks": [
            {"timestamp": (None, 1.01), "text": " はい。 "},
            {"timestamp": (0.98, None), "text": "本当です。"},
            {"timestamp": (3.1, 4.5), "text": "outside"},
        ]}
        self.assertEqual(adapter.timestamp_cues(result, 2999), [
            {"start_ms": 0, "end_ms": 1010, "text": "はい。"},
            {"start_ms": 1010, "end_ms": 2999, "text": "本当です。"},
        ])

    def test_private_apple_jobs_are_bound_to_the_verified_model(self):
        engine = load_engine("entrypoint.py")
        request = {"source_media": __file__, "output_path": __file__ + ".tmp.json",
                   "params": {}, "private_mode": True}
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="apple_mps"):
            parsed = engine.parse_request(request)
            self.assertEqual(parsed["model_id"], "kotoba-tech/kotoba-whisper-v2.0")
            self.assertEqual(parsed["device"], "mps")
            self.assertTrue(parsed["private_mode"])
            for key, value in [("model_id", "other"), ("device", "cpu"),
                               ("language", "en"), ("compute_type", "int8")]:
                with self.assertRaises(engine.EngineFailure):
                    engine.parse_request({**request, "params": {key: value}})
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="cuda"):
            parsed = engine.parse_request(request)
            self.assertEqual(parsed["model_id"], "kotoba-tech/kotoba-whisper-v2.0-faster")
            self.assertEqual(parsed["device"], "cuda")
