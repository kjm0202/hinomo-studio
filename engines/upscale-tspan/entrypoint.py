"""upscale-tspan Engine: MIT Spandrel TSPAN/SPAN tiled video upscaling (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)
import hinomo_device  # noqa: E402

import hashlib  # noqa: E402
import json  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import tempfile  # noqa: E402
import time  # noqa: E402
import urllib.request  # noqa: E402
from fractions import Fraction  # noqa: E402
from functools import lru_cache  # noqa: E402

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
SCALES = (2, 4)
DEVICES = hinomo_device.DEVICES
MIN_TILE_SIZE = 64
MAX_TILE_SIZE = 2048
DEFAULT_SCALE = 2
DEFAULT_TILE_SIZE = 512
DEFAULT_TILE_OVERLAP = 32
PROGRESS_INTERVAL_SECONDS = 0.25
PROGRESS_MESSAGE = "upscale frames"
DOWNLOAD_CHUNK_BYTES = 65536
DOWNLOAD_TIMEOUT_SECONDS = 180
DEFAULT_HASHES = json.loads(
    (Path(__file__).resolve().parents[1] / "sdk" / "upscale_weights.json").read_text(encoding="utf8")
)["upscale-tspan"]
DEFAULT_MODEL_SOURCES = {
    2: {
        "filename": "tspan_2x.pth",
        "license": "Apache-2.0",
        "url": "https://objectstorage.us-phoenix-1.oraclecloud.com/n/ax6ygfvpvzka/b/open-modeldb-files/o/2x-spanx2-ch48.pth",
    },
    4: {
        "filename": "tspan_4x.pth",
        "license": "Apache-2.0",
        "url": "https://objectstorage.us-phoenix-1.oraclecloud.com/n/ax6ygfvpvzka/b/open-modeldb-files/o/4x-spanx4-ch48.pth",
    },
}


class EngineFailure(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def _invalid(message):
    raise EngineFailure("INVALID_INPUT", message)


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

    scale = params.get("scale", DEFAULT_SCALE)
    if type(scale) is not int or scale not in SCALES:
        _invalid("params.scale must be 2 or 4")

    tile_size = params.get("tile_size", DEFAULT_TILE_SIZE)
    if type(tile_size) is not int or not (MIN_TILE_SIZE <= tile_size <= MAX_TILE_SIZE):
        _invalid(f"params.tile_size must be an integer between {MIN_TILE_SIZE} and {MAX_TILE_SIZE}")

    tile_overlap = params.get("tile_overlap", DEFAULT_TILE_OVERLAP)
    if type(tile_overlap) is not int or tile_overlap < 0 or tile_overlap * 2 >= tile_size:
        _invalid("params.tile_overlap must satisfy 0 <= tile_overlap < tile_size / 2")

    device = params.get("device", "auto")
    if type(device) is not str or device not in DEVICES:
        _invalid("params.device must be auto, cuda, rocm or cpu")

    model_path = params.get("model_path")
    if model_path is not None:
        if type(model_path) is not str or not model_path.strip():
            _invalid("params.model_path must be a non-empty string when provided")
        model_path = Path(model_path)

    dry_run = params.get("dry_run_upscale", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_upscale must be a boolean")

    allow_download = params.get("allow_download", True)
    if type(allow_download) is not bool:
        _invalid("params.allow_download must be a boolean")

    return {
        "source": source,
        "output": output,
        "scale": scale,
        "tile_size": tile_size,
        "tile_overlap": tile_overlap,
        "device": device,
        "model_path": model_path,
        "dry_run": dry_run,
        "allow_download": allow_download,
        "private_mode": bool(spec.get("private_mode", False)),
        "clip_range": spec.get("clip_range"),
    }


def is_out_of_memory(error):
    return hinomo_device.is_gpu_oom(error)


def load_modules():
    try:
        import av
        import cv2
        import numpy
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"required Python package is missing: {error.name}") from error
    return av, cv2, numpy


def resolve_default_model_path(scale):
    override = os.environ.get("HINOMO_DATA_DIR")
    if override:
        base = Path(override)
    elif os.name == "nt" and os.environ.get("LOCALAPPDATA"):
        base = Path(os.environ["LOCALAPPDATA"]) / "HinomoStudio"
    else:
        xdg = os.environ.get("XDG_DATA_HOME")
        if xdg:
            base = Path(xdg) / "hinomo-studio"
        else:
            base = Path.home() / ".local" / "share" / "hinomo-studio"
    models_dir = base / "models" / "upscale-tspan"
    for filename in (f"tspan_{scale}x.pth", f"tspan_{scale}x.safetensors", f"span_{scale}x.pth"):
        candidate = models_dir / filename
        if candidate.is_file():
            return candidate
    return models_dir / f"tspan_{scale}x.pth"


def tile_starts(length, tile_size, overlap):
    if length <= tile_size:
        return [0]
    stride = tile_size - overlap
    starts = list(range(0, length - tile_size, stride))
    last = length - tile_size
    if not starts or starts[-1] != last:
        starts.append(last)
    return starts


def blend_weight_1d(size, feather_start, feather_end, numpy):
    weights = numpy.ones(size, dtype=numpy.float32)
    if feather_start > 0:
        ramp = numpy.linspace(0.0, 1.0, feather_start + 2, dtype=numpy.float32)[1:-1]
        weights[:feather_start] = ramp
    if feather_end > 0:
        ramp = numpy.linspace(1.0, 0.0, feather_end + 2, dtype=numpy.float32)[1:-1]
        weights[size - feather_end :] = numpy.minimum(weights[size - feather_end :], ramp)
    return weights


def build_dry_run_upscaler(scale, cv2):
    def upscale(frame_rgb, _session):
        height, width = frame_rgb.shape[:2]
        return cv2.resize(frame_rgb, (width * scale, height * scale), interpolation=cv2.INTER_CUBIC)

    return upscale


def download_default_model(scale, target_path):
    meta = DEFAULT_MODEL_SOURCES.get(scale)
    if meta is None:
        raise EngineFailure("MODEL_MISSING", f"no default SPAN model configured for {scale}x")

    target_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = None
    digest = hashlib.sha256()
    try:
        fd, tmp_name = tempfile.mkstemp(prefix=".tspan-dl-", suffix=".part", dir=str(target_path.parent))
        tmp_path = Path(tmp_name)
        request = urllib.request.Request(meta["url"], headers={"User-Agent": "hinomo-studio/0.1"})
        with os.fdopen(fd, "wb") as handle, urllib.request.urlopen(request, timeout=DOWNLOAD_TIMEOUT_SECONDS) as resp:
            if getattr(resp, "status", 200) != 200:
                raise OSError(f"unexpected HTTP status {resp.status}")
            while True:
                chunk = resp.read(DOWNLOAD_CHUNK_BYTES)
                if not chunk:
                    break
                digest.update(chunk)
                handle.write(chunk)
        actual_sha = digest.hexdigest()
        if actual_sha != DEFAULT_HASHES[meta["filename"]]:
            raise EngineFailure(
                "MODEL_MISSING",
                f"downloaded SPAN {scale}x weights failed SHA-256 verification",
            )
        os.replace(str(tmp_path), str(target_path))
        tmp_path = None
        return target_path
    except EngineFailure:
        raise
    except Exception as error:
        raise EngineFailure(
            "MODEL_MISSING",
            f"failed to download default SPAN {scale}x weights ({meta['license']}): {type(error).__name__}",
        ) from error
    finally:
        if tmp_path is not None:
            tmp_path.unlink(missing_ok=True)


def resolve_weights(request):
    explicit_model_path = request["model_path"]
    if explicit_model_path is not None:
        weights = explicit_model_path
        if not weights.is_file():
            raise EngineFailure("MODEL_MISSING", "TSPAN model weights file not found")
    else:
        weights = resolve_default_model_path(request["scale"])
        if not weights.is_file():
            offline = os.environ.get("HINOMO_OFFLINE") == "1"
            if request.get("private_mode") or not request.get("allow_download", True) or offline:
                raise EngineFailure("MODEL_MISSING", "TSPAN model weights file not found")
            weights = download_default_model(request["scale"], weights)
        elif weights.name == DEFAULT_MODEL_SOURCES[request["scale"]]["filename"]:
            with weights.open("rb") as local:
                if hashlib.file_digest(local, "sha256").hexdigest() != DEFAULT_HASHES[weights.name]:
                    raise EngineFailure("MODEL_MISSING", "cached TSPAN weights failed SHA-256 verification")

    return weights


def build_gfx1030_span(model, torch, device, numpy, tile_size, overlap):
    """Run the verified SPAN 2x network in FP16, keeping tile blending in FP32."""
    # Spandrel's Conv3XC recomputes the same inference kernel on every call.
    # Fuse once in FP32 before converting the frozen network to half precision.
    for name, block in list(model.named_modules()):
        if (type(block).__name__ == "Conv3XC" and getattr(block, "has_relu", True) is False
                and hasattr(block, "update_params") and hasattr(block, "eval_conv")):
            block.update_params()
            model.set_submodule(name, block.eval_conv)
    model.half()

    @lru_cache(maxsize=64)
    def weights(length, start, end):
        size = (end - start) * 2
        feather = min(overlap * 2, size // 2)
        ramp = blend_weight_1d(size, feather if start else 0, feather if end < length else 0, numpy)
        return torch.from_numpy(ramp).to(device)

    @torch.inference_mode()
    def upscale(frame_rgb, session):
        if session.cancelled.is_set():
            return None
        h, w = frame_rgb.shape[:2]
        pixels = torch.from_numpy(frame_rgb).to(device).permute(2, 0, 1).unsqueeze(0)
        pixels = pixels.contiguous().half().div_(255)
        if max(h, w) <= tile_size:
            result = model(pixels)[0].float().clamp_(0, 1)
        else:
            result = torch.zeros((3, h * 2, w * 2), device=device, dtype=torch.float32)
            norm = torch.zeros_like(result[0])
            for y in tile_starts(h, tile_size, overlap):
                bottom = min(y + tile_size, h)
                wy = weights(h, y, bottom)
                for x in tile_starts(w, tile_size, overlap):
                    if session.cancelled.is_set():
                        return None
                    right = min(x + tile_size, w)
                    tile = pixels[:, :, y:bottom, x:right].contiguous()
                    pred = model(tile)[0].float().clamp_(0, 1)
                    mask = wy[:, None] * weights(w, x, right)[None, :]
                    rows, cols = slice(2 * y, 2 * bottom), slice(2 * x, 2 * right)
                    result[:, rows, cols].addcmul_(pred, mask)
                    norm[rows, cols].add_(mask)
            result.div_(norm.clamp_min_(1e-6))
        output = result.mul_(255).add_(0.5).clamp_(0, 255).to(torch.uint8)
        return output.permute(1, 2, 0).contiguous().cpu().numpy()

    return upscale


def build_spandrel_upscaler(request, numpy, weights=None):
    if weights is None:
        weights = resolve_weights(request)

    try:
        import torch
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error

    try:
        torch_device = torch.device(hinomo_device.select_torch_device(torch, request["device"]))
    except RuntimeError as error:
        raise EngineFailure("UNSUPPORTED", str(error)) from error

    try:
        import spandrel
    except ImportError as error:
        raise EngineFailure("MODEL_MISSING", "spandrel is not installed in the Engine environment") from error

    try:
        descriptor = spandrel.ModelLoader(device=torch_device).load_from_file(weights)
    except (MemoryError, torch.cuda.OutOfMemoryError):
        raise
    except Exception as error:
        raise EngineFailure("MODEL_MISSING", f"TSPAN weights could not be loaded: {type(error).__name__}") from error

    model_scale = getattr(descriptor, "scale", None)
    if isinstance(model_scale, int) and model_scale != request["scale"]:
        raise EngineFailure(
            "INVALID_INPUT",
            f"loaded model scale ({model_scale}x) does not match requested scale ({request['scale']}x)",
        )
    model = descriptor.model.eval().to(torch_device)
    scale = request["scale"]
    tile_size = request["tile_size"]
    overlap = request["tile_overlap"]

    if (torch_device.type == "cuda" and hinomo_device.is_rocm(torch)
            and request["model_path"] is None and scale == 2
            and weights.name == DEFAULT_MODEL_SOURCES[2]["filename"]
            and descriptor.architecture.id == "SPAN" and descriptor.supports_half
            and getattr(torch.cuda.get_device_properties(torch_device), "gcnArchName", "").split(":")[0] == "gfx1030"):
        return build_gfx1030_span(model, torch, torch_device, numpy, tile_size, overlap)

    def upscale(frame_rgb, session):
        height, width = frame_rgb.shape[:2]
        out_h, out_w = height * scale, width * scale
        out_acc = numpy.zeros((out_h, out_w, 3), dtype=numpy.float32)
        weight_acc = numpy.zeros((out_h, out_w, 1), dtype=numpy.float32)

        y_starts = tile_starts(height, tile_size, overlap)
        x_starts = tile_starts(width, tile_size, overlap)

        with torch.inference_mode():
            for y0 in y_starts:
                y1 = min(y0 + tile_size, height)
                for x0 in x_starts:
                    if session.cancelled.is_set():
                        return None
                    x1 = min(x0 + tile_size, width)
                    tile = numpy.ascontiguousarray(frame_rgb[y0:y1, x0:x1], dtype=numpy.float32) / 255.0
                    tensor = torch.from_numpy(tile).permute(2, 0, 1).unsqueeze(0).to(torch_device)
                    pred = model(tensor)
                    pred_np = pred.squeeze(0).clamp(0.0, 1.0).permute(1, 2, 0).detach().cpu().numpy()

                    oy0, oy1 = y0 * scale, y1 * scale
                    ox0, ox1 = x0 * scale, x1 * scale
                    tile_h, tile_w = oy1 - oy0, ox1 - ox0
                    feather_px = overlap * scale
                    wy = blend_weight_1d(
                        tile_h,
                        min(feather_px, tile_h // 2) if y0 > 0 else 0,
                        min(feather_px, tile_h // 2) if y1 < height else 0,
                        numpy,
                    )
                    wx = blend_weight_1d(
                        tile_w,
                        min(feather_px, tile_w // 2) if x0 > 0 else 0,
                        min(feather_px, tile_w // 2) if x1 < width else 0,
                        numpy,
                    )
                    mask = (wy[:, None] * wx[None, :])[..., None]
                    out_acc[oy0:oy1, ox0:ox1] += pred_np[:tile_h, :tile_w] * mask
                    weight_acc[oy0:oy1, ox0:ox1] += mask

        blended = out_acc / numpy.maximum(weight_acc, 1e-6)
        return numpy.clip(blended * 255.0 + 0.5, 0.0, 255.0).astype(numpy.uint8)

    return upscale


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


def encode_frames(session, request, modules, upscaler_factory):
    av, _, _ = modules
    output = request["output"]
    codec = CODECS[output.suffix.lower()]
    clip = request["clip_range"]
    scale = request["scale"]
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

        upscale = upscaler_factory()
        in_width, in_height = stream.codec_context.width, stream.codec_context.height
        out_width, out_height = in_width * scale, in_height * scale
        if codec == "libx264":
            out_width -= out_width % 2
            out_height -= out_height % 2
        if clip:
            source.seek(clip["start_ms"] * 1000, backward=True)

        output.parent.mkdir(parents=True, exist_ok=True)
        with av.open(str(output), "w") as sink:
            video = sink.add_stream(codec, rate=rate)
            context = video.codec_context
            context.width, context.height = out_width, out_height
            if codec == "ffv1":
                context.pix_fmt = "bgr0"
                context.options = {"level": "3", "slicecrc": "1"}
            else:
                context.pix_fmt = "yuv420p"
                context.options = {"crf": "18", "preset": "medium"}
            time_base = Fraction(rate.denominator, rate.numerator)
            context.time_base = time_base

            done, last_report = 0, 0.0
            for decoded in source.decode(stream):
                moment = decoded.time if decoded.time is not None else start_seconds
                if moment < start_seconds:
                    continue
                if moment >= end_seconds:
                    break
                if session.cancelled.is_set():
                    return False
                pixels = decoded.to_ndarray(format="rgb24")[:in_height, :in_width]
                upscaled = upscale(pixels, session)
                if upscaled is None or session.cancelled.is_set():
                    return False
                upscaled = upscaled[:out_height, :out_width]
                frame = av.VideoFrame.from_ndarray(upscaled, format="rgb24").reformat(format=context.pix_fmt)
                frame.pts, frame.time_base = done, time_base
                for packet in video.encode(frame):
                    sink.mux(packet)
                done += 1
                now = time.monotonic()
                if done == 1 or now - last_report >= PROGRESS_INTERVAL_SECONDS:
                    session.progress(done, max(total, done), PROGRESS_MESSAGE)
                    last_report = now
            if session.cancelled.is_set():
                return False
            if done == 0:
                _invalid("no frames fall inside the requested range")
            for packet in video.encode(None):
                sink.mux(packet)
        session.progress(done, done, PROGRESS_MESSAGE)
    return True


def run(session, request):
    weights = None if request["dry_run"] else resolve_weights(request)
    modules = load_modules()
    _, cv2, numpy = modules
    if request["dry_run"]:
        factory = lambda: build_dry_run_upscaler(request["scale"], cv2)
    else:
        factory = lambda: build_spandrel_upscaler(request, numpy, weights)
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
            session.error("OOM", "out of memory during TSPAN upscaling")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
