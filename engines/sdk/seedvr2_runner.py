"""Shared video upscaling and SeedVR2 IPC v1 runner. Callers must import hinomo_ipc first."""

import hashlib
import json
import math
import os
import sys
import tempfile
import urllib.request
from fractions import Fraction
from pathlib import Path

from upscale_output import EngineFailure, finish_frame, invalid as _invalid, parse_target, resolve_target

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
PRECISIONS = ("fp8", "bf16", "fp16")
ATTENTIONS = ("sdpa", "flash_attn")
COLOR_CORRECTIONS = ("lab", "none")
DEVICES = ("auto", "cuda", "cpu")
MIN_VAE_TILE = 128
PROGRESS_MESSAGE = "upscale batch"


def parse_video_request(spec, defaults):
    params = spec["params"]
    source = Path(spec["source_media"])
    output = Path(spec["output_path"])
    if not source.is_file():
        _invalid("source media does not exist")
    if output.suffix.lower() not in CODECS:
        _invalid("output extension must be .mkv or .mp4")
    if output.exists():
        _invalid("output path already exists")

    target = parse_target(params, defaults.get("scale", 2))

    attention = params.get("attention", defaults.get("attention", "sdpa"))
    if type(attention) is not str or attention not in ATTENTIONS:
        _invalid("params.attention must be sdpa or flash_attn")

    model_path = params.get("model_path")
    if model_path is not None:
        if type(model_path) is not str or not model_path.strip():
            _invalid("params.model_path must be a non-empty string when provided")
        model_path = Path(model_path)

    dry_run = params.get("dry_run_upscale", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_upscale must be a boolean")

    allow_download = params.get("allow_download", defaults.get("allow_download", True))
    if type(allow_download) is not bool:
        _invalid("params.allow_download must be a boolean")

    return {
        "source": source,
        "output": output,
        "target": target,
        "attention": attention,
        "model_path": model_path,
        "dry_run": dry_run,
        "allow_download": allow_download,
        "private_mode": spec["private_mode"],
        "clip_range": spec.get("clip_range"),
    }


def parse_request(spec, defaults):
    apple = os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps"
    if apple:
        # NumZ loads FP16 checkpoints and converts them to BF16 for MPS.
        defaults = {**defaults, "precision": "fp16", "batch_size": 1, "blocks_to_swap": 0}
    request = parse_video_request(spec, defaults)
    params = spec["params"]
    precision = params.get("precision", defaults.get("precision", "fp8"))
    if type(precision) is not str or precision not in PRECISIONS:
        _invalid("params.precision must be fp8, bf16 or fp16")

    color_correction = params.get("color_correction", defaults.get("color_correction", "lab"))
    if type(color_correction) is not str or color_correction not in COLOR_CORRECTIONS:
        _invalid("params.color_correction must be lab or none")

    enc_tile = params.get("vae_encode_tile_size", defaults.get("vae_encode_tile_size", 512))
    if type(enc_tile) is not int or enc_tile < MIN_VAE_TILE:
        _invalid(f"params.vae_encode_tile_size must be an integer >= {MIN_VAE_TILE}")

    dec_tile = params.get("vae_decode_tile_size", defaults.get("vae_decode_tile_size", 512))
    if type(dec_tile) is not int or not MIN_VAE_TILE <= dec_tile <= 512:
        _invalid(f"params.vae_decode_tile_size must be an integer between {MIN_VAE_TILE} and 512")

    vae_overlap = params.get("vae_overlap", defaults.get("vae_overlap", 64))
    min_tile = min(enc_tile, dec_tile)
    if type(vae_overlap) is not int or vae_overlap < 0 or vae_overlap * 2 >= min_tile:
        _invalid("params.vae_overlap must satisfy 0 <= vae_overlap < min(encode_tile, decode_tile) / 2")

    batch_size = params.get("batch_size", defaults.get("batch_size", 5))
    if type(batch_size) is not int or batch_size < 1 or (batch_size - 1) % 4 != 0:
        _invalid("params.batch_size must satisfy 4n+1 (1, 5, 9, ...)")

    blocks_to_swap = params.get("blocks_to_swap", defaults.get("blocks_to_swap", 0))
    if type(blocks_to_swap) is not int or blocks_to_swap < 0:
        _invalid("params.blocks_to_swap must be a non-negative integer")

    device = params.get("device", "auto")
    if apple:
        if device not in ("auto", "mps"):
            _invalid("params.device must be auto or mps")
        if request["output"].suffix.lower() != ".mkv":
            _invalid("macOS uses an FFV1 .mkv intermediate")
        if precision != "fp16" or request["attention"] != "sdpa" or blocks_to_swap != 0:
            _invalid("SeedVR2 on Apple MPS requires fp16 weights, sdpa and blocks_to_swap=0")
    elif type(device) is not str or device not in DEVICES:
        _invalid("params.device must be auto, cuda or cpu")

    return {
        **request,
        "precision": precision,
        "color_correction": color_correction,
        "vae_encode_tile_size": enc_tile,
        "vae_decode_tile_size": dec_tile,
        "vae_overlap": vae_overlap,
        "batch_size": batch_size,
        "blocks_to_swap": blocks_to_swap,
        "device": device,
    }


def is_out_of_memory(error):
    torch = sys.modules.get("torch")
    oom_type = getattr(getattr(torch, "cuda", None), "OutOfMemoryError", None)
    return (isinstance(error, MemoryError) or (oom_type is not None and isinstance(error, oom_type))
            or (os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps"
                and "mps backend out of memory" in str(error).lower()))


def load_modules():
    try:
        import av
        import cv2
        import numpy
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"required Python package is missing: {error.name}") from error
    return av, cv2, numpy


