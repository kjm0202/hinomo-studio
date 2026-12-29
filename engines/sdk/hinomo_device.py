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


def supports_int_mm(torch_mod, device="cuda"):
    """Return True when torch._int_mm executes cleanly on the active GPU."""
    int_mm = getattr(torch_mod, "_int_mm", None)
    if int_mm is None or not torch_mod.cuda.is_available():
        return False
    try:
        a = torch_mod.zeros((32, 32), device=device, dtype=torch_mod.int8)
        b = torch_mod.zeros((32, 32), device=device, dtype=torch_mod.int8)
        int_mm(a, b)
        torch_mod.cuda.synchronize()
        return True
    except RuntimeError:
        return False


def patch_kukkiri_ltx_int8_linear(torch_mod=None, ltx_mod=None):
    """Only supply the dequantization fallback for older Kukkiri installations."""
    if torch_mod is None:
        import torch as torch_mod
    if not is_rocm(torch_mod) or not torch_mod.cuda.is_available():
        return False
    if ltx_mod is None:
        from kukkiri import ltx as ltx_mod
    # The Radeon fork checks direct rocBLAS itself. torch._int_mm can fail
    # even when its torchops and rocBLAS paths both work on this device.
    if hasattr(ltx_mod, "_gfx1030_linear") or supports_int_mm(torch_mod):
        return False
    int8_cls = getattr(ltx_mod, "Int8Linear", None)
    if int8_cls is None or getattr(int8_cls, "_hinomo_patched", False):
        return False

    def _rocm_forward(self, x):
        rows = x.reshape(-1, x.shape[-1])
        if rows.shape[0] > self.ROWS:
            y = torch_mod.cat([self.forward(part) for part in rows.split(self.ROWS)])
            return y.reshape(*x.shape[:-1], self.out_features)
        if rows.device.type == "mps":
            y = torch_mod._weight_int8pack_mm(rows, self.weight, self.weight_scale.to(rows.dtype))
        elif rows.shape[0] <= 16:
            y = rows.float() @ (self.weight.float() * self.weight_scale[:, None]).t()
        else:
            weight = self.weight.to(rows.dtype) * self.weight_scale.to(rows.dtype)[:, None]
            y = torch_mod.nn.functional.linear(rows, weight)
        if self.lora_a is not None:
            lora_delta = (rows.to(self.lora_a.dtype) @ self.lora_a.t() @ self.lora_b.t()).float()
            y = y.float() + lora_delta * self.lora_scale
        y = y.to(x.dtype)
        if self.bias is not None:
            y = y + self.bias
        return y.reshape(*x.shape[:-1], self.out_features)

    int8_cls.forward = _rocm_forward
    int8_cls._hinomo_patched = True
    return True


def run_kukkiri_cli(argv):
    """Launch kukkiri CLI after selecting a discrete AMD GPU and patching Int8Linear if needed."""
    # Must run before importing torch so HIP_VISIBLE_DEVICES takes effect on iGPU+dGPU hosts.
    try:
        from kukkiri.device import use_discrete_amd_gpu

        use_discrete_amd_gpu()
    except Exception:
        pass
    import torch

    if patch_kukkiri_ltx_int8_linear(torch):
        sys.stderr.write("hinomo: enabled ROCm Int8Linear dequant fallback (torch._int_mm unavailable)\n")
        sys.stderr.flush()
    from kukkiri import cli as kukkiri_cli

    sys.argv = ["kukkiri", *argv]
    return int(kukkiri_cli.main() or 0)


if __name__ == "__main__" and len(sys.argv) >= 2 and sys.argv[1] == "--kukkiri-cli":
    raise SystemExit(run_kukkiri_cli(sys.argv[2:]))
