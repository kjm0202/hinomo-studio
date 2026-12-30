"""Temporal DiffuEraser for Apple MPS. Called after the IPC stdout redirect."""

import contextlib
import json
import math
import os
import sys
import tempfile
from itertools import islice
from pathlib import Path

import seedvr2_runner as sdk
from apple_mps import require_mps

ENGINE = "watermark-diffueraser"
WINDOW = 22
LIMIT = 512
REPOS = {
    "diffuEraser": "https://huggingface.co/lixiaowen/diffuEraser/resolve/ad510dca07fa8e155d4bd8d002085bb8ec8f60e5/",
    "stable-diffusion-v1-5": "https://huggingface.co/stable-diffusion-v1-5/stable-diffusion-v1-5/resolve/451f4fe16113bff5a5d2269ed5ad43b0592e9a14/",
    "sd-vae-ft-mse": "https://huggingface.co/stabilityai/sd-vae-ft-mse/resolve/31f26fdeee1355a5c34592e401dd41e45d25a493/",
    "PCM_Weights": "https://huggingface.co/wangfuyun/PCM_Weights/resolve/39560fead4ce00f94db3cb8e93dd8fba90ec0be6/",
    "propainter": "https://github.com/sczhou/ProPainter/releases/download/v0.1.0/",
}


def weight_set():
    files = json.loads(Path(__file__).with_name("weights.json").read_text(encoding="utf8"))
    weights = {}
    for name, digest in files.items():
        group, path = name.split("/", 1)
        if not path or ".." in Path(path).parts or Path(path).is_absolute():
            raise sdk.EngineFailure("INVALID_INPUT", "Invalid path in the DiffuEraser manifest")
        weights[name] = (REPOS[group] + path, digest)
    return weights


def source_dir():
    # The installer verifies the entire pinned tree before spawning this process.
    folder = os.environ.get("HINOMO_MANAGED_DIFFUERASER_DIR")
    if folder:
        root = sdk.checked_path(Path(folder))
        if all(sdk.checked_path(root / name).is_file() for name in (
            "diffueraser/diffueraser.py", "propainter/inference.py", "run_diffueraser.py",
        )):
            return root
    raise sdk.EngineFailure("UNSUPPORTED", "Reinstall the managed DiffuEraser video source")


def prepare(session, request, work):
    weights = weight_set()
    root = request["model_path"] or sdk.resolve_default_model_dir(ENGINE)
    sdk.check_download_root(root)
    for name in weights:
        sdk.checked_path(root / name)
    policy = dict(request)
    if os.environ.get("HF_HUB_OFFLINE") == "1":
        policy["allow_download"] = False
    session.progress(0, 1, "Verifying DiffuEraser weights")
    root = sdk.prepare_weights(session, ENGINE, policy, weights)
    if session.cancelled.is_set():
        return None
    # The upstream loader has a relative PCM path and discovers optional files.
    # Expose only verified names in a fresh per-job directory. Private links
    # avoid duplicating 11 GB, including when a model lives on another volume.
    stage = work / "weights"
    for name in weights:
        target = stage / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.symlink_to(sdk.checked_path(root / name))
    return stage


@contextlib.contextmanager
def replace_attribute(obj, name, value):
    previous = getattr(obj, name)
    setattr(obj, name, value)
    try:
        yield
    finally:
        setattr(obj, name, previous)


