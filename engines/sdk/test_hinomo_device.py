"""Unit tests for shared CUDA / ROCm device helpers."""

import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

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


if __name__ == "__main__":
    unittest.main()
