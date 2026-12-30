"""Exercise the Mac adapter with local fixtures only. No model or GPU is required."""

import contextlib
import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import cv2
import numpy as np
from PIL import Image


def adapter(backend):
    path = Path(__file__).resolve().parents[1] / "watermark-diffueraser" / "entrypoint.py"
    spec = importlib.util.spec_from_file_location("diffueraser", path)
    module = importlib.util.module_from_spec(spec)
    with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND=backend), patch.object(sys, "path", sys.path.copy()), \
            patch.dict(sys.modules, hinomo_ipc=Mock()):
        spec.loader.exec_module(module)
    return module


class Model:
    def __init__(self, device="mps"):
        self.device = device

    def parameters(self):
        yield SimpleNamespace(device=SimpleNamespace(type="mps"))

    def buffers(self):
        yield SimpleNamespace(device=SimpleNamespace(type=self.device))


class AppleDiffusersTests(unittest.TestCase):
    def setUp(self):
        self.engine = adapter("apple_mps")
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.root = self.base / "models" / "watermark-diffueraser"
        self.index = {
            "_class_name": "StableDiffusionInpaintPipeline",
            "_diffusers_version": "0.44.0",
            "unet": ["diffusers", "UNet2DConditionModel"],
            "vae": ["diffusers", "AutoencoderKL"],
            "scheduler": ["diffusers", "DDIMScheduler"],
            "text_encoder": ["transformers", "CLIPTextModel"],
            "tokenizer": ["transformers", "CLIPTokenizer"],
            "safety_checker": [None, None],
        }
        for name in ("unet", "vae", "scheduler", "text_encoder", "tokenizer"):
            (self.root / name).mkdir(parents=True)
        self.weights = self.root / "unet/diffusion_pytorch_model.safetensors"
        for weight in (self.weights, self.root / "vae/diffusion_pytorch_model.safetensors",
                       self.root / "text_encoder/model.safetensors"):
            weight.write_bytes(b"fixture")
        self.manifest = self.root / "model_index.json"
        self.manifest.write_text(json.dumps(self.index))
        self.enterContext(patch.dict(os.environ, HINOMO_DATA_DIR=str(self.base), PYTORCH_ENABLE_MPS_FALLBACK="0"))
        self.spec = dict(source_media=str(self.base / "source.mkv"), output_path=str(self.base / "out.mkv"),
                         private_mode=True, params={"mask_regions": [[0.25, 0.25, 0.5, 0.5]]})
        Path(self.spec["source_media"]).touch()
        self.torch = SimpleNamespace(backends=SimpleNamespace(mps=SimpleNamespace(is_available=Mock(return_value=True))),
                                     device=str, float16="fp16", nn=SimpleNamespace(Module=Model),
                                     inference_mode=contextlib.nullcontext)
        self.pipe = Mock(components={"unet": Model()})
        self.pipe.to.return_value = self.pipe
        self.loader = Mock(return_value=self.pipe)
        self.xl_loader = Mock(return_value=self.pipe)
        diffusers = SimpleNamespace(StableDiffusionInpaintPipeline=SimpleNamespace(from_pretrained=self.loader),
                                    StableDiffusionXLInpaintPipeline=SimpleNamespace(from_pretrained=self.xl_loader))
        self.enterContext(patch.dict(sys.modules, torch=self.torch, diffusers=diffusers))

    def build(self, **params):
        request = self.engine.parse_request({**self.spec, "params": {**self.spec["params"], **params}})
        return self.engine.build_diffueraser_chunk_inpainter(request, cv2, np)

    def reject(self, code, **params):
        with self.assertRaises(self.engine.EngineFailure) as caught:
            self.build(**params)
        self.assertEqual(caught.exception.code, code)
        self.assertNotIn(str(self.base), str(caught.exception))

    def test_private_local_only_and_frame_shapes(self):
        inpainter = self.build()
        self.loader.assert_called_once_with(str(self.root), torch_dtype="fp16", variant=None,
                                            local_files_only=True, trust_remote_code=False, use_safetensors=True)
        self.assertEqual(os.environ["HF_HUB_OFFLINE"], "1")
        self.assertEqual(os.environ["HF_HUB_DISABLE_TELEMETRY"], "1")
        self.assertEqual(os.environ["USE_HUB_KERNELS"], "0")
        self.pipe.to.assert_called_once_with("mps")
        self.pipe.enable_attention_slicing.assert_called_once_with()
        self.pipe.side_effect = lambda **kw: SimpleNamespace(images=[Image.new("RGB", kw["image"].size, "white")])
        frame = np.zeros((35, 51, 3), dtype=np.uint8)
        boxes = self.engine.region_boxes(self.spec["params"]["mask_regions"], 51, 35, padding=32)
        results = inpainter([frame, frame], boxes, 32)
        self.assertEqual(self.pipe.call_count, 2)
        args = self.pipe.call_args.kwargs
        self.assertEqual((args["width"], args["height"]), (48, 32))
        self.assertEqual(args["image"].size, args["mask_image"].size)
        self.assertEqual(len(results), 2)
        self.assertEqual(results[0].shape, frame.shape)
        self.assertTrue(results[0][17, 25].all())
        self.assertFalse(frame.any())

    def test_explicit_xl_fp16_path(self):
        self.index.update(_class_name="StableDiffusionXLInpaintPipeline",
                          text_encoder_2=["transformers", "CLIPTextModelWithProjection"],
                          tokenizer_2=["transformers", "CLIPTokenizer"])
        self.manifest.write_text(json.dumps(self.index))
        (self.root / "text_encoder_2").mkdir()
        (self.root / "tokenizer_2").mkdir()
        (self.root / "text_encoder_2/model.fp16.safetensors").write_bytes(b"fixture")
        os.environ["HINOMO_DATA_DIR"] = str(self.base / "missing")
        self.build(model_path=str(self.root), device="mps")
        self.loader.assert_not_called()
        self.assertEqual(self.xl_loader.call_args.kwargs["variant"], "fp16")

    def test_no_cpu_fallback(self):
        for device in ("cpu", "cuda"):
            self.reject("INVALID_INPUT", device=device)
        with patch.dict(os.environ, PYTORCH_ENABLE_MPS_FALLBACK="1"):
            self.reject("UNSUPPORTED")
        self.torch.backends.mps.is_available.return_value = False
        self.reject("UNSUPPORTED")
        self.loader.assert_not_called()
        self.torch.backends.mps.is_available.return_value = True
        self.pipe.components["vae"] = Model("cpu")
        self.reject("UNSUPPORTED")
        self.pipe.assert_not_called()

    def test_official_video_checkpoint_never_loads_as_image_model(self):
        self.manifest.unlink()
        (self.root / "unet_main").mkdir()
        (self.root / "brushnet").mkdir()
        self.reject("UNSUPPORTED")
        self.manifest.write_text(json.dumps(self.index))
        self.reject("UNSUPPORTED")
        self.loader.assert_not_called()
        self.xl_loader.assert_not_called()

    def test_rejects_missing_unsafe_or_indirect_weights_before_load(self):
        self.reject("MODEL_MISSING", model_path="repository/model")
        self.reject("MODEL_MISSING", model_path=str(self.root / ".." / self.root.name))
        for name in ("pipeline.py", "unet/unsafe.dylib", "unet/model.bin", "helper.pth",
                     "unet/diffusion_pytorch_model.safetensors.index.json", "text_encoder/adapter_config.json"):
            with self.subTest(name=name):
                path = self.root / name
                path.write_text("raise AssertionError()")
                self.reject("MODEL_MISSING")
                path.unlink()
        self.weights.unlink()
        self.reject("MODEL_MISSING")
        self.loader.assert_not_called()

    @unittest.skipIf(os.name == "nt", "Mac symlink policy")
    def test_model_tree_and_parent_links_are_rejected(self):
        link = self.base / "linked"
        link.symlink_to(self.root.parent, target_is_directory=True)
        self.reject("MODEL_MISSING", model_path=str(link / self.root.name))
        (self.root / "vae/linked.safetensors").symlink_to(self.weights)
        self.reject("MODEL_MISSING")
        self.loader.assert_not_called()

    def test_custom_pipeline_and_component_dispatch_are_rejected(self):
        for extra in ({"_class_name": ["pipeline", "External"]}, {"scheduler": ["os", "system"]},
                      {"custom_pipeline": "remote"}, {"tokenizer": ["transformers", "AutoTokenizer"]}):
            self.manifest.write_text(json.dumps(self.index | extra))
            self.reject("UNSUPPORTED")
        self.manifest.write_text(json.dumps(self.index))
        (self.root / "text_encoder/config.json").write_text('{"auto_map": {}}')
        self.reject("UNSUPPORTED")
        self.loader.assert_not_called()

    def test_mps_oom_survives_pipeline_initialization(self):
        self.loader.side_effect = RuntimeError("MPS backend out of memory")
        with self.assertRaises(RuntimeError) as caught:
            self.build()
        self.assertTrue(self.engine.is_out_of_memory(caught.exception))

    def test_backend_boundary(self):
        self.spec["output_path"] = str(self.base / "legacy.mp4")
        self.reject("INVALID_INPUT")
        other = adapter("cuda")
        self.assertEqual(other.parse_request(self.spec)["output"].suffix, ".mp4")
        self.assertEqual(other.DEVICES, ("auto", "cuda", "cpu"))
        self.assertFalse(other.is_out_of_memory(RuntimeError("MPS backend out of memory")))
