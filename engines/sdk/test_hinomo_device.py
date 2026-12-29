"""Unit tests for shared CUDA / ROCm device helpers."""

import os
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hinomo_device  # noqa: E402


class FakeCudaOom(RuntimeError):
    pass


def _fake_torch(*, available=True, hip=None):
    cleared = []
    cuda = SimpleNamespace(
        is_available=lambda: available,
        OutOfMemoryError=FakeCudaOom,
        empty_cache=lambda: cleared.append(True),
    )
    return SimpleNamespace(cuda=cuda, version=SimpleNamespace(hip=hip)), cleared


class TestHinomoDevice(unittest.TestCase):
    def test_seedvr2_temporal_convolution_matches_conv3d(self):
        try:
            import torch
        except ImportError:
            self.skipTest("torch required for convolution equivalence")
        import seedvr2_runner as runner

        x = torch.randn(2, 4, 7, 10, 12, dtype=torch.float64)
        for kernel, stride, padding, dilation, groups in [
            (1, 1, 0, 1, 1),
            (3, (1, 2, 2), (0, 1, 1), 1, 1),
            ((2, 3, 3), (2, 1, 1), 1, (2, 1, 1), 2),
        ]:
            layer = torch.nn.Conv3d(4, 6, kernel, stride, padding, dilation, groups).double()
            expected = layer(x)
            actual = runner._conv3d_as_2d(layer, x, layer.weight, layer.bias)
            torch.testing.assert_close(actual, expected)
        original = torch.nn.Conv3d._conv_forward
        with self.assertRaisesRegex(RuntimeError, "cancel"):
            with runner._seedvr2_convolutions(torch, True):
                raise RuntimeError("cancel")
        self.assertIs(torch.nn.Conv3d._conv_forward, original)

    def test_seedvr2_windows_hip_allocator_and_gfx1030_compute_dtype(self):
        import seedvr2_runner as runner

        script = Path(__file__).resolve()
        request = runner.parse_request({
            "source_media": str(script), "output_path": str(script.with_suffix(".mkv")),
            "private_mode": True, "params": {"precision": "fp8"},
        }, {})
        torch, _ = _fake_torch(hip="7.17")
        torch.float16 = object()
        torch.cuda.get_device_properties = lambda _: SimpleNamespace(gcnArchName="gfx1030:sramecc-")
        cli = Mock(__file__=str(script))
        cli.setup_generation_context.return_value = {}
        with patch.dict(sys.modules, {"torch": torch, "inference_cli": cli}), \
                patch.object(sys, "platform", "win32"), patch.object(sys, "path", sys.path.copy()), \
                patch.object(runner, "seed_script", return_value=script), patch.dict(os.environ):
            os.environ.pop("PYTORCH_CUDA_ALLOC_CONF", None)
            runner.build_seedvr2_batch_upscaler(
                request, (None, None, None), (script.parent, "seedvr2_ema_3b_fp8_e4m3fn.safetensors")
            )
            self.assertEqual(os.environ["PYTORCH_CUDA_ALLOC_CONF"], "backend:native")
            self.assertIs(cli.setup_generation_context.return_value["compute_dtype"], torch.float16)

    def test_is_rocm_detects_hip_version(self):
        rocm_torch, _ = _fake_torch(hip="10.4.20261228")
        cuda_torch, _ = _fake_torch(hip=None)
        self.assertTrue(hinomo_device.is_rocm(rocm_torch))
        self.assertFalse(hinomo_device.is_rocm(cuda_torch))

    def test_select_torch_device_modes(self):
        gpu_torch, _ = _fake_torch(available=True)
        cpu_torch, _ = _fake_torch(available=False)
        self.assertEqual(hinomo_device.select_torch_device(gpu_torch, "auto"), "cuda")
        self.assertEqual(hinomo_device.select_torch_device(gpu_torch, "rocm"), "cuda")
        self.assertEqual(hinomo_device.select_torch_device(gpu_torch, "cuda"), "cuda")
        self.assertEqual(hinomo_device.select_torch_device(gpu_torch, "cpu"), "cpu")
        self.assertEqual(hinomo_device.select_torch_device(cpu_torch, "auto"), "cpu")
        with self.assertRaisesRegex(RuntimeError, "ROCm"):
            hinomo_device.select_torch_device(cpu_torch, "rocm")
        with self.assertRaisesRegex(RuntimeError, "CUDA"):
            hinomo_device.select_torch_device(cpu_torch, "cuda")
        with self.assertRaises(ValueError):
            hinomo_device.select_torch_device(gpu_torch, "tpu")

    def test_is_gpu_oom_detects_cuda_and_hip(self):
        torch_mod, cleared = _fake_torch(available=True)
        self.assertTrue(hinomo_device.is_gpu_oom(MemoryError("oom"), torch_mod))
        self.assertTrue(hinomo_device.is_gpu_oom(FakeCudaOom("oom"), torch_mod))
        self.assertTrue(hinomo_device.is_gpu_oom(RuntimeError("HIP out of memory"), torch_mod))
        self.assertTrue(hinomo_device.is_gpu_oom(RuntimeError("miopenStatusAllocFailed"), torch_mod))
        self.assertFalse(hinomo_device.is_gpu_oom(ValueError("bad input"), torch_mod))
        hinomo_device.empty_gpu_cache(torch_mod)
        self.assertEqual(cleared, [True])

    def test_supports_int_mm_probes_and_handles_runtime_error(self):
        def _make(int_mm_fn, available=True):
            synced = []
            return SimpleNamespace(
                _int_mm=int_mm_fn,
                int8="int8",
                zeros=lambda shape, device=None, dtype=None: (shape, device, dtype),
                cuda=SimpleNamespace(
                    is_available=lambda: available,
                    synchronize=lambda: synced.append(True),
                ),
            ), synced

        ok_torch, synced = _make(lambda a, b: (a, b))
        self.assertTrue(hinomo_device.supports_int_mm(ok_torch))
        self.assertEqual(synced, [True])

        def _boom(_a, _b):
            raise RuntimeError("HIPBLAS_STATUS_INVALID_VALUE")

        fail_torch, _ = _make(_boom)
        self.assertFalse(hinomo_device.supports_int_mm(fail_torch))

        no_gpu_torch, _ = _make(lambda a, b: (a, b), available=False)
        self.assertFalse(hinomo_device.supports_int_mm(no_gpu_torch))

        no_op_torch, _ = _make(None)
        self.assertFalse(hinomo_device.supports_int_mm(no_op_torch))

    def test_patch_kukkiri_ltx_int8_linear_noop_on_cuda_or_when_int_mm_supported(self):
        class FakeInt8Linear:
            pass

        fake_ltx = SimpleNamespace(Int8Linear=FakeInt8Linear)
        cuda_torch, _ = _fake_torch(hip=None)
        self.assertFalse(hinomo_device.patch_kukkiri_ltx_int8_linear(cuda_torch, fake_ltx))
        self.assertFalse(getattr(FakeInt8Linear, "_hinomo_patched", False))

        rocm_torch, _ = _fake_torch(hip="7.17")
        with patch.object(hinomo_device, "supports_int_mm", return_value=True):
            self.assertFalse(hinomo_device.patch_kukkiri_ltx_int8_linear(rocm_torch, fake_ltx))
        self.assertFalse(getattr(FakeInt8Linear, "_hinomo_patched", False))

        # The fork tests direct rocBLAS itself, independently of torch._int_mm.
        native = SimpleNamespace(Int8Linear=FakeInt8Linear, _gfx1030_linear=Mock())
        with patch.object(hinomo_device, "supports_int_mm", return_value=False) as probe:
            self.assertFalse(hinomo_device.patch_kukkiri_ltx_int8_linear(rocm_torch, native))
            probe.assert_not_called()
        self.assertFalse(getattr(FakeInt8Linear, "_hinomo_patched", False))

    def test_patched_int8_linear_matches_fp32_reference(self):
        try:
            import torch
        except ImportError:
            self.skipTest("torch required for Int8Linear equivalence")

        class FakeInt8Linear(torch.nn.Module):
            ROWS = 40

            def __init__(self, in_features, out_features, with_bias, with_lora):
                super().__init__()
                self.in_features = in_features
                self.out_features = out_features
                self.register_buffer("weight", torch.randint(-100, 100, (out_features, in_features), dtype=torch.int8))
                self.register_buffer("weight_scale", torch.rand(out_features, dtype=torch.float32) * 0.02 + 0.001)
                self.bias = torch.nn.Parameter(torch.randn(out_features, dtype=torch.bfloat16)) if with_bias else None
                if with_lora:
                    self.register_buffer("lora_a", torch.randn(4, in_features, dtype=torch.bfloat16) * 0.05)
                    self.register_buffer("lora_b", torch.randn(out_features, 4, dtype=torch.bfloat16) * 0.05)
                    self.lora_scale = 0.75
                else:
                    self.register_buffer("lora_a", None)
                    self.register_buffer("lora_b", None)
                    self.lora_scale = 0.0

            def forward(self, x):
                raise AssertionError("unpatched forward should not be called")

        fake_ltx = SimpleNamespace(Int8Linear=FakeInt8Linear)
        with patch.object(hinomo_device, "is_rocm", return_value=True), \
                patch.object(torch.cuda, "is_available", return_value=True), \
                patch.object(hinomo_device, "supports_int_mm", return_value=False):
            self.assertTrue(hinomo_device.patch_kukkiri_ltx_int8_linear(torch, fake_ltx))
            # Calling twice is a no-op
            self.assertFalse(hinomo_device.patch_kukkiri_ltx_int8_linear(torch, fake_ltx))

        for batch_rows in (8, 32, 65):
            for with_bias in (False, True):
                for with_lora in (False, True):
                    layer = FakeInt8Linear(16, 24, with_bias, with_lora)
                    x = torch.randn(batch_rows, 16, dtype=torch.bfloat16)
                    actual = layer(x)
                    expected = x.float() @ (layer.weight.float() * layer.weight_scale[:, None]).t()
                    if with_lora:
                        expected = expected + (x.float() @ layer.lora_a.float().t() @ layer.lora_b.float().t()) * layer.lora_scale
                    expected = expected.to(torch.bfloat16)
                    if with_bias:
                        expected = expected + layer.bias
                    self.assertEqual(actual.dtype, torch.bfloat16)
                    self.assertEqual(actual.shape, (batch_rows, 24))
                    torch.testing.assert_close(actual.float(), expected.float(), atol=0.1, rtol=0.05)

    def test_run_kukkiri_cli_selects_discrete_gpu_before_importing_torch(self):
        order = []
        fake_device = SimpleNamespace(use_discrete_amd_gpu=lambda: order.append("use_discrete_amd_gpu"))
        fake_cli = SimpleNamespace(main=lambda: (order.append(("cli", list(sys.argv))), 0)[1])
        fake_kukkiri = SimpleNamespace(device=fake_device, cli=fake_cli)
        fake_torch = SimpleNamespace(version=SimpleNamespace(hip="7.17"), cuda=SimpleNamespace(is_available=lambda: True))
        real_import = __import__

        def tracking_import(name, globals=None, locals=None, fromlist=(), level=0):
            if name == "torch":
                order.append("import_torch")
                return fake_torch
            return real_import(name, globals, locals, fromlist, level)

        with patch.dict(sys.modules, {
            "kukkiri": fake_kukkiri,
            "kukkiri.device": fake_device,
            "kukkiri.cli": fake_cli,
        }), patch.object(hinomo_device, "patch_kukkiri_ltx_int8_linear", side_effect=lambda t: (order.append("patch"), True)[1]), \
                patch("builtins.__import__", side_effect=tracking_import), \
                patch.object(sys, "argv", ["hinomo_device.py"]):
            sys.modules.pop("torch", None)
            rc = hinomo_device.run_kukkiri_cli(["restore", "in.mp4"])
        self.assertEqual(rc, 0)
        self.assertEqual(order[:3], ["use_discrete_amd_gpu", "import_torch", "patch"])
        self.assertEqual(order[3], ("cli", ["kukkiri", "restore", "in.mp4"]))


if __name__ == "__main__":
    unittest.main()
