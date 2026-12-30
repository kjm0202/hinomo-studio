"""Run the pinned ProPainterX CLI in a dedicated process, producing PNGs only."""

import runpy
import sys
from pathlib import Path


class _DiscardPreview:
    def append_data(self, frame):
        pass

    def close(self):
        pass


def run_inference(script):
    import numpy as np

    # The CLI suppresses warnings. Fail before NaN/Inf can be cast to a
    # black uint8 pixel and published as a successful inpainted frame.
    with np.errstate(invalid="raise"):
        runpy.run_path(str(script), run_name="__main__")


def main():
    import imageio
    import torch

    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk"))
    from apple_mps import require_mps

    # The parent resolves the trusted checkout and stages verified RAFT weights.
    script = Path(sys.argv.pop(1))
    sys.argv[0] = str(script)
    sys.path.insert(0, str(script.parent))
    from model.misc import get_device

    device = require_mps(torch, "mps", RuntimeError)
    if get_device().type != device.type:
        raise RuntimeError("ProPainterX requires Apple MPS")

    # The CLI always writes two disposable MP4s, even with --save_frames.
    # Suppress both in this child only. Hinomo consumes the lossless PNGs and
    # sends the final MP4 to its hardware-only VideoToolbox exporter.
    imageio.get_writer = lambda *args, **kwargs: _DiscardPreview()
    imageio.mimwrite = lambda *args, **kwargs: None
    run_inference(script)


if __name__ == "__main__":
    main()
