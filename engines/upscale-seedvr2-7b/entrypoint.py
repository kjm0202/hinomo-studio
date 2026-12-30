"""SeedVR2 7B video upscaler (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)
import seedvr2_runner  # noqa: E402

DEFAULTS = {
    "scale": 2,
    "precision": "fp8",
    "attention": "sdpa",
    "allow_download": True,
    "color_correction": "lab",
    "vae_encode_tile_size": 512,
    "vae_decode_tile_size": 512,
    "vae_overlap": 64,
    "batch_size": 1,
    "blocks_to_swap": 16,
}

if __name__ == "__main__":
    raise SystemExit(seedvr2_runner.main(hinomo_ipc, variant="7b", defaults=DEFAULTS))