def resolve_default_model_dir(engine_id):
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
    return base / "models" / engine_id


def apply_lab_color_correction(reference_rgb, target_rgb, cv2, numpy):
    ref_lab = cv2.cvtColor(reference_rgb, cv2.COLOR_RGB2LAB).astype(numpy.float32)
    tgt_lab = cv2.cvtColor(target_rgb, cv2.COLOR_RGB2LAB).astype(numpy.float32)
    ref_mean = ref_lab.mean(axis=(0, 1), keepdims=True)
    ref_std = numpy.maximum(ref_lab.std(axis=(0, 1), keepdims=True), 1e-4)
    tgt_mean = tgt_lab.mean(axis=(0, 1), keepdims=True)
    tgt_std = numpy.maximum(tgt_lab.std(axis=(0, 1), keepdims=True), 1e-4)
    corrected = (tgt_lab - tgt_mean) * (ref_std / tgt_std) + ref_mean
    corrected = numpy.clip(corrected + 0.5, 0, 255).astype(numpy.uint8)
    return cv2.cvtColor(corrected, cv2.COLOR_LAB2RGB)


def build_dry_run_batch_upscaler(request, cv2, numpy):
    scale = request["scale"]
    use_lab = request["color_correction"] == "lab"

    def upscale_batch(frames, session):
        out = []
        for frame_rgb in frames:
            if session.cancelled.is_set():
                return None
            h, w = frame_rgb.shape[:2]
            upscaled = cv2.resize(frame_rgb, (w * scale, h * scale), interpolation=cv2.INTER_CUBIC)
            if use_lab:
                upscaled = apply_lab_color_correction(frame_rgb, upscaled, cv2, numpy)
            out.append(upscaled)
        return out

    return upscale_batch


WEIGHT_SETS = json.loads(Path(__file__).with_name("upscale_weights.json").read_text(encoding="utf8"))


def check_download_root(root):
    model = checked_path(root).resolve()
    for key in ("HINOMO_SEEDVR2_DIR", "HINOMO_MANAGED_SEEDVR2_DIR",
                "HINOMO_PROPAINTERX_DIR", "HINOMO_MANAGED_PROPAINTERX_DIR",
                "HINOMO_MANAGED_DIFFUERASER_DIR"):
        if key in os.environ:
            source = checked_path(Path(os.environ[key])).resolve()
            if model.is_relative_to(source) or source.is_relative_to(model):
                raise EngineFailure("INVALID_INPUT", f"model folder overlaps {key}: {model}")


