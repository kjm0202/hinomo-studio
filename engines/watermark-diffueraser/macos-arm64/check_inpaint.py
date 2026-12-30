"""Offline MPS smoke check for frame-wise Diffusers inpainting, separate from video DiffuEraser."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ENTRYPOINT = Path(__file__).resolve().parents[1] / "entrypoint.py"
SIZE = 128
MASK = (0.25, 0.25, 0.5, 0.5)
WEIGHT_SEED = 42


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def tiny_pipeline(directory):
    """Build an untrained nine-channel inpainting pipeline entirely from local configs."""
    import torch
    from diffusers import AutoencoderKL, DDIMScheduler, StableDiffusionInpaintPipeline, UNet2DConditionModel
    from transformers import CLIPTextConfig, CLIPTextModel, CLIPTokenizer

    torch.set_num_threads(1)
    torch.manual_seed(WEIGHT_SEED)
    # The adapter always sends an empty prompt. Only the two boundary tokens are needed.
    vocab = directory.parent / "vocab.json"
    merges = directory.parent / "merges.txt"
    vocab.write_text(json.dumps({"<|startoftext|>": 0, "<|endoftext|>": 1}), encoding="utf8")
    merges.write_text("#version: 0.2\n", encoding="utf8")
    tokenizer = CLIPTokenizer(vocab_file=str(vocab), merges_file=str(merges), model_max_length=8)
    text_encoder = CLIPTextModel(CLIPTextConfig(
        vocab_size=2, bos_token_id=0, eos_token_id=1, pad_token_id=1, max_position_embeddings=8,
        hidden_size=32, intermediate_size=64, projection_dim=32, num_hidden_layers=1, num_attention_heads=4,
    ))
    vae = AutoencoderKL(
        sample_size=64, latent_channels=4, layers_per_block=1, norm_num_groups=8,
        down_block_types=("DownEncoderBlock2D",) * 4, up_block_types=("UpDecoderBlock2D",) * 4,
        block_out_channels=(16, 16, 32, 32),
    )
    unet = UNet2DConditionModel(
        sample_size=8, in_channels=9, out_channels=4, cross_attention_dim=32, attention_head_dim=4,
        layers_per_block=1, block_out_channels=(32, 32), norm_num_groups=8,
        down_block_types=("DownBlock2D", "CrossAttnDownBlock2D"),
        up_block_types=("CrossAttnUpBlock2D", "UpBlock2D"),
    )
    pipe = StableDiffusionInpaintPipeline(
        vae=vae, unet=unet, tokenizer=tokenizer, text_encoder=text_encoder,
        scheduler=DDIMScheduler(steps_offset=1, clip_sample=False),
        safety_checker=None, feature_extractor=None, requires_safety_checker=False,
    )
    pipe.save_pretrained(directory, safe_serialization=True, push_to_hub=False)


def run_adapter(source, output, model, timeout):
    # With zero padding the adapter's feathering stays strictly inside the mask.
    params = dict(
        model_path=str(model), device="mps", dry_run_inpaint=False, allow_download=False,
        mask_regions=[MASK], crop_padding=0, chunk_frames=1, max_img_size=256, num_inference_steps=2,
    )
    spec = dict(
        engine_id="watermark-diffueraser", attempt=1, private_mode=True,
        source_media=str(source), output_path=str(output), params=params,
    )
    identity = dict(protocol_version="1", job_id="inpaint-check", stage_id="diffusers", attempt_id="mps")
    command = dict(**identity, sequence=1, type="run", spec=spec)
    result = subprocess.run(
        [sys.executable, "-I", "-B", str(ENTRYPOINT)], cwd=source.parent,
        input=(json.dumps(command) + "\n").encode(), stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, timeout=timeout,
    )
    events = [json.loads(line) for line in result.stdout.splitlines()]
    require(events and events[0].get("type") == "ready", f"Missing IPC ready event (exit {result.returncode})")
    for number, event in enumerate(events, 1):
        require(all(event.get(k) == v for k, v in identity.items()) and event.get("sequence") == number,
                "Invalid IPC event identity or sequence")
        if event["type"] == "error":
            raise SystemExit(f"Engine error {event.get('code')}: {event.get('message')}")
    require(any(e["type"] == "warning" and "per-frame Diffusers" in e["message"] for e in events),
            "Missing confirmation of the experimental Diffusers path")
    require(result.returncode == 0 and events[-1]["type"] == "result"
            and events[-1].get("artifact_path") == str(output) and output.is_file(),
            f"Invalid engine result (exit {result.returncode})")


def decode(path):
    import av

    with av.open(str(path)) as container:
        require(len(container.streams.video) == 1 and container.streams.video[0].codec_context.name == "ffv1",
                "Expected one FFV1 video stream")
        frames = list(container.decode(video=0))
        require(len(frames) == 1 and (frames[0].width, frames[0].height) == (SIZE, SIZE),
                "Expected one 128 by 128 frame")
        return frames[0].to_ndarray(format="rgb24")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model_dir", nargs="?", type=Path, help="Local SD/SDXL inpainting folder with safetensors")
    parser.add_argument("--timeout", type=int, default=300, help="Engine timeout in seconds")
    args = parser.parse_args()
    require(args.timeout > 0, "Expected a positive timeout")
    os.environ.update(
        HINOMO_COMPUTE_BACKEND="apple_mps", PYTORCH_ENABLE_MPS_FALLBACK="0", HINOMO_OFFLINE="1",
        HINOMO_DIFFUSERS_COMPAT="1",
        HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1", HF_HUB_DISABLE_IMPLICIT_TOKEN="1",
        USE_HUB_KERNELS="0", TOKENIZERS_PARALLELISM="false", OMP_NUM_THREADS="1",
    )
    with tempfile.TemporaryDirectory(prefix="diffusers-check-") as temp:
        work = Path(temp).resolve()
        source, output = work / "source.mkv", work / "result.mkv"
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "lavfi", "-i",
            f"testsrc2=size={SIZE}x{SIZE}:rate=24", "-frames:v", "1", "-threads", "1",
            "-pix_fmt", "bgr0", "-c:v", "ffv1", str(source),
        ], check=True, timeout=30)
        if args.model_dir is None:
            model = work / "untrained"
            tiny_pipeline(model)
        else:
            # Preserve symlinks for the engine's own path checks.
            model = args.model_dir.expanduser().absolute()
        run_adapter(source, output, model, args.timeout)
        changed = (decode(source) != decode(output)).any(axis=2)
        x, y, w, h = (int(v * SIZE) for v in MASK)
        inside = int(changed[y:y + h, x:x + w].sum())
        outside = int(changed.sum()) - inside
        require(inside > 0, "No pixels changed inside the mask")
        require(outside == 0, f"{outside} pixels changed outside the mask")
    print(json.dumps(dict(
        mode="framewise_diffusers", device="mps", compatibility_only=True,
        weights="local" if args.model_dir else "tiny_untrained", original_diffueraser=False,
        codec="ffv1", frames=1, width=SIZE, height=SIZE, changed_inside=inside, changed_outside=outside,
    )))


if __name__ == "__main__":
    try:
        main()
    except subprocess.TimeoutExpired:
        raise SystemExit("Inpainting check timed out") from None
