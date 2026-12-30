"""watermark-lama Engine: LaMa inpainting restricted to padded ROI crops (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)

import math  # noqa: E402
import os  # noqa: E402
import time  # noqa: E402

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
APPLE = os.environ.get("HINOMO_COMPUTE_BACKEND") == "apple_mps"
DEVICES = ("auto", "mps") if APPLE else ("auto", "cuda", "cpu")
LAMA_URL = "https://github.com/enesmsahin/simple-lama-inpainting/releases/download/v0.1.0/big-lama.pt"
DEFAULT_CROP_PADDING = 64
PROGRESS_INTERVAL_SECONDS = 0.25
PROGRESS_MESSAGE = "inpaint frames"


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
    if output.exists():
        _invalid("output path already exists")
    padding = params.get("crop_padding", DEFAULT_CROP_PADDING)
    if type(padding) is not int or padding < 0:
        _invalid("params.crop_padding must be a non-negative integer")
    device = params.get("device", "auto")
    if device not in DEVICES:
        _invalid("params.device must be auto or mps" if APPLE else "params.device must be auto, cuda or cpu")
    if APPLE and output.suffix.lower() != ".mkv":
        _invalid("Apple MPS requires a lossless MKV checkpoint")
    allow_download = params.get("allow_download", True)
    if type(allow_download) is not bool:
        _invalid("params.allow_download must be a boolean")
    dry_run = params.get("dry_run_inpaint", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_inpaint must be a boolean")
    return {
        "source": source,
        "output": output,
        "regions": _parse_regions(params.get("mask_regions")),
        "padding": padding,
        "device": device,
        "dry_run": dry_run,
        "private_mode": bool(spec.get("private_mode", False)),
        "allow_download": allow_download,
        "clip_range": spec.get("clip_range"),
    }


def is_out_of_memory(error):
    torch = sys.modules.get("torch")
    oom_type = getattr(getattr(torch, "cuda", None), "OutOfMemoryError", None)
    return (isinstance(error, MemoryError) or (oom_type is not None and isinstance(error, oom_type))
            or (APPLE and "mps backend out of memory" in str(error).lower()))


def load_modules():
    try:
        import av
        import cv2
        import numpy
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"required Python package is missing: {error.name}") from error
    return av, cv2, numpy


def build_dry_run_inpainter(cv2):
    def inpaint(crop, mask):
        kernel = max(3, (max(crop.shape[:2]) // 2) | 1)
        blurred = cv2.blur(crop, (kernel, kernel))
        filled = crop.copy()
        filled[mask > 0] = blurred[mask > 0]
        return filled

    return inpaint


def build_lama_inpainter(device_choice, numpy, weights=None):
    try:
        import torch
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error
    if APPLE:
        from apple_mps import load_lama, require_mps
        device = require_mps(torch, device_choice, EngineFailure)
        return load_lama(torch, numpy, weights, device)
    cuda_available = torch.cuda.is_available()
    if device_choice == "cuda" and not cuda_available:
        raise EngineFailure("UNSUPPORTED", "CUDA was requested but is not available")
    device = "cuda" if device_choice == "cuda" or (device_choice == "auto" and cuda_available) else "cpu"
    try:
        from simple_lama_inpainting import SimpleLama
    except ImportError as error:
        raise EngineFailure("MODEL_MISSING", "simple_lama_inpainting is not installed") from error
    try:
        lama = SimpleLama(device=torch.device(device))
    except (MemoryError, torch.cuda.OutOfMemoryError):
        raise
    except Exception as error:
        raise EngineFailure("MODEL_MISSING", f"LaMa weights could not be loaded: {type(error).__name__}") from error

    def inpaint(crop, mask):
        height, width = mask.shape
        result = numpy.asarray(lama(crop, mask))
        return numpy.ascontiguousarray(result[:height, :width])

    return inpaint


def region_boxes(regions, width, height, padding):
    boxes = []
    for x, y, w, h in regions:
        left, top = int(math.floor(x * width)), int(math.floor(y * height))
        right = min(width, max(left + 1, int(math.ceil((x + w) * width))))
        bottom = min(height, max(top + 1, int(math.ceil((y + h) * height))))
        left, top = min(left, right - 1), min(top, bottom - 1)
        outer = (max(0, left - padding), max(0, top - padding), min(width, right + padding), min(height, bottom + padding))
        boxes.append(((left, top, right, bottom), outer))
    return boxes


def feather_alpha(mask, padding, cv2, numpy):
    radius = min(max(padding // 4, 1), 16)
    grown = cv2.dilate(mask, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * radius + 1, 2 * radius + 1)))
    blurred = cv2.GaussianBlur(grown, (2 * radius + 1, 2 * radius + 1), radius / 2.0)
    return (blurred.astype(numpy.float32) / 255.0)[..., None]


def inpaint_regions(frame, boxes, padding, inpaint, cv2, numpy):
    for (left, top, right, bottom), (o_left, o_top, o_right, o_bottom) in boxes:
        crop = numpy.ascontiguousarray(frame[o_top:o_bottom, o_left:o_right])
        mask = numpy.zeros(crop.shape[:2], numpy.uint8)
        mask[top - o_top:bottom - o_top, left - o_left:right - o_left] = 255
        filled = inpaint(crop, mask)
        alpha = feather_alpha(mask, padding, cv2, numpy)
        blended = crop.astype(numpy.float32) * (1.0 - alpha) + filled.astype(numpy.float32) * alpha
        frame[o_top:o_bottom, o_left:o_right] = numpy.clip(blended + 0.5, 0, 255).astype(numpy.uint8)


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


def encode_frames(session, request, modules, inpaint_factory):
    from seedvr2_runner import VideoWriter

    av, cv2, numpy = modules
    output = request["output"]
    codec = CODECS[output.suffix.lower()]
    clip = request["clip_range"]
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
        inpaint = inpaint_factory()
        width, height = stream.codec_context.width, stream.codec_context.height
        if codec == "libx264":
            width, height = width - width % 2, height - height % 2
        boxes = region_boxes(request["regions"], width, height, request["padding"])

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
            writer = VideoWriter(sink, video, rate, APPLE and codec == "ffv1")

            done, last_report = 0, 0.0
            for decoded, timing in writer.decode(source, stream, clip):
                if session.cancelled.is_set():
                    return False
                pixels = decoded.to_ndarray(format="rgb24")[:height, :width].copy()
                inpaint_regions(pixels, boxes, request["padding"], inpaint, cv2, numpy)
                frame = av.VideoFrame.from_ndarray(pixels, format="rgb24").reformat(format=context.pix_fmt)
                writer.write(frame, timing)
                done += 1
                now = time.monotonic()
                if done == 1 or now - last_report >= PROGRESS_INTERVAL_SECONDS:
                    session.progress(done, max(total, done), PROGRESS_MESSAGE)
                    last_report = now
            if session.cancelled.is_set():
                return False
            if done == 0:
                _invalid("no frames fall inside the requested range")
            writer.finish()
        session.progress(done, done, PROGRESS_MESSAGE)
    return True


def run(session, request):
    modules = load_modules()
    _, cv2, numpy = modules
    if request["dry_run"]:
        factory = lambda: build_dry_run_inpainter(cv2)
    else:
        weights = None
        if APPLE:
            from apple_mps import verified_weight
            weights = verified_weight(session, "watermark-lama", "big-lama.pt", LAMA_URL, request, EngineFailure)
            if session.cancelled.is_set():
                session.emit("cancelled")
                return 0
        factory = lambda: build_lama_inpainter(request["device"], numpy, weights)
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
            if torch is not None and torch.cuda.is_available():
                torch.cuda.empty_cache()
            session.error("OOM", "out of memory during inpainting")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