def download_weight(target, url, expected, session):
    check_download_root(target.parent)
    target.parent.mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256()
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(dir=target.parent, suffix=".part", delete=False) as out:
            temporary = Path(out.name)
            with urllib.request.urlopen(url, timeout=180) as response:
                while chunk := response.read(1024 * 1024):
                    if session.cancelled.is_set():
                        return
                    digest.update(chunk)
                    out.write(chunk)
        if digest.hexdigest() != expected:
            raise EngineFailure("MODEL_MISSING", f"SHA-256 mismatch for {target.name}")
        check_download_root(target.parent)
        checked_path(target)
        temporary.replace(target)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def prepare_weights(session, engine_id, request, weights):
    root = request["model_path"] or resolve_default_model_dir(engine_id)
    can_download = (
        request["model_path"] is None
        and request["allow_download"]
        and not request["private_mode"]
        and os.environ.get("HINOMO_OFFLINE") != "1"
    )
    try:
        for name, (url, expected) in weights.items():
            target = checked_path(root / name) if request["model_path"] is None else root / name
            if target.is_file():
                with target.open("rb") as local:
                    if hashlib.file_digest(local, "sha256").hexdigest() == expected:
                        continue
            if not can_download:
                raise EngineFailure("MODEL_MISSING", f"missing or invalid model weight: {name}")
            check_download_root(root)
            session.progress(0, 1, f"downloading {name}")
            download_weight(target, url, expected, session)
            if session.cancelled.is_set():
                break
    except OSError as error:
        raise EngineFailure("MODEL_MISSING", f"weight preparation failed: {type(error).__name__}") from error
    return root.resolve()


def checked_path(path):
    if not path.is_absolute() or ".." in path.parts or any(
        part.is_symlink() or getattr(part, "is_junction", lambda: False)()
        for part in (path, *path.parents)
    ):
        raise EngineFailure("INVALID_INPUT", "unsafe or linked engine path")
    return path


def source_script(name, revision, entry, legacy=None):
    default = resolve_default_model_dir(name).parents[1] / "sources" / name / revision
    for key in (f"HINOMO_{name.upper()}_DIR", f"HINOMO_MANAGED_{name.upper()}_DIR"):
        if key in os.environ:
            root = Path(os.environ[key])
            break
    else:
        key = name
        root = legacy if legacy and not default.exists() else default
    try:
        script = checked_path(root / entry)
        if script.is_file() and script.resolve().parent == root.resolve():
            return script.resolve()
    except (OSError, EngineFailure):
        pass
    raise EngineFailure("UNSUPPORTED", f"invalid {key}: expected {entry} in {root}")


def seed_script():
    return source_script("seedvr2", "f7362118d67db1045f4374428a0f5c814c7d0b7a", "inference_cli.py")


def _require_seedvr2_mps(request):
    from apple_mps import require_mps

    # NumZ's CLI sets both watermarks to zero at import time, disabling the
    # allocator limit. Bound the worker before torch or the CLI is imported.
    os.environ["PYTORCH_MPS_HIGH_WATERMARK_RATIO"] = "1.0"
    os.environ["PYTORCH_MPS_LOW_WATERMARK_RATIO"] = "0.9"
    try:
        import torch
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"missing NumZ runtime dependency: {error.name}") from error
    require_mps(torch, request["device"], EngineFailure)


