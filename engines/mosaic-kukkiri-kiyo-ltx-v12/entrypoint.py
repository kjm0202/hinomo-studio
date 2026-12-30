"""Kiyo LTX-2.5 restoration with CUDA staged or Apple MPS single-pass execution (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)

import collections  # noqa: E402
import cli_progress  # noqa: E402
import importlib.util  # noqa: E402
import json  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import subprocess  # noqa: E402
import shutil  # noqa: E402
import threading  # noqa: E402
import time  # noqa: E402
from fractions import Fraction  # noqa: E402

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
NVDEC_SAFE_CODECS = frozenset({"h264", "hevc", "av1", "vp9"})
MODELS = ("kiyo-ltx-v1.2",)
SENSITIVITIES = ("low", "medium", "high")
STAGED_MODES = ("auto", "single", "staged")
DEVICES = ("auto", "cuda", "cpu")
DEFAULT_MODEL = "kiyo-ltx-v1.2"
DEFAULT_SENSITIVITY = "high"
DEFAULT_STAGED_MODE = "auto"
DEFAULT_STAGED_PASSES = 3
DEFAULT_MIN_FREE_VRAM_MB = 7680
MAC_LTX_MIN_GIB = 36  # kukkiri v0.19.9 cli.MAC_LTX_MIN_GB
_APPLE_WEIGHTS = {
    "detector.json": "ltx-v1/kiyo-ltx-v1-detector.json",
    "detector.safetensors": "ltx-v1/kiyo-ltx-v1-detector.safetensors",
    "restorer.safetensors": "ltx-v1/kiyo-ltx-v1-restorer.safetensors",
    "detectors/detector-v2/detector.json": "detectors/detector-v2/kiyo-detector-v2-detector.json",
    "detectors/detector-v2/detector.safetensors": "detectors/detector-v2/kiyo-detector-v2-detector.safetensors",
    "shared/ltx-2.5-22b-distilled/ltx-transformer.safetensors":
        "shared/ltx-2.5-22b-distilled/ltx-2.5-22b-distilled-transformer-int8.safetensors",
    "shared/ltx-2.5-22b-distilled/ltx-vae.safetensors": "ltx-v1/kiyo-ltx-v1-vae.safetensors",
    "shared/ltx-2.5-22b-distilled/ltx-prompt.safetensors": "ltx-v1/kiyo-ltx-v1-prompt.safetensors",
    "ltx-v1.2-lora.safetensors": "ltx-v1.2/kiyo-ltx-v1.2-lora.safetensors",
}
HEARTBEAT_INTERVAL_SECONDS = 2.0
DRY_RUN_FILTER_PARAMS = {
    "low": (5, 20.0, 20.0),
    "medium": (7, 40.0, 40.0),
    "high": (9, 60.0, 60.0),
}
OOM_MARKERS = (
    "cuda out of memory",
    "outofmemoryerror",
    "memoryerror",
    "cublas_status_alloc_failed",
    "cudnn_status_alloc_failed",
    "out of memory",
)
MODEL_MISSING_MARKERS = (
    "model not found",
    "weights not found",
    "filenotfounderror",
    "no such file or directory",
)


class EngineFailure(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def _invalid(message):
    raise EngineFailure("INVALID_INPUT", message)


def parse_request(spec):
    params = spec["params"]
    apple = os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps"
    source = Path(spec["source_media"])
    output = Path(spec["output_path"])
    if not source.is_file():
        _invalid("source media does not exist")
    if output.suffix.lower() not in CODECS:
        _invalid("output extension must be .mkv or .mp4")
    if output.exists():
        _invalid("output path already exists")

    resume_job_dir = params.get("resume_job_dir")
    if "resume_job_dir" in params:
        if apple:
            _invalid("Apple MPS does not support CUDA checkpoints")
        if not isinstance(resume_job_dir, str) or not resume_job_dir.strip():
            _invalid("params.resume_job_dir must be a non-empty string")
        resume_job_dir = Path(resume_job_dir)
        if (not resume_job_dir.is_absolute() or not resume_job_dir.name.endswith(".kukkiri-job")
                or not (resume_job_dir / "job.json").is_file()):
            _invalid("invalid kukkiri checkpoint directory")

    model = params.get("model", DEFAULT_MODEL)
    if type(model) is not str or model not in MODELS:
        _invalid("params.model must be 'kiyo-ltx-v1.2'")

    sensitivity = params.get("sensitivity", DEFAULT_SENSITIVITY)
    if type(sensitivity) is not str or sensitivity not in SENSITIVITIES:
        _invalid("params.sensitivity must be low, medium or high")

    staged_mode = params.get("staged_mode", DEFAULT_STAGED_MODE)
    if type(staged_mode) is not str or staged_mode not in STAGED_MODES:
        _invalid("params.staged_mode must be auto, single or staged")

    staged_passes = params.get("staged_passes", DEFAULT_STAGED_PASSES)
    if type(staged_passes) is not int or not (1 <= staged_passes <= 8):
        _invalid("params.staged_passes must be an integer between 1 and 8")

    min_free_vram_mb = params.get("min_free_vram_mb", DEFAULT_MIN_FREE_VRAM_MB)
    if type(min_free_vram_mb) is not int or min_free_vram_mb < 0:
        _invalid("params.min_free_vram_mb must be a non-negative integer")

    device = params.get("device", "auto")
    if type(device) is not str or device not in DEVICES:
        _invalid("params.device must be auto, cuda or cpu")

    dry_run = params.get("dry_run_restore", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_restore must be a boolean")

    skip_check = params.get("skip_check", False)
    if type(skip_check) is not bool:
        _invalid("params.skip_check must be a boolean")

    request = {
        "source": source,
        "private": spec.get("private_mode", False),
        "output": output,
        "model": model,
        "sensitivity": sensitivity,
        "staged_mode": staged_mode,
        "staged_passes": staged_passes,
        "min_free_vram_mb": min_free_vram_mb,
        "device": device,
        "dry_run": dry_run,
        "skip_check": skip_check,
        "resume_job_dir": resume_job_dir,
        "clip_range": spec.get("clip_range"),
    }
    if apple:
        if output.suffix.lower() != ".mkv":
            _invalid("Apple MPS requires an FFV1 Matroska intermediate")
        if device != "auto" or staged_mode == "staged":
            _invalid("Apple MPS requires automatic device selection and a single pass")
        if dry_run:
            _invalid("dry-run restoration is unavailable on Apple MPS")
        request["allow_download"] = params.get("allow_download", True)
        if type(request["allow_download"]) is not bool:
            _invalid("params.allow_download must be a boolean")
        request.update(staged_mode="single", staged_passes=1)
    return request


def is_out_of_memory(error):
    torch = sys.modules.get("torch")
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


def detect_total_vram_mb():
    torch = sys.modules.get("torch")
    if torch is not None and torch.cuda.is_available():
        try:
            _, total_bytes = torch.cuda.mem_get_info()
            return total_bytes // (1024 * 1024)
        except Exception:
            return None
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=memory.total", "--format=csv,noheader,nounits"],
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            stdin=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=3,
        )
        first = out.strip().splitlines()[0].strip()
        return int(first)
    except Exception:
        return None


def resolve_execution_passes(staged_mode, staged_passes, width, height, total_vram_mb):
    """M0 §3.3 rule: staged forces multi-pass, single forces 1-pass, auto splits based on VRAM/resolution."""
    if staged_mode == "staged":
        return staged_passes
    if staged_mode == "single":
        return 1
    # auto mode: on unknown VRAM, be conservative and use staged passes.
    if total_vram_mb is None:
        return staged_passes
    if total_vram_mb < 15360:
        return staged_passes
    if (width * height > 1920 * 1080 or height > 1080 or width > 1920) and total_vram_mb < 20480:
        return staged_passes
    return 1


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


def configure_video_stream(sink, codec, width, height, rate):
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
    return video, context, time_base


def run_dry_restore(session, request, modules):
    av, cv2, numpy = modules
    output = request["output"]
    codec = CODECS[output.suffix.lower()]
    clip = request["clip_range"]
    start_seconds = clip["start_ms"] / 1000.0 if clip else 0.0
    end_seconds = clip["end_ms"] / 1000.0 if clip else math.inf
    diameter, sigma_color, sigma_space = DRY_RUN_FILTER_PARAMS[request["sensitivity"]]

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
        width, height = stream.codec_context.width, stream.codec_context.height
        if codec == "libx264":
            width, height = width - width % 2, height - height % 2

        total_vram_mb = detect_total_vram_mb()
        passes = resolve_execution_passes(
            request["staged_mode"], request["staged_passes"], width, height, total_vram_mb
        )
        est_frames = estimate_total(source, stream, rate, clip)
        session.progress(0, max(1, est_frames * passes), f"loading kiyo-ltx-v1.2 (passes={passes})")

        if clip:
            source.seek(clip["start_ms"] * 1000, backward=True)

        frames = []
        for decoded in source.decode(stream):
            moment = decoded.time if decoded.time is not None else start_seconds
            if moment < start_seconds:
                continue
            if moment >= end_seconds:
                break
            if session.cancelled.is_set():
                return False
            frames.append(numpy.ascontiguousarray(decoded.to_ndarray(format="rgb24")[:height, :width]))

        if not frames:
            _invalid("no frames fall inside the requested range")

        frame_count = len(frames)
        total_units = frame_count * passes
        completed = 0

        for pass_idx in range(1, passes + 1):
            for idx in range(frame_count):
                if session.cancelled.is_set():
                    return False
                frames[idx] = cv2.bilateralFilter(frames[idx], diameter, sigma_color, sigma_space)
                completed += 1
            session.progress(
                completed,
                total_units,
                f"restore pass {pass_idx}/{passes} (mode={request['staged_mode']})",
            )

        output.parent.mkdir(parents=True, exist_ok=True)
        with av.open(str(output), "w") as sink:
            video, context, time_base = configure_video_stream(sink, codec, width, height, rate)
            for idx, pixels in enumerate(frames):
                if session.cancelled.is_set():
                    return False
                frame = av.VideoFrame.from_ndarray(pixels, format="rgb24").reformat(format=context.pix_fmt)
                frame.pts, frame.time_base = idx, time_base
                for packet in video.encode(frame):
                    sink.mux(packet)
            if session.cancelled.is_set():
                return False
            for packet in video.encode(None):
                sink.mux(packet)
        session.progress(total_units, total_units, f"restore complete (passes={passes})")
    return True


def needs_nvdec_transcode(source_path, av):
    path = Path(source_path)
    if path.suffix.lower() == ".mkv":
        return True
    try:
        container = av.open(str(path))
    except (av.error.FFmpegError, OSError) as error:
        raise EngineFailure("INVALID_INPUT", "source media cannot be opened") from error
    with container:
        if not container.streams.video:
            _invalid("source media has no video stream")
        codec_name = (container.streams.video[0].codec_context.name or "").lower()
    return codec_name not in NVDEC_SAFE_CODECS


def _prepare_nvdec_input(session, source_path, destination, clip_range, av):
    start_seconds = clip_range["start_ms"] / 1000.0 if clip_range is not None else 0.0
    end_seconds = clip_range["end_ms"] / 1000.0 if clip_range is not None else math.inf
    try:
        source = av.open(str(source_path))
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
        width = stream.codec_context.width - stream.codec_context.width % 2
        height = stream.codec_context.height - stream.codec_context.height % 2
        if clip_range is not None:
            source.seek(clip_range["start_ms"] * 1000, backward=True)

        with av.open(str(destination), "w") as sink:
            video = sink.add_stream("libx264", rate=rate)
            context = video.codec_context
            context.width, context.height = width, height
            context.pix_fmt = "yuv420p"
            context.options = {"crf": "12", "preset": "fast"}
            time_base = Fraction(rate.denominator, rate.numerator)
            context.time_base = time_base

            done = 0
            for decoded in source.decode(stream):
                moment = decoded.time if decoded.time is not None else start_seconds
                if moment < start_seconds:
                    continue
                if moment >= end_seconds:
                    break
                if session.cancelled.is_set():
                    return False
                pixels = decoded.to_ndarray(format="rgb24")[:height, :width]
                frame = av.VideoFrame.from_ndarray(pixels, format="rgb24").reformat(format="yuv420p")
                frame.pts, frame.time_base = done, time_base
                for packet in video.encode(frame):
                    sink.mux(packet)
                done += 1
            if session.cancelled.is_set():
                return False
            if done == 0:
                _invalid("no frames fall inside the requested range")
            for packet in video.encode(None):
                sink.mux(packet)
    return True


def _trim_for_cli(session, source_path, destination, clip_range, av):
    return _prepare_nvdec_input(session, source_path, destination, clip_range, av)


def _transcode_result(session, restored_path, output_path, av):
    codec = CODECS[output_path.suffix.lower()]
    try:
        source = av.open(str(restored_path))
    except (av.error.FFmpegError, OSError) as error:
        raise EngineFailure("ENGINE_CRASH", "kukkiri LTX output cannot be opened") from error

    with source:
        if not source.streams.video:
            raise EngineFailure("ENGINE_CRASH", "kukkiri LTX output has no video stream")
        stream = source.streams.video[0]
        stream.codec_context.thread_type = "AUTO"
        rate = stream.average_rate or stream.guessed_rate or Fraction(24, 1)
        total = estimate_total(source, stream, rate, None)
        width, height = stream.codec_context.width, stream.codec_context.height
        if codec == "libx264":
            width, height = width - width % 2, height - height % 2

        output_path.parent.mkdir(parents=True, exist_ok=True)
        with av.open(str(output_path), "w") as sink:
            video, context, time_base = configure_video_stream(sink, codec, width, height, rate)
            done = 0
            for decoded in source.decode(stream):
                if session.cancelled.is_set():
                    return False
                pixels = decoded.to_ndarray(format="rgb24")[:height, :width]
                frame = av.VideoFrame.from_ndarray(pixels, format="rgb24").reformat(format=context.pix_fmt)
                frame.pts, frame.time_base = done, time_base
                for packet in video.encode(frame):
                    sink.mux(packet)
                done += 1
                if done == 1 or done % max(1, total // 10) == 0:
                    session.progress(90 + min(9, done * 10 // max(total, 1)), 100, "encoding")
            if session.cancelled.is_set():
                return False
            if done == 0:
                raise EngineFailure("ENGINE_CRASH", "kukkiri LTX produced zero frames")
            for packet in video.encode(None):
                sink.mux(packet)
        session.progress(100, 100, "restore complete")
    return True


def _kill_process_tree(proc):
    if proc.poll() is not None:
        return
    if sys.platform == "win32":
        subprocess.run(
            ["taskkill", "/T", "/F", "/PID", str(proc.pid)],
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
    else:
        proc.terminate()
    try:
        proc.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=2.0)


def _run_apple_ltx(session, request, modules):
    from functools import partial

    # Apply the CLI's memory requirement before staging or downloading the model.
    try:
        memory = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE")
    except (AttributeError, OSError, ValueError):
        memory = 0
    if memory < MAC_LTX_MIN_GIB * 2**30:
        raise EngineFailure("UNSUPPORTED", f"Kiyo LTX requires at least {MAC_LTX_MIN_GIB} GiB of unified memory")

    # Both engines pin the same Kukkiri CLI. Share its MPS preflight, verified
    # staging, private workspace, FFV1 clip timing and cancellation handling.
    path = Path(__file__).resolve().parents[1] / "mosaic-kukkiri-kiyo-v4" / "entrypoint.py"
    if not path.is_file():
        raise EngineFailure("UNSUPPORTED", "Missing Kukkiri adapter. Reinstall the app.")
    spec = importlib.util.spec_from_file_location("kiyo_v4", path)
    kiyo = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(kiyo)
    prepare = partial(kiyo._prepare_apple_weights, manifest=Path(__file__).with_name("macos-arm64") / "weights.json",
                      weight_map=_APPLE_WEIGHTS)
    try:
        return kiyo.run_kukkiri_cli(session, request, modules, prepare_weights=prepare)
    except kiyo.EngineFailure as error:
        raise EngineFailure(error.code, str(error)) from error


def run_kukkiri_ltx_cli(session, request, modules):
    if os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps":
        return _run_apple_ltx(session, request, modules)
    av, _, _ = modules
    if importlib.util.find_spec("kukkiri") is None:
        raise EngineFailure("MODEL_MISSING", "kukkiri package is not installed in the Engine environment")
    if request["device"] == "cuda":
        try:
            import torch
        except ImportError as error:
            raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error
        if not torch.cuda.is_available():
            raise EngineFailure("UNSUPPORTED", "CUDA was requested but is not available")
        free_bytes, _ = torch.cuda.mem_get_info()
        free_mb = free_bytes // (1024 * 1024)
        if request["min_free_vram_mb"] > 0 and free_mb < request["min_free_vram_mb"]:
            torch.cuda.empty_cache()
            raise EngineFailure(
                "OOM",
                f"available VRAM ({free_mb} MiB) is below LTX-2.5 guard ({request['min_free_vram_mb']} MiB)",
            )

    output = request["output"]
    output.parent.mkdir(parents=True, exist_ok=True)
    session.progress(0, 100, f"preparing kiyo-ltx-v1.2 (mode={request['staged_mode']})")

    job_dir = request.get("resume_job_dir")
    if job_dir is None:
        tmp_dir = output.parent / ".kukkiri-ltx-job"
        tmp_dir.mkdir()
        tmp_out = tmp_dir / "restored.mp4"
    else:
        tmp_dir = job_dir.parent
        if job_dir.name != "restored.mp4.kukkiri-job":
            _invalid("invalid checkpoint output name")
        tmp_out = tmp_dir / "restored.mp4"

    completed = False
    try:
        cli_input = request["source"]
        if job_dir is not None:
            identity = json.loads((job_dir / "job.json").read_text(encoding="utf-8"))["identity"]
            cli_input = Path(identity["source"])
            if not cli_input.is_absolute() or not cli_input.is_file():
                _invalid("missing checkpoint input")
            if tmp_out.exists():
                if (not request["private"] or not tmp_out.is_file() or tmp_out.is_symlink()
                        or tmp_out.samefile(cli_input) or tmp_out.samefile(request["source"])):
                    _invalid("unsafe checkpoint output")
                tmp_out.unlink()
        if job_dir is None and (request["clip_range"] is not None or needs_nvdec_transcode(cli_input, av)):
            prepared = tmp_dir / "nvdec_input.mp4"
            if not _prepare_nvdec_input(session, request["source"], prepared, request["clip_range"], av):
                return False
            cli_input = prepared

        command = [
            sys.executable,
            "-u",
            "-m",
            "kukkiri",
            "restore",
            str(cli_input),
            "-o",
            str(tmp_out),
            "--model",
            request["model"],
            "--sensitivity",
            "normal" if request["sensitivity"] == "medium" else request["sensitivity"],
        ]
        if request["skip_check"]:
            command.append("--skip-check")

        with av.open(str(cli_input)) as container:
            stream = container.streams.video[0]
            frames = estimate_total(container, stream, stream.average_rate or Fraction(24, 1), None)

        tail = collections.deque(maxlen=64)
        proc = subprocess.Popen(
            command,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            bufsize=0,
            env={**os.environ, "PYTHONUNBUFFERED": "1", "HF_HUB_DISABLE_PROGRESS_BARS": "0"},
        )

        def _drain():
            assert proc.stdout is not None
            cli_progress.drain_cli_progress(
                proc.stdout, session, frames, tail, private_mode=request["private"],
            )

        reader = threading.Thread(target=_drain, daemon=True)
        reader.start()

        last_heartbeat = time.monotonic()
        try:
            while proc.poll() is None:
                if session.cancelled.is_set():
                    _kill_process_tree(proc)
                    reader.join(timeout=1.0)
                    return False
                now = time.monotonic()
                if now - last_heartbeat >= HEARTBEAT_INTERVAL_SECONDS:
                    session.emit("heartbeat")
                    last_heartbeat = now
                time.sleep(0.05)
        finally:
            if proc.poll() is None:
                _kill_process_tree(proc)
            reader.join(timeout=2.0)

        if session.cancelled.is_set():
            return False

        if proc.returncode != 0:
            combined = "\n".join(tail).lower()
            if any(marker in combined for marker in OOM_MARKERS):
                raise EngineFailure("OOM", "out of memory during kukkiri LTX-2.5 restore")
            if any(marker in combined for marker in MODEL_MISSING_MARKERS):
                raise EngineFailure("MODEL_MISSING", "kukkiri LTX-2.5 weights could not be loaded")
            raise EngineFailure("ENGINE_CRASH", f"kukkiri CLI exited with code {proc.returncode}")

        if not tmp_out.is_file():
            combined = "\n".join(tail).lower()
            if "skipped:" in combined or "--skip-check" in combined:
                raise EngineFailure(
                    "INVALID_INPUT",
                    "kukkiri skipped video (detected as already uncensored/restored); enable Skip pre-check to force restore",
                )
            raise EngineFailure("ENGINE_CRASH", "kukkiri CLI produced no output video")

        completed = _transcode_result(session, tmp_out, output, av)
        return completed
    finally:
        if job_dir is None:
            checkpoint = tmp_dir / "restored.mp4.kukkiri-job"
            if (completed and not request["private"]) or (not checkpoint.exists() and not tmp_out.exists()):
                shutil.rmtree(tmp_dir, ignore_errors=not completed)


def run(session, request):
    modules = load_modules()
    finished = False
    try:
        if request["dry_run"]:
            finished = run_dry_restore(session, request, modules)
        else:
            finished = run_kukkiri_ltx_cli(session, request, modules)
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
            session.error("OOM", "out of memory during LTX-2.5 mosaic restoration")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
