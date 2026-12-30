"""Opt-in MPS smoke check of the installed Silero JIT, without ASR or user media."""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk"))


def main():
    if os.getenv("HINOMO_COMPUTE_BACKEND") != "apple_mps" or os.getenv("PYTORCH_ENABLE_MPS_FALLBACK") != "0":
        raise SystemExit("Set HINOMO_COMPUTE_BACKEND=apple_mps and PYTORCH_ENABLE_MPS_FALLBACK=0")
    from apple_mps import require_mps
    from whisperx_mps import SAMPLE_RATE, _SileroModel
    import torch

    device = require_mps(torch, "mps", RuntimeError)
    model = _SileroModel(device, RuntimeError)
    with torch.inference_mode():
        model.reset_states()
        audio = torch.zeros(512, device=device)
        for _ in range(3):
            probability = model(audio, SAMPLE_RATE).item()
            if not 0 <= probability <= 1:
                raise RuntimeError("Invalid Silero VAD probability")
    print("Silero VAD ran three 512-sample windows on Apple MPS")


if __name__ == "__main__":
    main()
