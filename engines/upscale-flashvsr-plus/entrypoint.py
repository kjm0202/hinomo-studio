"""Apache-2.0 FlashVSR+ video upscaler (IPC v1)."""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc
import hinomo_device
import math
import seedvr2_runner as video

ENGINE_ID = "upscale-flashvsr-plus"
MODEL_URL = "https://huggingface.co/ruchangyao/FlashVSR_plus/resolve/1168fe35adad72cd7d4d51a0289591d6b0186f3e/"
PROMPT_URL = "https://raw.githubusercontent.com/OpenImagingLab/FlashVSR_Plus/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/prompt_tensor/posi_prompt.pth"


def parse_request(spec):
    request = video.parse_video_request(spec, {})
    params = spec["params"]
    mode = params.get("mode", "tiny")
    if mode not in ("tiny", "tiny-long", "full"):
        video._invalid("params.mode must be tiny, tiny-long or full")
    tile = params.get("tile_size", 512)
    overlap = params.get("tile_overlap", 64)
    if type(tile) is not int or tile < 128:
        video._invalid("params.tile_size must be an integer >= 128")
    if type(overlap) is not int or not 0 <= overlap < tile / 2:
        video._invalid("params.tile_overlap must satisfy 0 <= tile_overlap < tile_size / 2")
    ratio = params.get("sparse_ratio", 2.0)
    if type(ratio) not in (float, int) or not 0 < ratio < math.inf:
        video._invalid("params.sparse_ratio must be positive and finite")
    local_range = params.get("local_range", 11)
    if type(local_range) is not int or local_range < 1:
        video._invalid("params.local_range must be a positive integer")
    color_fix = params.get("color_fix", True)
    if type(color_fix) is not bool:
        video._invalid("params.color_fix must be a boolean")
    return {
        **request,
        "mode": mode,
        "tile_size": tile,
        "tile_overlap": overlap,
        "sparse_ratio": ratio,
        "local_range": local_range,
        "color_fix": color_fix,
        "color_correction": "none",
        "batch_size": 33 if mode == "tiny-long" else 17,
    }


def prepare_model(session, request):
    full = request["mode"] == "full"
    preset = "base" if full else "turbo"
    decoder = "Wan2.1_VAE.pth" if full else "TCDecoder.ckpt"
    weights = {name: (PROMPT_URL if name == "posi_prompt.pth" else MODEL_URL + name, digest)
               for name, digest in video.WEIGHT_SETS["flash-" + preset].items()}
    root = video.prepare_weights(session, ENGINE_ID, request, weights)
    return root, preset, decoder


def tile_slices(length, size, overlap, numpy):
    start = 0
    while start < length:
        end = min(start + size, length)
        weights = numpy.ones(end - start, dtype=numpy.float32)
        if start and overlap:
            weights[:overlap] = numpy.linspace(0, 1, overlap + 2)[1:-1]
        if end < length and overlap:
            weights[-overlap:] = numpy.linspace(1, 0, overlap + 2)[1:-1]
        yield slice(start, end), weights
        if end == length:
            break
        start = end - overlap


def build_upscaler(request, modules, model):
    _, cv2, numpy = modules
    try:
        import torch
        from flashvsr_plus import (
            InferenceRequest, ModelPaths, build_inference_pipeline, stream_config_for_mode,
        )
    except ImportError as error:
        raise video.EngineFailure("UNSUPPORTED", f"missing FlashVSR+ dependency: {error.name}") from error
    if not torch.cuda.is_available():
        raise video.EngineFailure("UNSUPPORTED", "FlashVSR+ requires CUDA or ROCm")
    # This pipeline also uses temporal convolutions. Exclude the solver
    # associated with display driver timeouts on Windows Navi 21.
    if (sys.platform == "win32" and hinomo_device.is_rocm(torch)
            and getattr(torch.cuda.get_device_properties(0), "gcnArchName", "").split(":")[0] == "gfx1030"):
        os.environ.setdefault("MIOPEN_DEBUG_CONV_DIRECT_NAIVE_CONV_FWD", "0")

    root, preset, decoder = model
    full = request["mode"] == "full"
    attention = request["attention"]
    if hinomo_device.is_rocm(torch) and attention == "flash_attn":
        attention = "sdpa"
    kernel = "triton_block_sparse" if attention == "flash_attn" else "sdpa"
    config = stream_config_for_mode(
        preset, device="cuda:0", attn_kernel=kernel,
        offload_original_cache=request["mode"] == "tiny-long",
        color_correction=request["color_fix"],
    )
    config.sparse_topk_ratio = request["sparse_ratio"]
    config.sparse_local_range = request["local_range"]
    if full:
        config.decoder.kind = "vae"
    paths = ModelPaths(
        dit=str(root / preset / "dit.safetensors"),
        lq_projection=str(root / preset / "lq_proj_in.safetensors"),
        context=str(root / "posi_prompt.pth"),
        vae=str(root / decoder) if full else None,
        tiny_decoder=None if full else str(root / decoder),
    )
    pipeline = build_inference_pipeline(config, paths)
    size, overlap = request["tile_size"], request["tile_overlap"]

    def upscale_batch(frames, session):
        height, width = (dim * request["scale"] for dim in frames[0].shape[:2])
        resized = numpy.stack([cv2.resize(frame, (width, height), interpolation=cv2.INTER_CUBIC)
                               for frame in frames])
        output = numpy.zeros(resized.shape, dtype=numpy.float32)
        for rows, wy in tile_slices(height, size, overlap, numpy):
            for cols, wx in tile_slices(width, size, overlap, numpy):
                if session.cancelled.is_set():
                    return None
                tile = resized[:, rows, cols]
                h, w = tile.shape[1:3]
                # DiT windows span 8 latent cells at 16 pixels per cell.
                padded = numpy.pad(tile, ((0, 0), (0, -h % 128), (0, -w % 128), (0, 0)), mode="edge")
                tensor = torch.from_numpy(padded).permute(3, 0, 1, 2).unsqueeze(0).float()
                result = pipeline.infer(InferenceRequest(lq_video=tensor.div_(127.5).sub_(1)))
                if result.video is None or result.frames != len(frames):
                    raise video.EngineFailure("ENGINE_CRASH", "FlashVSR+ returned an unexpected frame count")
                rgb = result.video[0, :, :, :h, :w].permute(1, 2, 3, 0).float().cpu().numpy()
                output[:, rows, cols] += (rgb + 1) * 127.5 * (wy[:, None] * wx[None, :])[..., None]
        return numpy.clip(output + 0.5, 0, 255).astype(numpy.uint8)

    return upscale_batch


if __name__ == "__main__":
    raise SystemExit(video.run_engine(hinomo_ipc, ENGINE_ID, parse_request, prepare_model, build_upscaler))
