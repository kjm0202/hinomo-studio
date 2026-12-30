"""Offline tests for the temporal Mac adapter. No source archives or GPU required."""

import hashlib
import importlib.util
import io
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import numpy as np
from PIL import Image

import seedvr2_runner as sdk

ENGINE = Path(__file__).resolve().parents[1] / "watermark-diffueraser"


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


video = load_module("diffueraser_video", ENGINE / "macos-arm64/video.py")


class TemporalTests(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.code = self.base / "source"
        self.data = self.base / "data"
        self.root = self.data / "models" / video.ENGINE
        self.work = self.base / "work"
        self.session = Mock(cancelled=threading.Event())
        self.request = dict(model_path=None, private_mode=False, allow_download=True)
        self.enterContext(patch.dict(os.environ, HINOMO_DATA_DIR=str(self.data),
                                     HINOMO_MANAGED_DIFFUERASER_DIR=str(self.code),
                                     HINOMO_OFFLINE="0", HF_HUB_OFFLINE="0"))
        self.fetch = self.enterContext(patch("urllib.request.urlopen", side_effect=AssertionError))
        self.name = "diffuEraser/unet_main/sample.safetensors"
        self.sample = b"local verified data"
        self.url = "https://example.invalid/model"
        self.manifest = {self.name: (self.url, hashlib.sha256(self.sample).hexdigest())}

    def prepare(self, **kwargs):
        with patch.object(video, "weight_set", return_value=self.manifest):
            return video.prepare(self.session, {**self.request, **kwargs}, self.work)

    def test_manifest_is_pinned_and_includes_the_prior(self):
        weights = video.weight_set()
        self.assertEqual(len(weights), 21)
        for name, (url, digest) in weights.items():
            self.assertRegex(digest, "^[0-9a-f]{64}$")
            if name.startswith("propainter/"):
                self.assertEqual(digest, sdk.WEIGHT_SETS["watermark-propainterx"][name.split("/")[1]])
                self.assertIn("/ProPainter/releases/download/v0.1.0/", url)
            else:
                self.assertRegex(url, r"^https://huggingface\.co/[^/]+/[^/]+/resolve/[a-f0-9]{40}/")
        self.assertIn("diffuEraser/brushnet/diffusion_pytorch_model.safetensors", weights)
        self.assertIn("diffuEraser/unet_main/diffusion_pytorch_model.safetensors", weights)
        self.assertIn("PCM_Weights/sd15/pcm_sd15_smallcfg_2step_converted.safetensors", weights)

    def test_source_requires_managed_code_and_mps_preset(self):
        with self.assertRaisesRegex(sdk.EngineFailure, "Reinstall"):
            video.source_dir()
        for name in ("run_diffueraser.py", "diffueraser/diffueraser.py", "propainter/inference.py"):
            path = self.code / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        self.assertEqual(video.source_dir(), self.code)
        for param, invalid in (("chunk_frames", 16), ("padding", 2), ("max_img_size", 960),
                               ("num_inference_steps", 1)):
            request = dict(chunk_frames=22, padding=0, max_img_size=512, num_inference_steps=2)
            request[param] = invalid
            with self.assertRaisesRegex(sdk.EngineFailure, "22-frame"):
                video.run(self.session, request)
        self.fetch.assert_not_called()

    def test_apple_never_substitutes_the_image_pipeline(self):
        with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND="apple_mps", HINOMO_DIFFUSERS_COMPAT="1"), \
                patch.object(sys, "path", sys.path.copy()), patch.dict(sys.modules, hinomo_ipc=Mock()):
            module = load_module("apple_video_entry", ENGINE / "entrypoint.py")
            source = self.base / "input.mkv"
            source.touch()
            spec = dict(source_media=str(source), output_path=str(self.base / "out.mkv"),
                        private_mode=True, params={"mask_regions": [[0.1, 0.2, 0.3, 0.4]]})
            req = module.parse_request(spec)
            self.assertTrue(req["video_mode"] and req["private_mode"])
            self.assertEqual((req["chunk_frames"], req["padding"], req["max_img_size"]), (22, 0, 512))
            spec["params"]["allow_download"] = "yes"
            with self.assertRaises(module.EngineFailure):
                module.parse_request(spec)

    def test_private_offline_and_custom_never_download(self):
        for options in ({"private_mode": True}, {"allow_download": False}, {"model_path": self.root}):
            with self.assertRaisesRegex(sdk.EngineFailure, "missing or invalid"):
                self.prepare(**options)
        for key in ("HINOMO_OFFLINE", "HF_HUB_OFFLINE"):
            with patch.dict(os.environ, {key: "1"}), self.assertRaises(sdk.EngineFailure):
                self.prepare()
        self.fetch.assert_not_called()
        self.assertFalse(self.root.exists())

    def test_verified_download_and_no_executable_files_in_staging(self):
        self.fetch.side_effect = [io.BytesIO(b"corrupt"), io.BytesIO(self.sample)]
        with self.assertRaisesRegex(sdk.EngineFailure, "SHA-256"):
            self.prepare()
        self.assertFalse((self.root / self.name).exists())
        self.assertEqual(list(self.root.rglob("*.part")), [])
        (self.root / "pipeline.py").write_text("raise AssertionError")
        stage = self.prepare()
        self.assertEqual((stage / self.name).read_bytes(), self.sample)
        self.assertFalse((stage / "pipeline.py").exists())
        self.assertEqual(self.fetch.call_count, 2)

    def test_linked_or_overlapping_weights_are_rejected(self):
        path = self.root / self.name
        path.parent.mkdir(parents=True)
        other = self.base / "elsewhere"
        other.write_bytes(self.sample)
        path.symlink_to(other)
        for directory in (self.root, self.code, self.code / "models", self.base):
            with self.assertRaises(sdk.EngineFailure) as failure:
                self.prepare(model_path=directory)
            self.assertEqual(failure.exception.code, "INVALID_INPUT")
        self.fetch.assert_not_called()

    def test_windows_preserve_order_and_only_emit_new_frames(self):
        for count in (0, 1, 7, 21, 22, 23, 40, 41, 73):
            rendered = []
            for window, offset, batch in video.windows((index, index) for index in range(count)):
                self.assertEqual(len(window), 22)
                self.assertEqual(offset, 4 if rendered else 0)
                if offset:
                    self.assertEqual(window[:offset], rendered[-4:])
                self.assertEqual(window[offset:offset + len(batch)], [index for _, index in batch])
                rendered.extend(window[offset:offset + len(batch)])
            self.assertEqual(rendered, list(range(count)))

    def test_two_regions_preserve_every_unmasked_pixel_after_resize(self):
        regions = [(0, 0, 0.0001, 0.001), (0.91, 0.72, 0.09, 0.28)]
        for size in ((33, 29), (641, 361), (360, 640), (1920, 80)):
            scaled = video.inference_size(*size)
            self.assertTrue(all(128 <= x <= 512 and x % 8 == 0 for x in scaled))
            mask = np.asarray(video.mask_for(regions, size))
            self.assertEqual(mask[0, 0], 255)
            self.assertEqual(mask[-1, -1], 255)
            frame = video.composite(Image.new("RGB", size), Image.new("RGB", scaled, "white"),
                                    video.mask_boxes(regions, size))
            np.testing.assert_array_equal(np.asarray(frame)[:, :, 0], mask)

    def test_cancelled_and_failed_calls_restore_the_upstream_module(self):
        self.session.cancelled.set()
        with self.assertRaises(video.Cancelled):
            video.check_cancel(self.session)
        target = Mock(attr="original")
        with self.assertRaises(RuntimeError), video.replace_attribute(target, "attr", "temporary"):
            self.assertEqual(target.attr, "temporary")
            raise RuntimeError()
        self.assertEqual(target.attr, "original")

    def test_spatial_attention_retains_the_time_and_token_axes(self):
        class Frames(np.ndarray):
            def split(self, size):
                return [self[i:i + size] for i in range(0, len(self), size)]

        processor = Mock(side_effect=lambda attn, frames, *args: frames * 2)
        attention = video.SpatialAttention(processor)
        states = np.arange(3 * 1024 * 4).reshape(3, 1024, 4).view(Frames)
        with patch.dict(sys.modules, torch=Mock(cat=np.concatenate)):
            np.testing.assert_array_equal(attention(None, states), states * 2)
        self.assertEqual([c.args[1].shape for c in processor.call_args_list], [(1, 1024, 4)] * 3)
        processor.reset_mock()
        motion = states[:, :22, :]
        attention(None, motion)
        processor.assert_called_once_with(None, motion, None, None, None)
        processor.reset_mock()
        attention(None, states, encoder_hidden_states=motion)
        processor.assert_called_once_with(None, states, motion, None, None)

    def test_safety_checker_has_to_accept_all_exported_frames(self):
        model = Mock()
        frames = [Image.new("RGB", (8, 4), "green"), Image.new("RGB", (8, 4), "red")]

        def reject_second(images, clip_input):
            self.assertEqual(images[1].shape, (4, 8, 3))
            images[1] = np.zeros(images[1].shape)
            return images, [False, True]

        model.pipeline.safety_checker.side_effect = reject_second
        with self.assertRaisesRegex(sdk.EngineFailure, "rejected"):
            video.check_output(model, frames)
        self.assertEqual(frames[1].getpixel((0, 0)), (255, 0, 0))
        model.pipeline.safety_checker.side_effect = None
        for incomplete in [None, [], [False]]:
            model.pipeline.safety_checker.return_value = (None, incomplete)
            with self.assertRaisesRegex(sdk.EngineFailure, "Incomplete"):
                video.check_output(model, frames)
        model.pipeline.safety_checker.return_value = (None, [False, False])
        video.check_output(model, frames)
        model.pipeline.safety_checker = None
        with self.assertRaisesRegex(sdk.EngineFailure, "Missing"):
            video.check_output(model, [Mock()])


if __name__ == "__main__":
    unittest.main()
