"""mosaic-kukkiri-kiyo-v4 Engine: BasicVSR++ / kukkiri kiyo-v4 mosaic restoration (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)

import collections  # noqa: E402
import cli_progress  # noqa: E402
import importlib.util  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import subprocess  # noqa: E402
import tempfile  # noqa: E402
import threading  # noqa: E402
import time  # noqa: E402
from array import array  # noqa: E402
from fractions import Fraction  # noqa: E402

CODECS = {".mkv": "ffv1", ".mp4": "libx264"}
NVDEC_SAFE_CODECS = frozenset({"h264", "hevc", "av1", "vp9"})
MODELS = ("kiyo-v4",)
SENSITIVITIES = ("low", "medium", "high")
DEVICES = ("auto", "cuda", "cpu")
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
        "device": device,
        "dry_run": dry_run,
        "skip_check": skip_check,
        "clip_range": spec.get("clip_range"),
    }
    if os.environ.get("HINOMO_COMPUTE_BACKEND") == "apple_mps":
        request["allow_download"] = params.get("allow_download", True)
        if type(request["allow_download"]) is not bool:
            _invalid("params.allow_download must be a boolean")
    return request


def is_out_of_memory(error):
    torch = sys.modules.get("torch")
    oom_type = getattr(getattr(torch, "cuda", None), "OutOfMemoryError", None)
    return (isinstance(error, MemoryError) or (oom_type is not None and isinstance(error, oom_type))
            or "mps backend out of memory" in str(error).lower())


def load_modules(dry_run=True):
    try:
        import av
        if not dry_run:
            return av, None, None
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


def _prepare_input(session, source_path, destination, clip_range, av, codec, clip_edges_ms=None):
    start_seconds = Fraction(clip_range["start_ms"], 1000) if clip_range is not None else 0
    end_seconds = Fraction(clip_range["end_ms"], 1000) if clip_range is not None else math.inf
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
        width, height = stream.codec_context.width, stream.codec_context.height
        if codec == "libx264":
            width, height = width - width % 2, height - height % 2
        origin = (stream.start_time or 0) * stream.time_base
        if clip_range is not None:
            source.seek(int((origin + start_seconds) * 1_000_000), backward=True)

        with av.open(str(destination), "w") as sink:
            video, context, time_base = configure_video_stream(sink, codec, width, height, rate)
            if codec == "libx264":
                context.options = {"crf": "12", "preset": "fast"}

            done, last_heartbeat = 0, time.monotonic()
            first = last_end = None
            for decoded in source.decode(stream):
                if session.cancelled.is_set():
                    return False
                if time.monotonic() - last_heartbeat >= HEARTBEAT_INTERVAL_SECONDS:
                    session.emit("heartbeat")
                    last_heartbeat = time.monotonic()
                moment = decoded.pts * decoded.time_base - origin if decoded.pts is not None else start_seconds
                if clip_edges_ms is not None and decoded.pts is None and last_end is not None:
                    moment = last_end
                if moment < start_seconds:
                    continue
                if moment >= end_seconds:
                    last_end = end_seconds
                    break
                if clip_edges_ms is not None:
                    # Keep the CLI input CFR: Kukkiri resamples uneven input by
                    # repeating or skipping frames. Save only the original edges.
                    if first is None:
                        first = moment
                    clip_edges_ms.append(round((moment - first) * 1000))
                    duration = getattr(decoded, "duration", 0)
                    last_end = min(end_seconds, moment + (duration * decoded.time_base if duration else 1 / rate))
                frame = decoded.reformat(width=width, height=height, format=context.pix_fmt)
                frame.pts, frame.time_base = done, time_base
                for packet in video.encode(frame):
                    sink.mux(packet)
                done += 1
            if session.cancelled.is_set():
                return False
            if done == 0:
                _invalid("no frames fall inside the requested range")
            if clip_edges_ms is not None:
                clip_edges_ms.append(round((last_end - first) * 1000))
            for packet in video.encode(None):
                sink.mux(packet)
    return True


def _prepare_nvdec_input(session, source_path, destination, clip_range, av):
    return _prepare_input(session, source_path, destination, clip_range, av, "libx264")


def _trim_for_cli(session, source_path, destination, clip_range, av):
    return _prepare_nvdec_input(session, source_path, destination, clip_range, av)


def _transcode_result(session, restored_path, output_path, av, clip_edges_ms=None):
    from seedvr2_runner import VideoWriter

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
            video, context, _ = configure_video_stream(sink, codec, width, height, rate)
            writer = VideoWriter(sink, video, rate, preserve_pts=clip_edges_ms is not None)
            done, last_report = 0, 0.0
            for decoded in source.decode(stream):
                if session.cancelled.is_set():
                    return False
                timing = (None, None)
                if clip_edges_ms is not None:
                    if done + 1 >= len(clip_edges_ms):
                        raise EngineFailure("ENGINE_CRASH", "kukkiri returned too many frames for the clip")
                    timing = (Fraction(clip_edges_ms[done], 1000), Fraction(clip_edges_ms[done + 1], 1000))
                frame = decoded.reformat(width=width, height=height, format=context.pix_fmt)
                writer.write(frame, timing)
                done += 1
                now = time.monotonic()
                if done == 1 or now - last_report >= PROGRESS_INTERVAL_SECONDS:
                    session.progress(90 + min(9, done * 10 // max(total, 1)), 100, "encoding")
                    last_report = now
            if session.cancelled.is_set():
                return False
            if done == 0:
                raise EngineFailure("ENGINE_CRASH", "kukkiri produced zero frames")
            if clip_edges_ms is not None and done + 1 != len(clip_edges_ms):
                raise EngineFailure("ENGINE_CRASH", "kukkiri returned too few frames for the clip")
            writer.finish()
        session.progress(100, 100, PROGRESS_MESSAGE)
    return True


def _check_mps():
    try:
        import torch
        if not torch.backends.mps.is_available() or torch.ones(1, device="mps").item() != 1:
            raise EngineFailure("UNSUPPORTED", "Apple MPS is unavailable")
    except (ImportError, RuntimeError) as error:
        if is_out_of_memory(error):
            raise EngineFailure("OOM", "out of memory on Apple MPS") from error
        raise EngineFailure("UNSUPPORTED", "Apple MPS check failed. Reinstall the engine.") from error


# kukkiri v0.19.9 uses v4 for the pre-check and detector-v2 for restoration.
# Both must be present even with --skip-check, or the CLI downloads them itself.
_APPLE_RELEASE = "https://huggingface.co/treehog/kukkiri/resolve/main/"
_APPLE_WEIGHTS = {
    "detector.json": "v4/kiyo-v4-detector.json",
    "detector.safetensors": "v4/kiyo-v4-detector.safetensors",
    "restorer.safetensors": "v4/kiyo-v4-restorer.safetensors",
    "detectors/detector-v2/detector.json": "detectors/detector-v2/kiyo-detector-v2-detector.json",
    "detectors/detector-v2/detector.safetensors": "detectors/detector-v2/kiyo-detector-v2-detector.safetensors",
}


def _apple_hashes(manifest=None, weight_map=_APPLE_WEIGHTS):
    import json
    import re

    try:
        if manifest is None:
            manifest = Path(__file__).with_name("macos-arm64") / "weights.json"
        hashes = json.loads(manifest.read_text(encoding="utf-8"))
        if (isinstance(hashes, dict) and hashes.keys() == weight_map.keys()
                and all(isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value) for value in hashes.values())):
            return hashes
    except (OSError, ValueError):
        pass
    raise EngineFailure("UNSUPPORTED", "Missing or invalid Kukkiri weight manifest. Reinstall the app.")


def _stage_apple_weight(source, destination, digest, session):
    import hashlib
    from contextlib import nullcontext

    destination.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.link(source, destination)
        copy = nullcontext()
    except OSError:
        # The workspace may live on a different volume from the model store.
        copy = destination.open("xb")
    # The LTX transformer alone is over 13 GB. Allow cancellation while
    # verifying or copying it, including on slower external drives.
    sha = hashlib.sha256()
    last_heartbeat = time.monotonic()
    with copy as writer, (source if writer else destination).open("rb") as handle:
        while chunk := handle.read(1024 * 1024):
            if session.cancelled.is_set():
                return
            if time.monotonic() - last_heartbeat >= HEARTBEAT_INTERVAL_SECONDS:
                session.emit("heartbeat")
                last_heartbeat = time.monotonic()
            sha.update(chunk)
            if writer:
                writer.write(chunk)
    if sha.hexdigest() != digest:
        raise EngineFailure("MODEL_MISSING", f"SHA-256 mismatch for Kukkiri {source.name}")


def _prepare_apple_weights(session, request, tmp_dir, *, manifest=None, weight_map=_APPLE_WEIGHTS):
    import seedvr2_runner as sdk

    hashes = _apple_hashes(manifest, weight_map)
    model = request["model"]
    root = Path(os.environ.get("KUKKIRI_WEIGHTS", ""))
    # Match the installer's exceptions for macOS system directory aliases.
    if sys.platform == "darwin" and root.is_absolute() and len(root.parts) > 1:
        alias = Path("/", root.parts[1])
        if alias.name in ("var", "tmp") and alias.is_symlink() and alias.readlink() == Path("private", alias.name):
            root = Path("/private", *root.parts[1:])
    online = (request["allow_download"] and not request["private"]
              and os.getenv("HINOMO_OFFLINE") != "1" and os.getenv("HF_HUB_OFFLINE") != "1")
    # Only expose verified release files. Existing .pth, .sha256, .part and
    # custom detectors stay untouched. The CLI derives its own temporary cache.
    staged = tmp_dir / model
    missing = []
    try:
        for name, digest in hashes.items():
            if session.cancelled.is_set():
                return None
            path = sdk.checked_path(root / name)
            if not path.exists():
                missing.append(name)
                continue
            if not path.is_file():
                raise EngineFailure("MODEL_MISSING", f"Invalid {model} weight: {name}")
            _stage_apple_weight(path, staged / name, digest, session)
        if session.cancelled.is_set():
            return None
        if missing and not online:
            raise EngineFailure("MODEL_MISSING", f"Missing {model} weight: {missing[0]}")
        for name in missing:
            if session.cancelled.is_set():
                return None
            path = sdk.checked_path(root / name)
            session.progress(0, 100, f"downloading {name}")
            sdk.download_weight(path, _APPLE_RELEASE + weight_map[name], hashes[name], session)
            if session.cancelled.is_set():
                return None
            _stage_apple_weight(path, staged / name, hashes[name], session)
    except sdk.EngineFailure as error:
        raise EngineFailure(error.code, str(error)) from error
    except OSError as error:
        raise EngineFailure("MODEL_MISSING", f"{model} weight preparation failed: {type(error).__name__}") from error
    return None if session.cancelled.is_set() else staged


def run_kukkiri_cli(session, request, modules, *, prepare_weights=None):
    av, _, _ = modules
    if importlib.util.find_spec("kukkiri") is None:
        raise EngineFailure("MODEL_MISSING", "kukkiri package is not installed in the Engine environment")
    apple = os.environ.get("HINOMO_COMPUTE_BACKEND") == "apple_mps"
    if apple:
        if request["device"] != "auto":
            _invalid("the Mac engine uses Apple MPS")
        _check_mps()
    elif request["device"] == "cuda":
        try:
            import torch
        except ImportError as error:
            raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error
        if not torch.cuda.is_available():
            raise EngineFailure("UNSUPPORTED", "CUDA was requested but is not available")

    output = request["output"]
    output.parent.mkdir(parents=True, exist_ok=True)
    session.progress(0, 100, "preparing kukkiri")

    with tempfile.TemporaryDirectory(prefix=".kukkiri-", dir=str(output.parent)) as tmp_name:
        tmp_dir = Path(tmp_name)
        if apple:
            prepare = prepare_weights or _prepare_apple_weights
            weights = prepare(session, request, tmp_dir)
            if weights is None or session.cancelled.is_set():
                return False
        cli_input = request["source"]
        clip_edges_ms = None
        if apple and request["clip_range"] is not None:
            prepared = tmp_dir / "clip.mkv"
            if output.suffix.lower() == ".mkv":
                clip_edges_ms = array("q")
            if not _prepare_input(session, cli_input, prepared, request["clip_range"], av, "ffv1", clip_edges_ms):
                return False
            cli_input = prepared
        elif not apple and (request["clip_range"] is not None or needs_nvdec_transcode(cli_input, av)):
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
            "normal" if request["sensitivity"] == "medium" else request["sensitivity"],
        ]
        env = {**os.environ, "PYTHONUNBUFFERED": "1", "HF_HUB_DISABLE_PROGRESS_BARS": "0"}
        if apple:
            env.update(KUKKIRI_DEVICE="mps", KUKKIRI_WEIGHTS=str(weights), KUKKIRI_DETECTOR="v2",
                       HF_HUB_OFFLINE="1")
            command.extend(["--weights", env["KUKKIRI_WEIGHTS"]])
        if apple or request["private"]:
            env.update(KUKKIRI_LOG_DIR=str(tmp_dir / "logs"), KUKKIRI_TEMP=tmp_name,
                       TMPDIR=tmp_name, TMP=tmp_name, TEMP=tmp_name)
        if apple:
            env.update(XDG_CACHE_HOME=str(tmp_dir / "cache"), MPLCONFIGDIR=str(tmp_dir / "mpl"))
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
            bufsize=0,
            env=env,
        )

        def _drain():
            assert proc.stdout is not None
            cli_progress.drain_cli_progress(
                proc.stdout, session, frames, tail, private_mode=request["private"], log=sys.stderr,
            )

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

        combined = "\n".join(tail).lower()
        if proc.returncode == 2 and "skipped:" in combined:
            _invalid("kukkiri skipped this video. Enable Skip pre-check to force restore")
        if proc.returncode != 0:
            if any(marker in combined for marker in OOM_MARKERS):
                raise EngineFailure("OOM", "out of memory during kukkiri restore")
            if apple and ("videotoolbox" in combined or "ffmpeg encoder ended" in combined):
                raise EngineFailure("ENGINE_CRASH", "kukkiri's VideoToolbox encoder failed")
            if any(marker in combined for marker in MODEL_MISSING_MARKERS):
                raise EngineFailure("MODEL_MISSING", "kukkiri model weights could not be loaded")
            raise EngineFailure("ENGINE_CRASH", f"kukkiri CLI exited with code {proc.returncode}")

        if not tmp_out.is_file():
            if "skipped:" in combined or "--skip-check" in combined:
                raise EngineFailure(
                    "INVALID_INPUT",
                    "kukkiri skipped video (detected as already uncensored/restored); enable Skip pre-check to force restore",
                )
            raise EngineFailure("ENGINE_CRASH", "kukkiri CLI produced no output video")

        return _transcode_result(session, tmp_out, output, av, clip_edges_ms)


def run(session, request):
    modules = load_modules(request["dry_run"])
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
