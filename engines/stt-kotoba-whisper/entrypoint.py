"""Kotoba-Whisper speech recognition producing SubtitleTrack JSON (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)

import json  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import tempfile  # noqa: E402

DEVICES = ("auto", "cuda", "cpu")
COMPUTE_TYPES = ("float16", "int8", "int8_float16", "float32", "default")
DEFAULT_MODEL_ID = "kotoba-tech/kotoba-whisper-v2.0-faster"
APPLE_MODEL_ID = "kotoba-tech/kotoba-whisper-v2.0"
DEFAULT_LANGUAGE = "ja"
DEFAULT_DEVICE = "cuda"
DEFAULT_COMPUTE_TYPE = "float16"
TARGET_SAMPLE_RATE = 16000
DRY_RUN_LINES_JA = (
    "本日は良い天気ですね。",
    "星の名前を覚えていますか。",
    "次の駅で降りる予定です。",
    "また明日お会いしましょう。",
)
OOM_MARKERS = (
    "out of memory",
    "outofmemoryerror",
    "memoryerror",
    "cublas_status_alloc_failed",
    "cudnn_status_alloc_failed",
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
    if output.suffix.lower() != ".json":
        _invalid("output extension must be .json")
    if output.exists():
        _invalid("output path already exists")

    apple = os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps"
    device = params.get("device", "mps" if apple else DEFAULT_DEVICE)
    if apple and device != "mps":
        _invalid("Kotoba-Whisper on Apple Silicon requires MPS")
    if not apple and device not in DEVICES:
        _invalid("params.device must be auto, cuda or cpu")

    compute_type = params.get("compute_type", DEFAULT_COMPUTE_TYPE)
    if compute_type not in COMPUTE_TYPES:
        _invalid("params.compute_type is invalid")

    language = params.get("language", DEFAULT_LANGUAGE)
    if not isinstance(language, str) or not language.strip():
        _invalid("params.language must be a non-empty string")
    language = language.strip()

    model_id = params.get("model_id", APPLE_MODEL_ID if apple else DEFAULT_MODEL_ID)
    if not isinstance(model_id, str) or not model_id.strip():
        _invalid("params.model_id must be a non-empty string")
    model_id = model_id.strip()
    if apple and (model_id != APPLE_MODEL_ID or compute_type != "float16" or language != "ja"):
        _invalid("The Apple Silicon adapter supports Japanese Kotoba-Whisper v2.0 in FP16")

    dry_run = params.get("dry_run_stt", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_stt must be a boolean")

    dry_run_delay_ms = params.get("dry_run_delay_ms", 0)
    if type(dry_run_delay_ms) is not int or dry_run_delay_ms < 0 or dry_run_delay_ms > 5000:
        _invalid("params.dry_run_delay_ms must be an integer between 0 and 5000")

    return {
        "source": source,
        "output": output,
        "device": device,
        "compute_type": compute_type,
        "language": language,
        "model_id": model_id,
        "dry_run": dry_run,
        "dry_run_delay_ms": dry_run_delay_ms,
        "clip_range": spec.get("clip_range"),
        "private_mode": spec.get("private_mode", False),
    }


def is_out_of_memory(error):
    if isinstance(error, MemoryError):
        return True
    torch = sys.modules.get("torch")
    oom_type = getattr(getattr(torch, "cuda", None), "OutOfMemoryError", None)
    if oom_type is not None and isinstance(error, oom_type):
        return True
    message = str(error).lower()
    return any(marker in message for marker in OOM_MARKERS)


def load_av_numpy():
    try:
        import av
        import numpy
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"required Python package is missing: {error.name}") from error
    return av, numpy


def probe_duration_ms(av, source, clip_range):
    if clip_range is not None:
        return max(1, clip_range["end_ms"] - clip_range["start_ms"])
    try:
        container = av.open(str(source))
    except (av.error.FFmpegError, OSError) as error:
        raise EngineFailure("INVALID_INPUT", "source media cannot be opened") from error
    with container:
        if not container.streams.audio and not container.streams.video:
            _invalid("source media has no audio or video stream")
        duration_s = None
        if container.duration:
            duration_s = float(container.duration) / 1_000_000.0
        else:
            stream = container.streams.audio[0] if container.streams.audio else container.streams.video[0]
            if stream.duration and stream.time_base:
                duration_s = float(stream.duration * stream.time_base)
        if duration_s is None or not math.isfinite(duration_s) or duration_s <= 0.0:
            _invalid("source media duration is unknown")
        return max(1, int(round(duration_s * 1000.0)))


def build_synthetic_cues(duration_ms, language):
    cue_count = 2 if duration_ms < 2500 else (3 if duration_ms < 5000 else 4)
    cue_count = min(cue_count, max(1, duration_ms))
    step = duration_ms // cue_count
    cues = []
    for index in range(cue_count):
        start_ms = index * step
        end_ms = duration_ms if index == cue_count - 1 else (index + 1) * step
        if end_ms <= start_ms:
            continue
        text = (
            DRY_RUN_LINES_JA[index % len(DRY_RUN_LINES_JA)]
            if language.lower().startswith("ja")
            else f"Synthetic subtitle line {index + 1}."
        )
        cues.append({"start_ms": start_ms, "end_ms": end_ms, "text": text})
    return cues


def extract_mono_audio(av, numpy, source, clip_range):
    if clip_range and os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps":
        from apple_mps import extract_audio_clip
        return extract_audio_clip(av, numpy, source, clip_range, TARGET_SAMPLE_RATE, EngineFailure)

    start_s = clip_range["start_ms"] / 1000.0 if clip_range else 0.0
    end_s = clip_range["end_ms"] / 1000.0 if clip_range else math.inf
    try:
        container = av.open(str(source))
    except (av.error.FFmpegError, OSError) as error:
        raise EngineFailure("INVALID_INPUT", "source media cannot be opened") from error
    with container:
        if not container.streams.audio:
            _invalid("source media has no audio stream")
        stream = container.streams.audio[0]
        if clip_range:
            container.seek(clip_range["start_ms"] * 1000, backward=True)
        resampler = av.audio.resampler.AudioResampler(
            format="fltp",
            layout="mono",
            rate=TARGET_SAMPLE_RATE,
        )
        chunks = []
        for frame in container.decode(stream):
            moment = frame.time if frame.time is not None else start_s
            if moment + (frame.samples / float(frame.sample_rate or TARGET_SAMPLE_RATE)) < start_s:
                continue
            if moment >= end_s:
                break
            for resampled in resampler.resample(frame):
                array = resampled.to_ndarray()
                chunks.append(array[0].astype(numpy.float32, copy=True))
        for resampled in resampler.resample(None):
            array = resampled.to_ndarray()
            chunks.append(array[0].astype(numpy.float32, copy=True))
    if not chunks:
        _invalid("no audio samples fall inside the requested range")
    return numpy.concatenate(chunks)


def write_track_json(output, language, cues):
    output.parent.mkdir(parents=True, exist_ok=True)
    payload = {"language": language, "cues": cues}
    output.write_text(
        json.dumps(payload, ensure_ascii=False, allow_nan=False, indent=2),
        encoding="utf-8",
    )


def run_dry(session, request, av):
    duration_ms = probe_duration_ms(av, request["source"], request["clip_range"])
    cues = build_synthetic_cues(duration_ms, request["language"])
    total = max(1, len(cues))
    output = request["output"]
    output.parent.mkdir(parents=True, exist_ok=True)
    # Create placeholder file early so cooperative cancellation cleanup is verified.
    output.write_text("", encoding="utf-8")
    session.progress(0, total, "preparing dry-run transcription")
    collected = []
    delay_s = request["dry_run_delay_ms"] / 1000.0
    for index, cue in enumerate(cues, start=1):
        if session.cancelled.is_set():
            return False
        if delay_s > 0.0:
            if session.cancelled.wait(delay_s):
                return False
        collected.append(cue)
        output.write_text(
            json.dumps({"language": request["language"], "cues": collected}, ensure_ascii=False),
            encoding="utf-8",
        )
        session.progress(index, total, "transcribing audio (dry run)")
    if session.cancelled.is_set():
        return False
    write_track_json(output, request["language"], collected)
    return True


def run_faster_whisper(session, request, av, numpy):
    try:
        from faster_whisper import WhisperModel
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"faster-whisper is not installed: {error.name}") from error

    duration_ms = probe_duration_ms(av, request["source"], request["clip_range"])
    session.progress(0, max(1, duration_ms), "loading model")
    try:
        model = WhisperModel(
            request["model_id"],
            device=request["device"],
            compute_type=request["compute_type"],
        )
    except Exception as error:
        if is_out_of_memory(error):
            raise
        text = str(error).lower()
        if "cuda" in text or "unsupported" in text or "driver" in text:
            raise EngineFailure("UNSUPPORTED", f"Kotoba-Whisper device/runtime error: {type(error).__name__}") from error
        raise EngineFailure("MODEL_MISSING", f"Kotoba-Whisper model could not be loaded: {type(error).__name__}") from error

    audio = extract_mono_audio(av, numpy, request["source"], request["clip_range"])
    if session.cancelled.is_set():
        return False

    cues = []
    with tempfile.NamedTemporaryFile(suffix=".partial.json", dir=request["output"].parent, delete=False) as handle:
        partial_path = Path(handle.name)
    try:
        segments, info = model.transcribe(
            audio,
            language=request["language"],
            vad_filter=True,
        )
        detected_language = getattr(info, "language", None) or request["language"]
        for segment in segments:
            if session.cancelled.is_set():
                return False
            start_ms = max(0, int(round(segment.start * 1000.0)))
            end_ms = max(start_ms + 1, int(round(segment.end * 1000.0)))
            text = (segment.text or "").strip()
            if text:
                cues.append({"start_ms": start_ms, "end_ms": end_ms, "text": text})
            progress_ms = min(duration_ms, max(1, end_ms))
            session.progress(progress_ms, max(1, duration_ms), "transcribing audio")
        if session.cancelled.is_set():
            return False
        write_track_json(request["output"], detected_language, cues)
        session.progress(max(1, duration_ms), max(1, duration_ms), "transcribing audio")
        return True
    finally:
        partial_path.unlink(missing_ok=True)


def run(session, request):
    av, numpy = load_av_numpy()
    finished = False
    try:
        if request["dry_run"]:
            finished = run_dry(session, request, av)
        elif request["device"] == "mps":
            sys.path.insert(0, str(Path(__file__).resolve().parent / "macos-arm64"))
            from recognize import transcribe

            audio = extract_mono_audio(av, numpy, request["source"], request["clip_range"])
            cues = transcribe(session, request, audio, EngineFailure)
            if cues is not None and not session.cancelled.is_set():
                write_track_json(request["output"], request["language"], cues)
                finished = True
        else:
            finished = run_faster_whisper(session, request, av, numpy)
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
            session.error("OOM", "out of memory during transcription")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
