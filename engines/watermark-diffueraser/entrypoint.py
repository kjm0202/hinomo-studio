"""Video DiffuEraser on Apple MPS and legacy frame-wise Diffusers (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)

import math  # noqa: E402
import os  # noqa: E402
import time  # noqa: E402
from fractions import Fraction  # noqa: E402

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
APPLE = os.environ.get("HINOMO_COMPUTE_BACKEND") == "apple_mps"
DEVICES = ("auto", "mps") if APPLE else ("auto", "cuda", "cpu")
DEFAULT_CROP_PADDING = 64
DEFAULT_CHUNK_FRAMES = 16
DEFAULT_MAX_IMG_SIZE = 960
DEFAULT_NUM_INFERENCE_STEPS = 2
MIN_CHUNK_FRAMES = 1
MAX_CHUNK_FRAMES = 64
MIN_IMG_SIZE = 256
MAX_IMG_SIZE = 4096
MIN_INFERENCE_STEPS = 1
MAX_INFERENCE_STEPS = 50
PROGRESS_MESSAGE = "inpaint chunk"


class EngineFailure(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def _invalid(message):
    raise EngineFailure("INVALID_INPUT", message)


def _is_number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _parse_regions(raw):
    if not isinstance(raw, list) or not raw:
        _invalid("params.mask_regions must be a non-empty list")
    regions = []
    for region in raw:
        if not isinstance(region, (list, tuple)) or len(region) != 4 or not all(_is_number(v) for v in region):
            _invalid("each mask region must be [x, y, w, h]")
        x, y, w, h = (float(v) for v in region)
        if not all(0.0 <= v <= 1.0 for v in (x, y, w, h)) or w <= 0.0 or h <= 0.0 or x + w > 1.0 or y + h > 1.0:
            _invalid("mask regions must fit inside normalized 0..1 bounds with positive size")
        regions.append((x, y, w, h))
    return regions


def parse_request(spec):
    params = spec["params"]
    source = Path(spec["source_media"])
    output = Path(spec["output_path"])
    if not source.is_file():
        _invalid("source media does not exist")
    if output.suffix.lower() not in CODECS:
        _invalid("output extension must be .mkv or .mp4")
    if APPLE and output.suffix.lower() != ".mkv":
        _invalid("Apple MPS requires a lossless MKV checkpoint")
    if output.exists():
        _invalid("output path already exists")

    video_mode = APPLE and (bool(os.environ.get("HINOMO_MANAGED_DIFFUERASER_DIR"))
                            or os.environ.get("HINOMO_DIFFUSERS_COMPAT") != "1")
    padding = params.get("crop_padding", 0 if video_mode else DEFAULT_CROP_PADDING)
    if type(padding) is not int or padding < 0:
        _invalid("params.crop_padding must be a non-negative integer")

    chunk_frames = params.get("chunk_frames", 22 if video_mode else DEFAULT_CHUNK_FRAMES)
    if type(chunk_frames) is not int or not (MIN_CHUNK_FRAMES <= chunk_frames <= MAX_CHUNK_FRAMES):
        _invalid(f"params.chunk_frames must be an integer between {MIN_CHUNK_FRAMES} and {MAX_CHUNK_FRAMES}")

    max_img_size = params.get("max_img_size", 512 if video_mode else DEFAULT_MAX_IMG_SIZE)
    if type(max_img_size) is not int or not (MIN_IMG_SIZE <= max_img_size <= MAX_IMG_SIZE):
        _invalid(f"params.max_img_size must be an integer between {MIN_IMG_SIZE} and {MAX_IMG_SIZE}")

    num_steps = params.get("num_inference_steps", DEFAULT_NUM_INFERENCE_STEPS)
    if type(num_steps) is not int or not (MIN_INFERENCE_STEPS <= num_steps <= MAX_INFERENCE_STEPS):
        _invalid(
            f"params.num_inference_steps must be an integer between {MIN_INFERENCE_STEPS} and {MAX_INFERENCE_STEPS}"
        )

    device = params.get("device", "auto")
    if type(device) is not str or device not in DEVICES:
        _invalid("params.device must be auto or mps" if APPLE else "params.device must be auto, cuda or cpu")

    model_path = params.get("model_path")
    if model_path is not None:
        if type(model_path) is not str or not model_path.strip():
            _invalid("params.model_path must be a non-empty string when provided")
        model_path = Path(model_path)

    dry_run = params.get("dry_run_inpaint", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_inpaint must be a boolean")

    allow_download = params.get("allow_download", True)
    private_mode = spec.get("private_mode", False)
    if APPLE and (type(allow_download) is not bool or type(private_mode) is not bool):
        _invalid("allow_download and private_mode must be booleans")
    return {
        "video_mode": video_mode,
        "allow_download": allow_download,
        "private_mode": private_mode,
        "source": source,
        "output": output,
        "regions": _parse_regions(params.get("mask_regions")),
        "padding": padding,
        "chunk_frames": chunk_frames,
        "max_img_size": max_img_size,
        "num_inference_steps": num_steps,
        "device": device,
        "model_path": model_path,
        "dry_run": dry_run,
        "clip_range": spec.get("clip_range"),
    }


def is_out_of_memory(error):
    torch = sys.modules.get("torch")
    if APPLE:
        return (isinstance(error, (MemoryError, getattr(torch, "OutOfMemoryError", MemoryError)))
                or "mps backend out of memory" in str(error).lower())
    oom_type = getattr(getattr(torch, "cuda", None), "OutOfMemoryError", None)
    return isinstance(error, MemoryError) or (oom_type is not None and isinstance(error, oom_type))


def load_modules():
    try:
        import av
        import cv2
        import numpy
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"required Python package is missing: {error.name}") from error
    return av, cv2, numpy


def resolve_default_model_dir():
    override = os.environ.get("HINOMO_DATA_DIR")
    if override:
        base = Path(override)
    elif APPLE:
        base = Path.home() / "Library" / "Application Support" / "io.hinomo.studio"
    elif os.name == "nt" and os.environ.get("LOCALAPPDATA"):
        base = Path(os.environ["LOCALAPPDATA"]) / "HinomoStudio"
    else:
        xdg = os.environ.get("XDG_DATA_HOME")
        if xdg:
            base = Path(xdg) / "hinomo-studio"
        else:
            base = Path.home() / ".local" / "share" / "hinomo-studio"
    return base / "models" / "watermark-diffueraser"


def region_boxes(regions, width, height, padding):
    boxes = []
    for x, y, w, h in regions:
        left, top = int(math.floor(x * width)), int(math.floor(y * height))
        right = min(width, max(left + 1, int(math.ceil((x + w) * width))))
        bottom = min(height, max(top + 1, int(math.ceil((y + h) * height))))
        left, top = min(left, right - 1), min(top, bottom - 1)
        outer = (
            max(0, left - padding),
            max(0, top - padding),
            min(width, right + padding),
            min(height, bottom + padding),
        )
        boxes.append(((left, top, right, bottom), outer))
    return boxes


def feather_alpha(mask, padding, cv2, numpy):
    radius = min(max(padding // 4, 1), 16)
    grown = cv2.dilate(mask, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * radius + 1, 2 * radius + 1)))
    blurred = cv2.GaussianBlur(grown, (2 * radius + 1, 2 * radius + 1), radius / 2.0)
    return (blurred.astype(numpy.float32) / 255.0)[..., None]


def build_dry_run_chunk_inpainter(cv2, numpy, max_img_size, num_steps):
    def inpaint_chunk(frames, boxes, padding):
        if not frames:
            return []
        output_frames = []
        # Deterministic masked fill + multi-step smoothing capped by max_img_size.
        for frame in frames:
            work = frame.copy()
            for (left, top, right, bottom), (o_left, o_top, o_right, o_bottom) in boxes:
                crop = numpy.ascontiguousarray(work[o_top:o_bottom, o_left:o_right])
                ch, cw = crop.shape[:2]
                mask = numpy.zeros((ch, cw), numpy.uint8)
                mask[top - o_top : bottom - o_top, left - o_left : right - o_left] = 255

                long_side = max(ch, cw)
                if long_side > max_img_size:
                    ratio = max_img_size / float(long_side)
                    sw = max(1, int(round(cw * ratio)))
                    sh = max(1, int(round(ch * ratio)))
                    small = cv2.resize(crop, (sw, sh), interpolation=cv2.INTER_AREA)
                    small_mask = cv2.resize(mask, (sw, sh), interpolation=cv2.INTER_NEAREST)
                    filled_small = cv2.inpaint(small, small_mask, 3, cv2.INPAINT_TELEA)
                    filled = cv2.resize(filled_small, (cw, ch), interpolation=cv2.INTER_CUBIC)
                else:
                    filled = cv2.inpaint(crop, mask, 3, cv2.INPAINT_TELEA)

                if num_steps > 1:
                    k = min(7, max(3, (max(ch, cw) // 8) | 1))
                    filled = cv2.GaussianBlur(filled, (k, k), 0)

                alpha = feather_alpha(mask, padding, cv2, numpy)
                blended = crop.astype(numpy.float32) * (1.0 - alpha) + filled.astype(numpy.float32) * alpha
                work[o_top:o_bottom, o_left:o_right] = numpy.clip(blended + 0.5, 0, 255).astype(numpy.uint8)
            output_frames.append(work)
        return output_frames

    return inpaint_chunk


def validate_model_folder(model_dir):
    def reject_link(path):
        if path.is_symlink() or getattr(path, "is_junction", lambda: False)():
            raise EngineFailure("MODEL_MISSING", "linked model paths are unsupported")

    for path in (model_dir, *model_dir.parents):
        reject_link(path)
    for path in model_dir.rglob("*"):
        reject_link(path)
        if path.suffix.lower() in {".py", ".pyc", ".pyd", ".so", ".dll"}:
            raise EngineFailure("MODEL_MISSING", "expected a weights-only model directory")


def load_default_pipeline(request):
    try:
        import torch
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error
    cuda_available = torch.cuda.is_available()
    if request["device"] == "cuda" and not cuda_available:
        raise EngineFailure("UNSUPPORTED", "CUDA was requested but is not available")
    device = "cuda" if request["device"] == "cuda" or (request["device"] == "auto" and cuda_available) else "cpu"

    try:
        import diffusers  # noqa: F401
        import transformers  # noqa: F401
        import accelerate  # noqa: F401
        import peft  # noqa: F401
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"required DiffuEraser package is missing: {error.name}") from error

    model_dir = request["model_path"] or resolve_default_model_dir()
    if not model_dir.is_dir():
        raise EngineFailure("MODEL_MISSING", "DiffuEraser / BrushNet model weights directory not found")

    try:
        from diffusers import DiffusionPipeline
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"diffusers pipeline unavailable: {error.name}") from error

    dtype = torch.float16 if device == "cuda" else torch.float32
    try:
        validate_model_folder(model_dir)
        pipe = DiffusionPipeline.from_pretrained(
            str(model_dir), torch_dtype=dtype, local_files_only=True, trust_remote_code=False,
            use_safetensors=True,
        )
        pipe = pipe.to(device)
    except (EngineFailure, MemoryError, torch.cuda.OutOfMemoryError):
        raise
    except Exception as error:
        raise EngineFailure(
            "MODEL_MISSING", f"DiffuEraser weights could not be loaded: {type(error).__name__}"
        ) from error

    return torch, pipe


def build_diffueraser_chunk_inpainter(request, cv2, numpy):
    if APPLE:
        from apple_diffueraser import load_pipeline
        model_dir = request["model_path"] or resolve_default_model_dir()
        torch, pipe = load_pipeline(model_dir, request["device"], EngineFailure, is_out_of_memory)
    else:
        torch, pipe = load_default_pipeline(request)
    try:
        from PIL import Image
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", "Pillow is unavailable") from error
    max_img_size = request["max_img_size"]
    num_steps = request["num_inference_steps"]

    def inpaint_chunk(frames, boxes, padding):
        output_frames = []
        with torch.inference_mode():
            for frame in frames:
                work = frame.copy()
                for (left, top, right, bottom), (o_left, o_top, o_right, o_bottom) in boxes:
                    crop = numpy.ascontiguousarray(work[o_top:o_bottom, o_left:o_right])
                    ch, cw = crop.shape[:2]
                    mask = numpy.zeros((ch, cw), numpy.uint8)
                    mask[top - o_top : bottom - o_top, left - o_left : right - o_left] = 255
                    long_side = max(ch, cw)
                    if long_side > max_img_size or (APPLE and (cw % 8 or ch % 8)):
                        ratio = min(1.0, max_img_size / float(long_side))
                        sw = max(8, (int(round(cw * ratio)) // 8) * 8)
                        sh = max(8, (int(round(ch * ratio)) // 8) * 8)
                        in_img = Image.fromarray(cv2.resize(crop, (sw, sh), interpolation=cv2.INTER_AREA))
                        in_mask = Image.fromarray(cv2.resize(mask, (sw, sh), interpolation=cv2.INTER_NEAREST))
                    else:
                        in_img = Image.fromarray(crop)
                        in_mask = Image.fromarray(mask)
                    result = pipe(
                        prompt="",
                        image=in_img,
                        mask_image=in_mask,
                        num_inference_steps=num_steps,
                        # Without explicit dimensions Diffusers uses its default square canvas.
                        **({"width": in_img.width, "height": in_img.height} if APPLE else {}),
                    ).images[0]
                    filled = numpy.asarray(result.resize((cw, ch)))
                    alpha = feather_alpha(mask, padding, cv2, numpy)
                    blended = crop.astype(numpy.float32) * (1.0 - alpha) + filled.astype(numpy.float32) * alpha
                    work[o_top:o_bottom, o_left:o_right] = numpy.clip(blended + 0.5, 0, 255).astype(numpy.uint8)
                output_frames.append(work)
        return output_frames

    return inpaint_chunk


def estimate_total(container, stream, rate, clip_range):
    if clip_range is not None:
        return max(1, math.ceil((clip_range["end_ms"] - clip_range["start_ms"]) / 1000.0 * float(rate)))
    if stream.frames:
        return stream.frames
    if stream.duration and stream.time_base:
        return max(1, math.ceil(float(stream.duration * stream.time_base * rate)))
    if container.duration:
        return max(1, math.ceil(container.duration / 1_000_000.0 * float(rate)))
    return 1


def encode_frames(session, request, modules, inpainter_factory):
    av, _, _ = modules
    output = request["output"]
    codec = CODECS[output.suffix.lower()]
    clip = request["clip_range"]
    chunk_size = request["chunk_frames"]
    start_seconds = clip["start_ms"] / 1000.0 if clip else 0.0
    end_seconds = clip["end_ms"] / 1000.0 if clip else math.inf

    try:
        source = av.open(str(request["source"]))
    except (av.error.FFmpegError, OSError) as error:
        raise EngineFailure("INVALID_INPUT", "source media cannot be opened") from error

    with source:
        if not source.streams.video:
            _invalid("source media has no video stream")
        stream = source.streams.video[0]
        stream.codec_context.thread_type = "AUTO"
        rate = stream.average_rate or stream.guessed_rate
        if not rate:
            _invalid("source frame rate is unknown")
        total = estimate_total(source, stream, rate, clip)
        session.progress(0, total, "loading model")
        inpaint_chunk = inpainter_factory()

        width, height = stream.codec_context.width, stream.codec_context.height
        if codec == "libx264":
            width, height = width - width % 2, height - height % 2
        boxes = region_boxes(request["regions"], width, height, request["padding"])
        if clip:
            source.seek(clip["start_ms"] * 1000, backward=True)

        output.parent.mkdir(parents=True, exist_ok=True)
        with av.open(str(output), "w") as sink:
            video = sink.add_stream(codec, rate=rate)
            context = video.codec_context
            context.width, context.height = width, height
            if codec == "ffv1":
                context.pix_fmt = "bgr0"
                context.options = {"level": "3", "slicecrc": "1"}
            else:
                context.pix_fmt = "yuv420p"
                context.options = {"crf": "18", "preset": "medium"}
            time_base = Fraction(rate.denominator, rate.numerator)
            context.time_base = time_base

            done = 0
            chunk_index = 0
            buffer = []

            def flush_chunk():
                nonlocal done, chunk_index
                if not buffer:
                    return True
                if session.cancelled.is_set():
                    return False
                chunk_index += 1
                processed = inpaint_chunk(buffer, boxes, request["padding"])
                buffer.clear()
                for pixels in processed:
                    if session.cancelled.is_set():
                        return False
                    frame = av.VideoFrame.from_ndarray(pixels, format="rgb24").reformat(format=context.pix_fmt)
                    frame.pts, frame.time_base = done, time_base
                    for packet in video.encode(frame):
                        sink.mux(packet)
                    done += 1
                session.progress(
                    done,
                    max(total, done),
                    f"{PROGRESS_MESSAGE} {chunk_index} (size={chunk_size}, max_img={request['max_img_size']})",
                )
                return True

            for decoded in source.decode(stream):
                moment = decoded.time if decoded.time is not None else start_seconds
                if moment < start_seconds:
                    continue
                if moment >= end_seconds:
                    break
                if session.cancelled.is_set():
                    return False
                buffer.append(decoded.to_ndarray(format="rgb24")[:height, :width].copy())
                if len(buffer) >= chunk_size:
                    if not flush_chunk():
                        return False
            if not flush_chunk():
                return False
            if session.cancelled.is_set():
                return False
            if done == 0:
                _invalid("no frames fall inside the requested range")
            for packet in video.encode(None):
                sink.mux(packet)
        session.progress(done, done, PROGRESS_MESSAGE)
    return True


def run(session, request):
    if request["video_mode"] and not request["dry_run"]:
        import seedvr2_runner as sdk

        sys.path.insert(0, str(Path(__file__).resolve().parent / "macos-arm64"))
        import video

        finished = False
        try:
            finished = video.run(session, request)
        except sdk.EngineFailure as failure:
            raise EngineFailure(failure.code, str(failure)) from failure
        finally:
            if not finished:
                request["output"].unlink(missing_ok=True)
        if finished:
            session.result(request["output"])
        else:
            session.emit("cancelled")
        return 0

    modules = load_modules()
    _, cv2, numpy = modules
    if request["dry_run"]:
        factory = lambda: build_dry_run_chunk_inpainter(
            cv2, numpy, request["max_img_size"], request["num_inference_steps"]
        )
    else:
        if APPLE:
            session.emit("warning", message="Experimental per-frame Diffusers inpainting. "
                         "This mode does not run the original DiffuEraser video model.")
        factory = lambda: build_diffueraser_chunk_inpainter(request, cv2, numpy)
    finished = False
    try:
        finished = encode_frames(session, request, modules, factory)
    finally:
        if not finished:
            request["output"].unlink(missing_ok=True)
    if not finished:
        session.emit("cancelled")
        return 0
    session.result(request["output"])
    return 0


def main():
    session = hinomo_ipc.EngineSession()
    try:
        spec = session.receive_run()
    except (EOFError, ValueError):
        return 2
    session.emit("ready")
    try:
        return run(session, parse_request(spec))
    except EngineFailure as failure:
        session.error(failure.code, str(failure))
        return 1
    except Exception as error:
        if is_out_of_memory(error):
            torch = sys.modules.get("torch")
            if APPLE and torch is not None and torch.backends.mps.is_available():
                torch.mps.empty_cache()
            elif not APPLE and torch is not None and torch.cuda.is_available():
                torch.cuda.empty_cache()
            session.error("OOM", "out of memory during DiffuEraser inpainting")
        elif APPLE and isinstance(error, NotImplementedError):
            session.error("UNSUPPORTED", "An inpainting operation is unavailable on Apple MPS")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