def prepare_seedvr2(session, variant, request):
    online = request["allow_download"] and not request["private_mode"] and os.getenv("HINOMO_OFFLINE") != "1"
    if "HINOMO_SEEDVR2_DIR" in os.environ or "HINOMO_MANAGED_SEEDVR2_DIR" in os.environ or online:
        seed_script()
    if os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps" and online and request["model_path"] is None:
        # Fail before attempting a multi-GB download on an unsupported device.
        _require_seedvr2_mps(request)
    precision = "fp8" if request["precision"] == "fp8" else "fp16"
    required = WEIGHT_SETS[f"seed-{variant}-{precision}"]
    dit = next(name for name in required if name.startswith("seedvr2_"))
    base = "https://huggingface.co/numz/SeedVR2_comfyUI/resolve/main/"
    dit_base = base.replace("numz/", "AInVFX/") if variant == "7b" and precision == "fp8" else base
    vae = "ema_vae_fp16.safetensors"
    weights = {dit: (dit_base + dit, required[dit]), vae: (base + vae, required[vae])}
    root = prepare_weights(session, f"upscale-seedvr2-{variant}", request, weights)
    return root, dit


def build_seedvr2_batch_upscaler(request, modules, model):
    _, cv2, numpy = modules
    model_dir, dit = model
    script = seed_script()
    apple = os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps"
    if apple:
        _require_seedvr2_mps(request)
    sys.path.insert(0, str(script.parent))
    try:
        import torch
        import inference_cli
        if Path(inference_cli.__file__).resolve() != script:
            raise EngineFailure("UNSUPPORTED", "unexpected SeedVR2 module")
        if apple:
            from src.core.model_configuration import find_model_file

            if inference_cli.get_gpu_backend() != "mps" or inference_cli._device_id_to_name("0") != "mps":
                raise EngineFailure("UNSUPPORTED", "NumZ SeedVR2 did not select Apple MPS")
            if inference_cli.DEFAULT_VAE != "ema_vae_fp16.safetensors":
                raise EngineFailure("UNSUPPORTED", "unexpected SeedVR2 VAE")
            # NumZ prefers files discovered in ./models/SEEDVR2 over --model_dir.
            # Only allow the two files that prepare_weights verified.
            for name in (dit, inference_cli.DEFAULT_VAE):
                if Path(find_model_file(name, str(model_dir))).resolve() != (model_dir / name).resolve():
                    raise EngineFailure("MODEL_MISSING", f"unexpected SeedVR2 weight location: {name}")
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"missing NumZ runtime dependency: {error.name}") from error

    if not apple:
        if request["device"] == "cpu" or not torch.cuda.is_available():
            raise EngineFailure("UNSUPPORTED", "NumZ SeedVR2 requires CUDA")
        if request["precision"] == "bf16" and not torch.cuda.is_bf16_supported():
            raise EngineFailure("UNSUPPORTED", "CUDA device does not support bf16")

    attention = "flash_attn_2" if request["attention"] == "flash_attn" else "sdpa"
    # The pinned CLI maps device ID 0 to MPS on Mac. Keep cached models on
    # that device instead of transferring them to the CPU between batches.
    offload = "0" if apple else "cpu"
    argv = [
        "inference_cli.py", str(request["source"]),
        "--model_dir", str(model_dir), "--dit_model", dit,
        "--attention_mode", attention, "--color_correction", request["color_correction"],
        "--batch_size", str(request["batch_size"]), "--uniform_batch_size",
        "--blocks_to_swap", str(request["blocks_to_swap"]),
        "--vae_encode_tiled", "--vae_decode_tiled",
        "--vae_encode_tile_size", str(request["vae_encode_tile_size"]),
        "--vae_decode_tile_size", str(request["vae_decode_tile_size"]),
        "--vae_encode_tile_overlap", str(request["vae_overlap"]),
        "--vae_decode_tile_overlap", str(request["vae_overlap"]),
        "--cache_dit", "--cache_vae", "--dit_offload_device", offload, "--vae_offload_device", offload,
    ]
    if apple:
        argv += ["--tensor_offload_device", "none"]
    try:
        original_argv, sys.argv = sys.argv, argv
        args = inference_cli.parse_arguments()
    except SystemExit as error:
        raise EngineFailure("UNSUPPORTED", "incompatible NumZ inference_cli.py arguments") from error
    finally:
        sys.argv = original_argv

    cache = {}

    def upscale_batch(frames, session):
        height, width = frames[0].shape[:2]
        target = (width * request["scale"], height * request["scale"])
        args.resolution = min(target)
        pixels = torch.from_numpy(numpy.stack(frames)).float().div_(255)
        # The CLI's file entry point downloads weights and re-encodes video.
        result = inference_cli._single_gpu_direct_processing(pixels, args, "0", cache)
        if session.cancelled.is_set():
            return None
        if result.shape[0] != len(frames):
            raise EngineFailure("ENGINE_CRASH", "SeedVR2 returned an unexpected frame count")
        rgb = result.float().clamp(0, 1).mul(255).round().byte().cpu().numpy()
        return [cv2.resize(frame, target) if frame.shape[:2] != target[::-1] else frame for frame in rgb]

    return upscale_batch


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


