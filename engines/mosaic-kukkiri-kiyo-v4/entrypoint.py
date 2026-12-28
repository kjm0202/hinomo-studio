"""mosaic-kukkiri-kiyo-v4 Engine: BasicVSR++ / kukkiri kiyo-v4 mosaic restoration (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)
import hinomo_device  # noqa: E402

import collections  # noqa: E402
import importlib.util  # noqa: E402
import math  # noqa: E402
import re  # noqa: E402
import subprocess  # noqa: E402
import tempfile  # noqa: E402
import threading  # noqa: E402
import time  # noqa: E402
from fractions import Fraction  # noqa: E402

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
NVDEC_SAFE_CODECS = frozenset({"h264", "hevc", "av1", "vp9"})
MODELS = ("kiyo-v4",)
SENSITIVITIES = ("low", "medium", "high")
DEVICES = hinomo_device.DEVICES
DEFAULT_MODEL = "kiyo-v4"
DEFAULT_SENSITIVITY = "high"
PROGRESS_INTERVAL_SECONDS = 0.25
HEARTBEAT_INTERVAL_SECONDS = 2.0
PROGRESS_MESSAGE = "restore frames"
DRY_RUN_FILTER_PARAMS = {
    "low": (5, 25.0, 25.0),
    "medium": (7, 50.0, 50.0),
    "high": (9, 75.0, 75.0),
}
OOM_MARKERS = hinomo_device.GPU_OOM_MARKERS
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
    source = Path(spec["source_media"])
    output = Path(spec["output_path"])
    if not source.is_file():
        _invalid("source media does not exist")
    if output.suffix.lower() not in CODECS:
        _invalid("output extension must be .mkv or .mp4")
    if output.exists():
        _invalid("output path already exists")

    model = params.get("model", DEFAULT_MODEL)
    if type(model) is not str or model not in MODELS:
        _invalid("params.model must be 'kiyo-v4'")

    sensitivity = params.get("sensitivity", DEFAULT_SENSITIVITY)
    if type(sensitivity) is not str or sensitivity not in SENSITIVITIES:
        _invalid("params.sensitivity must be low, medium or high")

    device = params.get("device", "auto")
    if type(device) is not str or device not in DEVICES:
        _invalid("params.device must be auto, cuda, rocm or cpu")

    dry_run = params.get("dry_run_restore", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_restore must be a boolean")

    skip_check = params.get("skip_check", False)
    if type(skip_check) is not bool:
        _invalid("params.skip_check must be a boolean")

    return {
        "source": source,
        "output": output,
        "model": model,
        "sensitivity": sensitivity,
        "device": device,
        "dry_run": dry_run,
        "skip_check": skip_check,
        "clip_range": spec.get("clip_range"),
    }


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
        total = estimate_total(source, stream, rate, clip)
        session.progress(0, total, "loading model")

        width, height = stream.codec_context.width, stream.codec_context.height
        if codec == "libx264":
            width, height = width - width % 2, height - height % 2
        if clip:
            source.seek(clip["start_ms"] * 1000, backward=True)

        output.parent.mkdir(parents=True, exist_ok=True)
        with av.open(str(output), "w") as sink:
            video, context, time_base = configure_video_stream(sink, codec, width, height, rate)
            done, last_report = 0, 0.0
            for decoded in source.decode(stream):
                moment = decoded.time if decoded.time is not None else start_seconds
                if moment < start_seconds:
                    continue
                if moment >= end_seconds:
                    break
                if session.cancelled.is_set():
                    return False
                pixels = decoded.to_ndarray(format="rgb24")[:height, :width]
                restored = cv2.bilateralFilter(
                    numpy.ascontiguousarray(pixels), diameter, sigma_color, sigma_space
                )
                frame = av.VideoFrame.from_ndarray(restored, format="rgb24").reformat(format=context.pix_fmt)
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
        raise EngineFailure("ENGINE_CRASH", "kukkiri output cannot be opened") from error

    with source:
        if not source.streams.video:
            raise EngineFailure("ENGINE_CRASH", "kukkiri output has no video stream")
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
            done, last_report = 0, 0.0
            for decoded in source.decode(stream):
                if session.cancelled.is_set():
                    return False
                pixels = decoded.to_ndarray(format="rgb24")[:height, :width]
                frame = av.VideoFrame.from_ndarray(pixels, format="rgb24").reformat(format=context.pix_fmt)
                frame.pts, frame.time_base = done, time_base
                for packet in video.encode(frame):
                    sink.mux(packet)
                done += 1
                now = time.monotonic()
                if done == 1 or now - last_report >= PROGRESS_INTERVAL_SECONDS:
                    session.progress(90 + min(9, done * 10 // max(total, 1)), 100, "encoding")
                    last_report = now
            if session.cancelled.is_set():
                return False
            if done == 0:
                raise EngineFailure("ENGINE_CRASH", "kukkiri produced zero frames")
            for packet in video.encode(None):
                sink.mux(packet)
        session.progress(100, 100, PROGRESS_MESSAGE)
    return True


def _cli_progress(line, frames, previous):
    percent = re.search(r"(\d{1,3}(?:\.\d+)?)\s*%", line)
    fraction = re.search(r"(\d{1,12})\s*/\s*(\d{1,12})", line)
    frame = re.search(r"\bframes?\s*[=:]?\s*(\d{1,12})", line, re.I)
    stage = re.search(r"\b(loading|detecting|restoring|processing|encoding|pass)\b", line, re.I)
    if percent:
        value = int(float(percent[1]) * 0.9)
    elif fraction and int(fraction[2]):
        value = 90 * int(fraction[1]) // int(fraction[2])
    elif frame and frames:
        value = 90 * int(frame[1]) // frames
    elif stage:
        value = previous[0]
    else:
        return previous
    label = stage[1].lower() if stage else previous[1]
    return max(previous[0], min(90, value)), label


def run_kukkiri_cli(session, request, modules):
    av, _, _ = modules
    if importlib.util.find_spec("kukkiri") is None:
        if request["device"] == "rocm":
            raise EngineFailure("UNSUPPORTED", "kukkiri requires NVIDIA NVDEC/TensorRT and is unavailable on ROCm")
        raise EngineFailure("MODEL_MISSING", "kukkiri package is not installed in the Engine environment")
    if request["device"] in ("cuda", "rocm"):
        try:
            import torch
        except ImportError as error:
            raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error
        if not torch.cuda.is_available():
            raise EngineFailure("UNSUPPORTED", "CUDA/ROCm was requested but is not available")
        if hinomo_device.is_rocm(torch) and importlib.util.find_spec("PyNvVideoCodec") is None:
            raise EngineFailure("UNSUPPORTED", "kukkiri requires NVIDIA NVDEC/TensorRT and is unavailable on ROCm")

    output = request["output"]
    output.parent.mkdir(parents=True, exist_ok=True)
    session.progress(0, 100, "preparing kukkiri")

    with tempfile.TemporaryDirectory(prefix=".kukkiri-", dir=str(output.parent)) as tmp_name:
        tmp_dir = Path(tmp_name)
        cli_input = request["source"]
        if request["clip_range"] is not None or needs_nvdec_transcode(request["source"], av):
            prepared = tmp_dir / "nvdec_input.mp4"
            if not _prepare_nvdec_input(session, request["source"], prepared, request["clip_range"], av):
                return False
            cli_input = prepared

        tmp_out = tmp_dir / "restored.mp4"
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
            request["sensitivity"],
        ]
        if request["skip_check"]:
            command.append("--skip-check")

        with av.open(str(cli_input)) as container:
            stream = container.streams.video[0]
            frames = estimate_total(container, stream, stream.average_rate or Fraction(24, 1), None)

        tail = collections.deque(maxlen=64)
        proc = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
        )

        def _drain():
            assert proc.stdout is not None
            previous = (0, "restoring")
            for line in proc.stdout:
                tail.append(line.strip())
                sys.stderr.write(line)
                sys.stderr.flush()
                current = _cli_progress(line, frames, previous)
                if current != previous and not session.cancelled.is_set():
                    session.progress(current[0], 100, f"kukkiri {current[1]}")
                    previous = current

        reader = threading.Thread(target=_drain, daemon=True)
        reader.start()

        last_heartbeat = time.monotonic()
        try:
            while proc.poll() is None:
                if session.cancelled.is_set():
                    proc.terminate()
                    try:
                        proc.wait(timeout=2.0)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=2.0)
                    reader.join(timeout=1.0)
                    return False
                now = time.monotonic()
                if now - last_heartbeat >= HEARTBEAT_INTERVAL_SECONDS:
                    session.emit("heartbeat")
                    last_heartbeat = now
                time.sleep(0.05)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=2.0)
            reader.join(timeout=2.0)

        if session.cancelled.is_set():
            return False

        if proc.returncode != 0:
            combined = "\n".join(tail).lower()
            if any(marker in combined for marker in OOM_MARKERS):
                raise EngineFailure("OOM", "out of memory during kukkiri restore")
            if any(marker in combined for marker in MODEL_MISSING_MARKERS):
                raise EngineFailure("MODEL_MISSING", "kukkiri model weights could not be loaded")
            raise EngineFailure("ENGINE_CRASH", f"kukkiri CLI exited with code {proc.returncode}")

        if not tmp_out.is_file():
            combined = "\n".join(tail).lower()
            if "skipped:" in combined or "--skip-check" in combined:
                raise EngineFailure(
                    "INVALID_INPUT",
                    "kukkiri skipped video (detected as already uncensored/restored); enable Skip pre-check to force restore",
                )
            raise EngineFailure("ENGINE_CRASH", "kukkiri CLI produced no output video")

        return _transcode_result(session, tmp_out, output, av)


def run(session, request):
    modules = load_modules()
    finished = False
    try:
        if request["dry_run"]:
            finished = run_dry_restore(session, request, modules)
        else:
            finished = run_kukkiri_cli(session, request, modules)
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
            session.error("OOM", "out of memory during mosaic restoration")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
