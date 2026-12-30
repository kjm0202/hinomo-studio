import importlib.util
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch


SDK = Path(__file__).resolve().parent
ENTRY = SDK.parent / "upscale-flashvsr-plus" / "entrypoint.py"


def load_entrypoint(backend):
    spec = importlib.util.spec_from_file_location("test_flashvsr_entry", ENTRY)
    module = importlib.util.module_from_spec(spec)
    # The real IPC module owns stdin/stdout. No transport is needed in these tests.
    with patch.dict(os.environ, HINOMO_COMPUTE_BACKEND=backend), patch.object(sys, "path", sys.path[:]):
        with patch.dict(sys.modules, hinomo_ipc=SimpleNamespace()):
            spec.loader.exec_module(module)
    return module


class FlashAdapterTests(unittest.TestCase):
    def setUp(self):
        self.engine = load_entrypoint("apple_mps")
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.spec = dict(source_media=__file__, output_path=str(self.root / "out.mkv"),
                         private_mode=True, params={})

    def test_rejects_incompatible_options_before_loading(self):
        for params in ({"device": "cpu"}, {"device": "cuda"}, {"attention": "flash_attn"}):
            with self.subTest(params=params), self.assertRaises(self.engine.video.EngineFailure) as exc:
                self.engine.parse_request({**self.spec, "params": params})
            self.assertEqual(exc.exception.code, "UNSUPPORTED")
        with self.assertRaisesRegex(self.engine.video.EngineFailure, "VideoToolbox"):
            self.engine.parse_request({**self.spec, "output_path": str(self.root / "out.mp4")})

    def test_corrupt_weights_are_never_downloaded_in_private_or_offline_mode(self):
        with patch.dict(os.environ, HINOMO_DATA_DIR=str(self.root)), \
                patch.object(self.engine.video, "download_weight") as download:
            root = self.engine.video.resolve_default_model_dir(self.engine.ENGINE_ID)
            (root / "turbo").mkdir(parents=True)
            (root / "turbo/dit.safetensors").write_bytes(b"not a checkpoint")
            for private, offline in ((True, "0"), (False, "1")):
                with patch.dict(os.environ, HINOMO_OFFLINE=offline):
                    request = self.engine.parse_request({**self.spec, "private_mode": private})
                    with self.assertRaises(self.engine.video.EngineFailure) as exc:
                        self.engine.prepare_model(Mock(), request)
                    self.assertEqual(exc.exception.code, "MODEL_MISSING")
            download.assert_not_called()

    def test_mps_and_cuda_configuration_remain_separate(self):
        torch = Mock()
        torch.device.side_effect = str
        torch.backends.mps.is_available.return_value = True
        torch.cuda.is_available.return_value = True
        api = Mock()
        with patch.object(sys, "path", [str(SDK), *sys.path]), \
                patch.dict(sys.modules, torch=torch, flashvsr_plus=api, apple_flashvsr=Mock()), \
                patch.dict(os.environ, PYTORCH_ENABLE_MPS_FALLBACK="0"):
            for mode, preset, decoder in (("tiny", "turbo", "TCDecoder.ckpt"),
                                          ("tiny-long", "turbo", "TCDecoder.ckpt"),
                                          ("full", "base", "Wan2.1_VAE.pth")):
                self.spec["params"] = {"device": "mps", "mode": mode}
                request = self.engine.parse_request(self.spec)
                self.engine.build_upscaler(request, (None,) * 3, (self.root, preset, decoder))
                config, _ = api.build_inference_pipeline.call_args.args
                options = api.stream_config_for_mode.call_args.kwargs
                self.assertEqual((options["device"], options["attn_kernel"]), ("mps", "sdpa"))
                self.assertEqual(options["cache_offload_mode"], "never")
                self.assertFalse(config.stream_cache_pin_memory)
                self.assertFalse(config.decoder.tiled)
                path = api.ModelPaths.call_args.kwargs["vae" if mode == "full" else "tiny_decoder"]
                self.assertEqual(path, str(self.root / decoder))
            torch.cuda.is_available.assert_not_called()
            for available, fallback in ((False, "0"), (True, "1")):
                torch.backends.mps.is_available.return_value = available
                with patch.dict(os.environ, PYTORCH_ENABLE_MPS_FALLBACK=fallback), \
                        self.assertRaises(self.engine.video.EngineFailure) as exc:
                    self.engine.build_upscaler(request, (None,) * 3, (self.root, preset, decoder))
                self.assertEqual(exc.exception.code, "UNSUPPORTED")
            cuda = load_entrypoint("cuda")
            self.spec["params"] = {"mode": "tiny-long", "attention": "flash_attn"}
            cuda.build_upscaler(cuda.parse_request(self.spec), (None,) * 3,
                                (self.root, "turbo", "TCDecoder.ckpt"))
            options = api.stream_config_for_mode.call_args.kwargs
            self.assertEqual((options["device"], options["attn_kernel"]), ("cuda:0", "triton_block_sparse"))
            self.assertTrue(options["offload_original_cache"])