def seek_video(source, stream, start):
    # PyAV's seek target is absolute, while IPC clip bounds are relative to the video.
    target = (stream.start_time or 0) + math.floor(start / stream.time_base)
    source.seek(target, backward=True, stream=stream)


class VideoWriter:
    """Keep frame times through model batches, including the last FFV1 packet."""

    def __init__(self, sink, stream, rate, preserve_pts):
        self.sink, self.stream = sink, stream
        self.period = Fraction(1, rate)
        self.preserve_pts = preserve_pts
        # Matroska stores timestamps in milliseconds. Round absolute positions
        # once instead of accumulating rounded intervals at fractional rates.
        self.time_base = Fraction(1, 1000) if preserve_pts else self.period
        stream.codec_context.time_base = self.time_base
        self.first = None
        self.previous_pts = -1
        self.pending = None
        self.last_end = None
        self.count = 0

    @staticmethod
    def seek_clip(source, stream, clip):
        if clip["start_ms"]:
            seek_video(source, stream, Fraction(clip["start_ms"], 1000))

    def decode(self, source, stream, clip, *, seek=True):
        start = Fraction(clip["start_ms"], 1000) if clip else 0
        end = Fraction(clip["end_ms"], 1000) if clip else math.inf
        origin = (stream.start_time or 0) * stream.time_base
        if seek and clip:
            self.seek_clip(source, stream, clip)
        for frame in source.decode(stream):
            moment = frame.pts * frame.time_base - origin if frame.pts is not None else None
            if moment is not None and moment < start:
                continue
            if moment is not None and moment >= end:
                self.last_end = end
                break
            duration = getattr(frame, "duration", 0)
            duration = duration * frame.time_base if duration else self.period
            yield frame, (moment, min(moment + duration, end) if moment is not None else None)

    def write(self, frame, timing):
        moment, end = timing
        pts = self.count
        if self.preserve_pts:
            if moment is None:
                moment = self.first + self.count * self.period if self.count else 0
            if self.first is None:
                self.first = moment
            pts = round((moment - self.first) / self.time_base)
            # Upstream decoders can repeat a damaged frame with its old PTS.
            pts = max(pts, self.previous_pts + 1)
            self.previous_pts = pts
            self.frame_end = end
        frame.pts, frame.time_base = pts, self.time_base
        self._encode(frame)
        self.count += 1

    def _encode(self, frame):
        for packet in self.stream.encode(frame):
            if not self.preserve_pts:
                self.sink.mux(packet)
                continue
            if self.pending is not None:
                self._mux_pending(packet.pts)
            self.pending = packet

    def _mux_pending(self, end_pts):
        # FFV1 ignores frame.duration. The muxer reads duration from the packet.
        self.pending.duration = max(1, end_pts - self.pending.pts)
        self.sink.mux(self.pending)
        self.pending = None

    def finish(self):
        self._encode(None)
        if self.pending is not None:
            end = self.last_end if self.last_end is not None else self.frame_end
            end_pts = round((end - self.first) / self.time_base) if end is not None else 0
            if end_pts <= self.pending.pts:
                end_pts = self.pending.pts + round(self.period / self.time_base)
            self._mux_pending(end_pts)


