"""SeedVR2 worker tests without a GPU, model download or upstream installation."""

import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import seedvr2_runner as seed


class AppleSeedVR2Tests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.source = root / "input.mkv"
        self.source.touch()
        self.script = root / "numz" / "inference_cli.py"
        self.script.parent.mkdir()
        self.script.touch()
        self.models = root / "models"
        self.session = Mock(cancelled=threading.Event())
        self.enterContext(patch.dict(os.environ, {
            "HINOMO_COMPUTE_BACKEND": "apple_mps",
            "HINOMO_DATA_DIR": str(root),
            "HINOMO_SEEDVR2_DIR": str(self.script.parent),
            "HINOMO_OFFLINE": "0",
            "PYTORCH_ENABLE_MPS_FALLBACK": "0",
        }))
        self.download = self.enterContext(patch.object(seed, "download_weight", side_effect=AssertionError))

    def request(self, output="out.mkv", private=True, **params):
        return seed.parse_request({
            "source_media": str(self.source),
            "output_path": str(self.source.with_name(output)),
            "private_mode": private,
            "params": params,
        }, {"precision": "fp8", "batch_size": 5, "blocks_to_swap": 16})

    def mock_runtime(self):
        self.enterContext(patch.object(sys, "path", sys.path.copy()))
        self.torch = Mock()
        self.torch.backends.mps.is_available.return_value = True
        self.cli = Mock(__file__=str(self.script), DEFAULT_VAE="ema_vae_fp16.safetensors")
        self.cli.get_gpu_backend.return_value = "mps"
        self.cli._device_id_to_name.return_value = "mps"

        def parse():
            self.argv = sys.argv.copy()
            return SimpleNamespace()

        self.cli.parse_arguments.side_effect = parse
        self.configuration = Mock()
        self.configuration.find_model_file.side_effect = lambda name, folder: str(Path(folder) / name)
        self.enterContext(patch.dict(sys.modules, {
            "torch": self.torch,
            "inference_cli": self.cli,
            "src.core.model_configuration": self.configuration,
        }))

    def option(self, name):
        return self.argv[self.argv.index("--" + name) + 1]

    def test_mac_defaults_and_weight_sets(self):
        request = self.request()
        self.assertEqual(request["precision"], "fp16")
        self.assertEqual(request["blocks_to_swap"], 0)
        self.assertEqual(request["batch_size"], 1)
        for variant in ("3b", "7b"):
            with self.subTest(variant=variant), patch.object(seed, "prepare_weights") as prepare:
                _, dit = seed.prepare_seedvr2(self.session, variant, request)
                self.assertEqual(dit, f"seedvr2_ema_{variant}_fp16.safetensors")
                _, engine, policy, weights = prepare.call_args.args
                self.assertEqual(engine, f"upscale-seedvr2-{variant}")
                self.assertTrue(policy["private_mode"])
                self.assertEqual({name: sha for name, (_, sha) in weights.items()},
                                 seed.WEIGHT_SETS[f"seed-{variant}-fp16"])
                for name, (url, _) in weights.items():
                    self.assertEqual(url, "https://huggingface.co/numz/SeedVR2_comfyUI/resolve/main/" + name)

    def test_unsupported_mac_options_fail_before_loading(self):
        for params in ({"device": "cpu"}, {"device": "cuda"}, {"precision": "fp8"},
                       {"precision": "bf16"}, {"attention": "flash_attn"},
                       {"blocks_to_swap": 1}, {"output": "out.mp4"}):
            with self.subTest(params=params), self.assertRaises(seed.EngineFailure) as failure:
                self.request(**params)
            self.assertEqual(failure.exception.code, "INVALID_INPUT")

    def test_local_policy_rejects_corrupt_weights_without_download(self):
        for variant in ("3b", "7b"):
            directory = self.models / f"upscale-seedvr2-{variant}"
            directory.mkdir(parents=True)
            (directory / f"seedvr2_ema_{variant}_fp16.safetensors").write_bytes(b"corrupt")
            for private, allow, offline in ((True, True, "0"), (False, False, "0"), (False, True, "1")):
                os.environ["HINOMO_OFFLINE"] = offline
                request = self.request(private=private, allow_download=allow)
                with self.assertRaises(seed.EngineFailure) as failure:
                    seed.prepare_seedvr2(self.session, variant, request)
                self.assertEqual(failure.exception.code, "MODEL_MISSING")
        self.download.assert_not_called()

    def test_unavailable_mps_or_cpu_fallback_stops_before_download(self):
        self.mock_runtime()
        for available, fallback in ((False, "0"), (True, "1")):
            self.torch.backends.mps.is_available.return_value = available
            os.environ["PYTORCH_ENABLE_MPS_FALLBACK"] = fallback
            with self.assertRaises(seed.EngineFailure) as failure:
                seed.prepare_seedvr2(self.session, "3b", self.request(private=False))
            self.assertEqual(failure.exception.code, "UNSUPPORTED")
        self.download.assert_not_called()

    def test_direct_mps_processing_preserves_cache_and_avoids_cli_download(self):
        self.mock_runtime()
        original_argv = sys.argv
        model = self.models, "seedvr2_ema_7b_fp16.safetensors"
        request = self.request(device="mps")
        request["scale"], _ = seed.resolve_target(request["target"], 24, 16)
        upscale = seed.build_seedvr2_batch_upscaler(request, (None, Mock(), Mock()), model)
        self.assertIs(sys.argv, original_argv)
        self.assertEqual(os.environ["PYTORCH_MPS_HIGH_WATERMARK_RATIO"], "1.0")
        self.assertEqual(os.environ["PYTORCH_MPS_LOW_WATERMARK_RATIO"], "0.9")
        self.assertEqual(self.option("dit_model"), model[1])
        self.assertEqual(self.option("attention_mode"), "sdpa")
        self.assertEqual(self.option("blocks_to_swap"), "0")
        self.assertEqual(self.option("dit_offload_device"), "0")
        self.assertEqual(self.option("vae_offload_device"), "0")
        self.assertEqual(self.option("tensor_offload_device"), "none")
        self.assertNotIn("--cuda_device", self.argv)
        self.torch.cuda.is_available.assert_not_called()
        process = self.cli._single_gpu_direct_processing
        process.return_value.shape = (1, 32, 48, 3)
        output = SimpleNamespace(shape=(32, 48, 3))
        process.return_value.float().clamp().mul().round().byte().cpu().numpy.return_value = [output]
        for _ in range(2):
            self.assertEqual(upscale([SimpleNamespace(shape=(16, 24, 3))], self.session), [output])
        first, second = process.call_args_list
        self.assertEqual(first.args[1].resolution, 32)
        self.assertEqual(first.args[2], "0")
        self.assertIs(first.args[3], second.args[3])
        self.cli.main.assert_not_called()
        self.cli.download_weight.assert_not_called()

    def test_unexpected_backend_or_shadowed_weights_stop_before_inference(self):
        self.mock_runtime()
        model = self.models, "seedvr2_ema_3b_fp16.safetensors"
        for backend, code in (("cpu", "UNSUPPORTED"), ("mps", "MODEL_MISSING")):
            self.cli.get_gpu_backend.return_value = backend
            self.configuration.find_model_file.side_effect = lambda name, _: str(self.source.parent / name)
            with self.assertRaises(seed.EngineFailure) as failure:
                seed.build_seedvr2_batch_upscaler(self.request(), (None, None, None), model)
            self.assertEqual(failure.exception.code, code)
        self.cli._single_gpu_direct_processing.assert_not_called()

    def test_cuda_defaults_and_offload_are_unchanged(self):
        self.mock_runtime()
        del os.environ["HINOMO_COMPUTE_BACKEND"]
        with self.assertRaises(seed.EngineFailure):
            self.request(device="mps")
        request = self.request(device="cuda", attention="flash_attn", output="out.mp4")
        self.assertEqual(request["precision"], "fp8")
        self.assertEqual(request["batch_size"], 5)
        self.assertEqual(request["blocks_to_swap"], 16)
        seed.build_seedvr2_batch_upscaler(request, (None, None, None), (self.models, "dit.safetensors"))
        self.torch.backends.mps.is_available.assert_not_called()
        self.torch.cuda.is_available.assert_called_once()
        self.assertEqual(self.option("attention_mode"), "flash_attn_2")
        self.assertEqual(self.option("dit_offload_device"), "cpu")
        self.assertEqual(self.option("vae_offload_device"), "cpu")


if __name__ == "__main__":
    unittest.main()