def make_prior(pp, model, frames, mask, fps):
    """Use the pinned ProPainter inference, keeping its video I/O in memory."""
    import cv2
    import numpy as np
    from PIL import Image
    from scipy.ndimage import binary_dilation

    images = []

    # Upstream takes filenames, uses torchvision.read_video, and encodes a
    # temporary MP4. Preserve RGB bytes and avoid a second lossy encoding.
    class RGBSink:
        def write(self, bgr):
            images.append(Image.fromarray(cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)))

        def release(self):
            pass

    class VideoIO:
        def __getattr__(self, attr):
            return getattr(cv2, attr)

        @staticmethod
        def VideoWriter(*args):
            return RGBSink()

    def read_frames(*args):
        return frames, fps, frames[0].size, "clip", len(frames)

    def read_masks(_, count, size, flow_mask_dilates, mask_dilates):
        binary = np.asarray(mask.resize(size, Image.Resampling.NEAREST)) > 0

        def dilated(steps):
            return [Image.fromarray(binary_dilation(binary, iterations=steps).astype(np.uint8) * 255)] * count

        return dilated(flow_mask_dilates), dilated(mask_dilates)

    with replace_attribute(pp, "read_frame_from_videos", read_frames), \
            replace_attribute(pp, "read_mask", read_masks), replace_attribute(pp, "cv2", VideoIO()):
        # Half precision can produce non-finite values in the RAFT flow stage.
        with np.errstate(invalid="raise", over="raise"):
            width, height = frames[0].size
            ratio = min(1.0, 320 / max(width, height))
            model.forward(None, None, None, width=max(128, int(width * ratio) // 8 * 8),
                          height=max(128, int(height * ratio) // 8 * 8), resize_ratio=1.0, fp16=False)
    if len(images) != len(frames):
        raise sdk.EngineFailure("ENGINE_CRASH", "ProPainter returned an incomplete prior")
    return [image.resize(frames[0].size, Image.Resampling.LANCZOS) for image in images]


class SpatialAttention:
    """Batch independent images through the existing SDPA implementation.

    Spatial attention scales quadratically in the latent image area. At
    512px a 22-frame dispatch can exceed the entire MPS working set. Do not
    slice the sequence axis or change how motion layers attend across time.
    """

    def __init__(self, processor):
        self.processor = processor

    def __call__(self, attn, hidden_states, encoder_hidden_states=None, attention_mask=None, temb=None):
        if (hidden_states.ndim != 3 or hidden_states.shape[1] < 1024
                or encoder_hidden_states is not None or attention_mask is not None or temb is not None):
            return self.processor(attn, hidden_states, encoder_hidden_states, attention_mask, temb)
        import torch

        return torch.cat([self.processor(attn, frames) for frames in hidden_states.split(1)])


def load_models(source, work, weights, device):
    sys.path.insert(0, str(source))
    from diffueraser.diffueraser import DiffuEraser
    from propainter import inference

    def local_propainter_file(*, url, model_dir, **kwargs):
        # Do not let upstream's download helper fetch replacement files.
        path = weights / "propainter" / url.rsplit("/", 1)[-1]
        if not path.is_file():
            raise sdk.EngineFailure("MODEL_MISSING", "ProPainter weight unavailable")
        return str(path)

    with replace_attribute(inference, "load_file_from_url", local_propainter_file):
        prior = inference.Propainter(str(weights / "propainter"), device)
    # A single IPC process serves one job. Restore cwd even if loading fails.
    with contextlib.chdir(work):
        model = DiffuEraser(
            device, str(weights / "stable-diffusion-v1-5"), str(weights / "sd-vae-ft-mse"),
            str(weights / "diffuEraser"), ckpt="2-Step",
        )
    model.vae.enable_slicing()
    for network in (model.brushnet, model.unet_main):
        for name, module in network.named_modules():
            if name.endswith(".attn1") and "motion_modules" not in name:
                module.set_processor(SpatialAttention(module.processor))
    for component in (model.vae, model.text_encoder, model.brushnet, model.unet_main):
        if next(component.parameters()).device.type != "mps":
            raise sdk.EngineFailure("UNSUPPORTED", "A DiffuEraser component did not load on MPS")
    return inference, prior, model


def inference_size(width, height):
    # Motion and VAE stages need multiples of eight. The RAFT pyramid also
    # needs a non-degenerate short edge for narrow, rotated and small inputs.
    scale = min(1.0, LIMIT / max(width, height))
    return tuple(max(128, round(edge * scale / 8) * 8) for edge in (width, height))


def mask_boxes(regions, size):
    width, height = size
    return [
        (math.floor(x * width), math.floor(y * height),
         min(width, math.ceil((x + w) * width)), min(height, math.ceil((y + h) * height)))
        for x, y, w, h in regions
    ]


def mask_for(regions, size):
    from PIL import Image

    mask = Image.new("L", size)
    for box in mask_boxes(regions, size):
        mask.paste(255, box)
    return mask


def composite(original, result, boxes):
    from PIL import Image

    restored = result.resize(original.size, Image.Resampling.LANCZOS)
    for box in boxes:
        original.paste(restored.crop(box), box)
    return original


class Cancelled(Exception):
    pass


def check_cancel(session):
    if session.cancelled.is_set():
        raise Cancelled


def diffuse(models, frames, mask, rate, session, done, total):
    """One upstream two-step temporal window, including its encoded prior."""
    import torch
    from PIL import Image, ImageFilter

    pp, prior_model, model = models
    check_cancel(session)
    session.progress(done, total, "ProPainter FP32")
    priors = make_prior(pp, prior_model, frames, mask, float(rate))
    check_cancel(session)
    torch.mps.empty_cache()
    # Dilate just for the model's context. Only the original boxes are written.
    expanded = mask.filter(ImageFilter.MaxFilter(7))
    blank = Image.new("RGB", mask.size)
    images = [Image.composite(blank, frame, expanded) for frame in frames]
    pixels = model.image_processor.preprocess(priors).to(device=model.device, dtype=torch.float16)
    latents = torch.cat([model.vae.encode(chunk).latent_dist.sample() for chunk in pixels.split(2)])
    latents *= model.vae.config.scaling_factor
    start = torch.tensor([0], device=model.device)
    noisy = model.noise_scheduler.add_noise(latents, torch.randn_like(latents), start)

    def report_step(pipeline, index, timestep, kwargs):
        check_cancel(session)
        session.progress(done, total, f"DiffuEraser PCM {index + 1}/2")
        return kwargs

    check_cancel(session)
    result = model.pipeline(
        num_frames=WINDOW, prompt="", images=images, masks=[expanded] * WINDOW,
        num_inference_steps=model.num_inference_steps, guidance_scale=model.guidance_scale,
        latents=noisy, callback_on_step_end=report_step, output_type="pt",
    ).frames
    if (result.device.type != "mps" or len(result) != WINDOW or not torch.isfinite(result).all().item()):
        raise sdk.EngineFailure("ENGINE_CRASH", "Invalid DiffuEraser MPS output")
    check_cancel(session)
    return model.pipeline.image_processor.postprocess(result, output_type="pil")


def check_output(model, images):
    """Check the actual composited frames, excluding discarded context and padding."""
    import numpy as np

    pipeline = model.pipeline
    if pipeline.safety_checker is None:
        raise sdk.EngineFailure("MODEL_MISSING", "Missing SD 1.5 safety checker")
    inputs = pipeline.feature_extractor(images, return_tensors="pt").pixel_values
    inputs = inputs.to(device=model.device, dtype=pipeline.safety_checker.dtype)
    # Diffusers replaces rejected frames using images[i].shape. Give it a
    # disposable list of HWC arrays so it can report flags for PIL frames too.
    _, flagged = pipeline.safety_checker(images=[np.asarray(frame) for frame in images], clip_input=inputs)
    if flagged is None or len(flagged) != len(images):
        raise sdk.EngineFailure("ENGINE_CRASH", "Incomplete SD 1.5 safety check")
    if any(flagged):
        raise sdk.EngineFailure("UNSUPPORTED", "The base model safety checker rejected the output")


def windows(items):
    """Retain left context for the next window. Never emit padding twice."""
    history = []
    while batch := list(islice(items, WINDOW - len(history))):
        frames = history + [frame for frame, _ in batch]
        yield frames + [frames[-1]] * (WINDOW - len(frames)), len(history), batch
        if len(frames) < WINDOW:
            break
        history = frames[-4:]


def encode(session, request, av, models, source, stream, rate):
    import numpy as np
    import torch
    from PIL import Image

    size = stream.codec_context.width, stream.codec_context.height
    scaled = inference_size(*size)
    mask = mask_for(request["regions"], scaled)
    boxes = mask_boxes(request["regions"], size)
    clip = request["clip_range"]
    total = sdk.estimate_total(source, stream, rate, clip)
    with av.open(str(request["output"]), "w") as sink, torch.no_grad():
        video = sink.add_stream("ffv1", rate=rate)
        context = video.codec_context
        context.width, context.height = size
        context.pix_fmt = "bgr0"
        context.options = {"level": "3", "slicecrc": "1"}
        writer = sdk.VideoWriter(sink, video, rate, preserve_pts=True)

        def decode():
            for frame, timing in writer.decode(source, stream, clip):
                check_cancel(session)
                image = Image.fromarray(frame.to_ndarray(format="rgb24"))
                if image.size != size:
                    raise sdk.EngineFailure("INVALID_INPUT", "Video dimensions changed")
                yield image, timing

        for originals, offset, batch in windows(decode()):
            estimate = max(total, writer.count + len(batch))
            frames = [frame.resize(scaled, Image.Resampling.LANCZOS) for frame in originals]
            restored = diffuse(models, frames, mask, rate, session, writer.count, estimate)
            for start in range(0, len(batch), 4):
                check_cancel(session)
                group = batch[start:start + 4]
                images = [
                    composite(image.copy(), restored[index], boxes)
                    for index, (image, _) in enumerate(group, start=offset + start)
                ]
                check_output(models[2], images)
                for frame, (_, timing) in zip(images, group, strict=True):
                    out = av.VideoFrame.from_ndarray(np.asarray(frame), format="rgb24").reformat(format="bgr0")
                    writer.write(out, timing)
            session.progress(writer.count, estimate, "DiffuEraser MPS")
        if not writer.count:
            raise sdk.EngineFailure("INVALID_INPUT", "No frames in the requested interval")
        writer.finish()


def run(session, request):
    if (request["chunk_frames"], request["padding"], request["max_img_size"],
            request["num_inference_steps"]) != (WINDOW, 0, LIMIT, 2):
        raise sdk.EngineFailure("INVALID_INPUT", "DiffuEraser requires the 22-frame, 512px PCM 2-step preset")
    source_code = source_dir()
    os.environ.setdefault("HINOMO_DATA_DIR", str(Path.home() / "Library/Application Support/io.hinomo.studio"))
    os.environ.setdefault("PYTORCH_MPS_HIGH_WATERMARK_RATIO", "1.0")
    os.environ.setdefault("PYTORCH_MPS_LOW_WATERMARK_RATIO", "0.9")
    import av
    import torch

    device = require_mps(torch, request["device"], sdk.EngineFailure)
    try:
        source = av.open(str(request["source"]))
    except (av.error.FFmpegError, OSError) as error:
        raise sdk.EngineFailure("INVALID_INPUT", "Source media cannot be opened") from error
    output = request["output"]
    output.parent.mkdir(parents=True, exist_ok=True)
    try:
        with source, tempfile.TemporaryDirectory(prefix=".diffueraser-", dir=output.parent) as directory:
            if not source.streams.video:
                raise sdk.EngineFailure("INVALID_INPUT", "Source media has no video stream")
            stream = source.streams.video[0]
            rate = stream.average_rate or stream.guessed_rate
            if not rate or min(stream.codec_context.width, stream.codec_context.height) <= 0:
                raise sdk.EngineFailure("INVALID_INPUT", "Video rate or size is unknown")
            work = Path(directory).resolve()
            check_cancel(session)
            weights = prepare(session, request, work)
            check_cancel(session)
            # From this point on the model stack must use local files only.
            os.environ.update(
                HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HOME=str(work / "hf"),
                HF_HUB_DISABLE_TELEMETRY="1", HF_HUB_DISABLE_IMPLICIT_TOKEN="1",
                MPLBACKEND="Agg", MPLCONFIGDIR=str(work / "mpl"), TOKENIZERS_PARALLELISM="false",
                TORCH_FORCE_WEIGHTS_ONLY_LOAD="1",
            )
            session.progress(0, 1, "Loading DiffuEraser on MPS")
            with torch.no_grad():
                models = load_models(source_code, work, weights, device)
            check_cancel(session)
            encode(session, request, av, models, source, stream, rate)
            check_cancel(session)
    except Cancelled:
        return False
    return True