def encode_frames(session, engine_id, request, modules, upscaler_factory):
    av, cv2, _ = modules
    output = request["output"]
    codec = CODECS[output.suffix.lower()]
    clip = request["clip_range"]
    batch_size = request["batch_size"]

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
        session.progress(
            0,
            total,
            f"loading {engine_id} (batch={batch_size})",
        )

        in_width, in_height = stream.codec_context.width, stream.codec_context.height
        scale, output_size = resolve_target(request["target"], in_width, in_height)
        upscale_batch = upscaler_factory(scale)
        if clip:
            VideoWriter.seek_clip(source, stream, clip)

        output.parent.mkdir(parents=True, exist_ok=True)
        with av.open(str(output), "w") as sink:
            video = sink.add_stream(codec, rate=rate)
            context = video.codec_context
            context.width, context.height = output_size
            if codec == "ffv1":
                context.pix_fmt = "bgr0"
                context.options = {"level": "3", "slicecrc": "1"}
            else:
                context.pix_fmt = "yuv420p"
                context.options = {"crf": "18", "preset": "medium"}
            writer = VideoWriter(sink, video, rate, codec == "ffv1")

            done = 0
            batch_idx = 0
            buffer = []
            timings = []

            def flush_batch():
                nonlocal done, batch_idx
                if not buffer:
                    return True
                if session.cancelled.is_set():
                    return False
                batch_idx += 1
                results = upscale_batch(buffer, session)
                buffer.clear()
                if results is None or session.cancelled.is_set():
                    return False
                for upscaled, timing in zip(results, timings, strict=True):
                    if session.cancelled.is_set():
                        return False
                    rgb = finish_frame(upscaled, output_size, cv2)
                    frame = av.VideoFrame.from_ndarray(rgb, format="rgb24").reformat(format=context.pix_fmt)
                    writer.write(frame, timing)
                    done += 1
                timings.clear()
                session.progress(
                    done,
                    max(total, done),
                    f"{PROGRESS_MESSAGE} {batch_idx} ({engine_id})",
                )
                return True

            for decoded, timing in writer.decode(source, stream, clip, seek=False):
                if session.cancelled.is_set():
                    return False
                buffer.append(decoded.to_ndarray(format="rgb24")[:in_height, :in_width].copy())
                timings.append(timing)
                if len(buffer) >= batch_size:
                    if not flush_batch():
                        return False
            if not flush_batch():
                return False
            if session.cancelled.is_set():
                return False
            if done == 0:
                _invalid("no frames fall inside the requested range")
            writer.finish()
        session.progress(done, done, f"upscale complete ({engine_id})")
    return True


def run(session, engine_id, request, prepare, build):
    model = None
    if not request["dry_run"]:
        model = prepare(session, request)
        if session.cancelled.is_set():
            session.emit("cancelled")
            return 0
    modules = load_modules()
    _, cv2, numpy = modules

    def factory(scale):
        request["scale"] = scale
        if request["dry_run"]:
            return build_dry_run_batch_upscaler(request, cv2, numpy)
        return build(request, modules, model)

    finished = False
    try:
        finished = encode_frames(session, engine_id, request, modules, factory)
    finally:
        if not finished:
            request["output"].unlink(missing_ok=True)
    if not finished:
        session.emit("cancelled")
        return 0
    session.result(request["output"])
    return 0


def run_engine(hinomo_ipc, engine_id, parse, prepare, build):
    session = hinomo_ipc.EngineSession()
    try:
        spec = session.receive_run()
    except (EOFError, ValueError):
        return 2
    session.emit("ready")
    try:
        return run(session, engine_id, parse(spec), prepare, build)
    except EngineFailure as failure:
        session.error(failure.code, str(failure))
        return 1
    except Exception as error:
        if is_out_of_memory(error):
            torch = sys.modules.get("torch")
            if torch is not None and torch.cuda.is_available():
                torch.cuda.empty_cache()
            session.error("OOM", f"out of memory during {engine_id} upscaling")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1



def main(hinomo_ipc, variant, defaults):
    return run_engine(
        hinomo_ipc,
        f"upscale-seedvr2-{variant}",
        lambda spec: parse_request(spec, defaults),
        lambda session, request: prepare_seedvr2(session, variant, request),
        build_seedvr2_batch_upscaler,
    )