@unittest.skipUnless(importlib.util.find_spec("torch"), "requires torch for tensor arithmetic")
class FlashMathTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import torch
        with patch.object(sys, "path", [str(SDK), *sys.path]):
            import apple_flashvsr
        cls.torch, cls.adapter = torch, apple_flashvsr

    def test_block_mask_matches_expanded_sdpa(self):
        torch = self.torch
        q = torch.arange(48).float().reshape(1, 2, 6, 4) / 16
        k = torch.arange(64).float().reshape(1, 2, 8, 4) / 32
        mask = torch.tensor([[1, 0, 1, 0], [0, 0, 1, 1], [1, 1, 0, 0]], dtype=torch.bool)
        mask = torch.stack((mask, mask.flip(-1))).unsqueeze(0)
        full_mask = mask.repeat_interleave(2, dim=-2).repeat_interleave(2, dim=-1)
        expected = torch.nn.functional.scaled_dot_product_attention(q, k, -k, attn_mask=full_mask)
        actual = self.adapter._block_sdpa(q, k, -k, kernel="sdpa", block_mask=mask, block_token_size=2)
        torch.testing.assert_close(actual, expected)

    def test_embedding_dtype_and_scoped_restoration(self):
        torch = self.torch
        position = torch.tensor([1000.0], dtype=torch.bfloat16)
        phases = position.double()[:, None] * (10000.0 ** (-torch.arange(128).double() / 128))
        reference = torch.cat((phases.cos(), phases.sin()), -1).to(position.dtype)
        torch.testing.assert_close(self.adapter._time_embedding(256, position), reference, atol=0.0001, rtol=0.01)
        dit, attention = Mock(), Mock()
        saved = dit.sinusoidal_embedding_1d, attention.apply_rope_3d, attention.run_attention
        with patch.dict(sys.modules, models=SimpleNamespace(dit=dit, attention=attention)):
            with self.assertRaisesRegex(RuntimeError, "stop"), self.adapter._mps_kernels():
                self.assertIs(attention.apply_rope_3d, self.adapter._rope)
                raise RuntimeError("stop")
        self.assertEqual((dit.sinusoidal_embedding_1d, attention.apply_rope_3d, attention.run_attention), saved)

    def test_tiny_decoder_uses_13_then_16_frames(self):
        torch = self.torch
        pipeline = Mock()
        pipeline.config.decoder.kind = "tiny"
        decode = pipeline.bundle.decoder.module.decode_video
        decode.side_effect = lambda _, **kwargs: kwargs["cond"].transpose(1, 2)
        source = torch.arange(49).reshape(1, 1, 49, 1, 1).float()
        latents = [torch.zeros(1, 16, 4, 1, 1)] * 3
        cancelled = threading.Event()
        result = self.adapter._decode(pipeline, source, latents, cancelled)
        self.assertEqual([call.kwargs["cond"].shape[2] for call in decode.call_args_list], [13, 16, 16])
        torch.testing.assert_close(result, 2 * source[:, :, :45] - 1)
        cancelled.set()
        self.assertIsNone(self.adapter._decode(pipeline, source, latents, cancelled))


if __name__ == "__main__":
    unittest.main()
