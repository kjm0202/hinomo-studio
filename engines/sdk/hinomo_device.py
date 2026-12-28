"""Shared CUDA / ROCm device selection and OOM helpers for Hinomo Engine sidecars."""

import sys

DEVICES = ("auto", "cuda", "rocm", "cpu")

GPU_OOM_MARKERS = (
    "cuda out of memory",
    "hip out of memory",
    "outofmemoryerror",
    "memoryerror",
    "cublas_status_alloc_failed",
    "cudnn_status_alloc_failed",
    "hip_error_out_of_memory",
    "miopenstatusallocfailed",
    "out of memory",
)


def is_rocm(torch_mod=None):
    """Return True when the loaded PyTorch build targets AMD ROCm / HIP."""
    torch_mod = torch_mod if torch_mod is not None else sys.modules.get("torch")
    if torch_mod is None:
        return False
    return bool(getattr(getattr(torch_mod, "version", None), "hip", None))


def select_torch_device(torch_mod, device_choice):
    """Map a Hinomo device choice ('auto', 'cuda', 'rocm', 'cpu') to a PyTorch device string."""
    if device_choice not in DEVICES:
        raise ValueError("params.device must be auto, cuda, rocm or cpu")
    if device_choice == "cpu":
        return "cpu"
    gpu_available = bool(torch_mod.cuda.is_available())
    if device_choice in ("cuda", "rocm") and not gpu_available:
        label = "ROCm" if device_choice == "rocm" else "CUDA"
        raise RuntimeError(f"{label} was requested but is not available")
    if device_choice == "auto":
        return "cuda" if gpu_available else "cpu"
    return "cuda"


def is_gpu_oom(error, torch_mod=None):
    """Detect CPU, CUDA, or HIP/ROCm out-of-memory exceptions."""
    if isinstance(error, MemoryError):
        return True
    torch_mod = torch_mod if torch_mod is not None else sys.modules.get("torch")
    oom_type = getattr(getattr(torch_mod, "cuda", None), "OutOfMemoryError", None)
    if oom_type is not None and isinstance(error, oom_type):
        return True
    text = str(error).lower()
    return any(marker in text for marker in GPU_OOM_MARKERS)


def empty_gpu_cache(torch_mod=None):
    """Release cached allocator blocks if a CUDA/ROCm GPU is active."""
    torch_mod = torch_mod if torch_mod is not None else sys.modules.get("torch")
    if torch_mod is not None and torch_mod.cuda.is_available():
        torch_mod.cuda.empty_cache()
