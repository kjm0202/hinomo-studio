"""stt-whisperx Engine: WhisperX speech recognition with silero-vad default and alignment (IPC v1)."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # noqa: E402  (redirects fd 1 on import; must precede every native library)

import json  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import re  # noqa: E402
from contextlib import contextmanager, redirect_stderr, redirect_stdout  # noqa: E402

APPLE = os.environ.get("HINOMO_COMPUTE_BACKEND") == "apple_mps"
DEVICES = ("auto", "mps") if APPLE else ("auto", "cuda", "cpu")
COMPUTE_TYPES = ("float16", "int8", "int8_float16", "float32", "default")
VAD_METHODS = ("silero", "pyannote")
DEFAULT_MODEL_ID = "large-v3"
DEFAULT_LANGUAGE = "ja"
DEFAULT_DEVICE = "auto"
DEFAULT_COMPUTE_TYPE = "float16"
DEFAULT_VAD_METHOD = "silero"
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

    vad_method = params.get("vad_method", DEFAULT_VAD_METHOD)
    if vad_method not in VAD_METHODS:
        _invalid("params.vad_method must be silero or pyannote")

    diarize = params.get("diarize", False)
    if type(diarize) is not bool:
        _invalid("params.diarize must be a boolean")

    device = params.get("device", "mps" if APPLE else DEFAULT_DEVICE)
    if device not in DEVICES:
        _invalid("params.device must be auto or mps" if APPLE else "params.device must be auto, cuda or cpu")

    compute_type = params.get("compute_type", DEFAULT_COMPUTE_TYPE)
    if compute_type not in COMPUTE_TYPES:
        _invalid("params.compute_type is invalid")

    language = params.get("language", DEFAULT_LANGUAGE)
    if not isinstance(language, str) or not language.strip():
        _invalid("params.language must be a non-empty string")
    language = language.strip()

    model_id = params.get("model_id", DEFAULT_MODEL_ID)
    if not isinstance(model_id, str) or not model_id.strip():
        _invalid("params.model_id must be a non-empty string")
    model_id = model_id.strip()
    if APPLE:
        language = language.lower()
        if not re.fullmatch(r"[a-z]{2,3}|auto", language):
            _invalid("Use a Whisper language code or auto")
        if (model_id, compute_type) != ("large-v3", "float16"):
            raise EngineFailure("UNSUPPORTED", "Apple WhisperX requires large-v3 FP16")
        if diarize or vad_method != "silero":
            raise EngineFailure("UNSUPPORTED", "Apple WhisperX requires Silero VAD without diarization")
        if type(params.get("allow_download", True)) is not bool:
            _invalid("params.allow_download must be a boolean")
        if params.get("model_path") is not None:
            _invalid("Apple WhisperX uses verified model files in the application data directory")

    dry_run = params.get("dry_run_stt", False)
    if type(dry_run) is not bool:
        _invalid("params.dry_run_stt must be a boolean")

    dry_run_delay_ms = params.get("dry_run_delay_ms", 0)
    if type(dry_run_delay_ms) is not int or dry_run_delay_ms < 0 or dry_run_delay_ms > 5000:
        _invalid("params.dry_run_delay_ms must be an integer between 0 and 5000")

    return {
        "source": source,
        "output": output,
        "vad_method": vad_method,
        "diarize": diarize,
        "device": device,
        "compute_type": compute_type,
        "language": language,
        "model_id": model_id,
        "private_mode": spec.get("private_mode", False),
        "allow_download": params.get("allow_download", True),
        "dry_run": dry_run,
        "dry_run_delay_ms": dry_run_delay_ms,
        "clip_range": spec.get("clip_range"),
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
            else f"Synthetic aligned subtitle line {index + 1}."
        )
        cues.append({"start_ms": start_ms, "end_ms": end_ms, "text": text})
    return cues


def extract_mono_audio(av, numpy, source, clip_range):
    if APPLE and clip_range:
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
                chunks.append(resampled.to_ndarray()[0].astype(numpy.float32, copy=True))
        for resampled in resampler.resample(None):
            chunks.append(resampled.to_ndarray()[0].astype(numpy.float32, copy=True))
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
    output.write_text("", encoding="utf-8")
    session.progress(0, total, f"preparing dry-run whisperx ({request['vad_method']})")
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
        session.progress(index, total, "transcribing and aligning audio (dry run)")
    if session.cancelled.is_set():
        return False
    write_track_json(output, request["language"], collected)
    return True


@contextmanager
def _progress_stream(session, phase, message):
    original = sys.stderr

    class Stream:
        pending = ""
        last = 0

        def __getattr__(self, name):
            return getattr(original, name)

        def write(self, text):
            lines = re.split(r"[\r\n]", self.pending + text)
            self.pending = lines[-1][-512:]
            for line in lines:
                percent = re.search(r"(\d{1,3}(?:\.\d+)?)\s*%", line)
                count = re.search(r"(\d{1,12})\s*/\s*(\d{1,12})", line)
                if percent:
                    value = int(float(percent[1]))
                elif count and int(count[2]):
                    value = 100 * int(count[1]) // int(count[2])
                else:
                    continue
                if self.last < value <= 100 and not session.cancelled.is_set():
                    self.last = value
                    session.progress(phase + value, 300, message)
            return original.write(text)

    stream = Stream()
    session.progress(phase, 300, message)
    with redirect_stdout(stream), redirect_stderr(stream):
        yield


def run_whisperx(session, request, av, numpy):
    try:
        import torch
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", "torch is not installed in the Engine environment") from error
    try:
        import whisperx
    except ImportError as error:
        raise EngineFailure("UNSUPPORTED", f"whisperx is not installed: {error.name}") from error

    cuda_available = torch.cuda.is_available()
    if request["device"] == "cuda" and not cuda_available:
        raise EngineFailure("UNSUPPORTED", "CUDA was requested but is not available")
    device = "cuda" if request["device"] == "cuda" or (request["device"] == "auto" and cuda_available) else "cpu"
    compute_type = request["compute_type"]
    if device == "cpu" and compute_type == "float16":
        compute_type = "int8"

    if request["diarize"]:
        raise EngineFailure("UNSUPPORTED", "speaker diarization requires an explicit Hugging Face token and is disabled by default")

    try:
        with _progress_stream(session, 0, "loading whisperx model"):
            model = whisperx.load_model(
                request["model_id"],
                device=device,
                compute_type=compute_type,
                vad_method=request["vad_method"],
                language=request["language"],
            )
    except Exception as error:
        if is_out_of_memory(error):
            raise
        text = str(error).lower()
        if "cuda" in text or "unsupported" in text or "token" in text:
            raise EngineFailure("UNSUPPORTED", f"WhisperX runtime error: {type(error).__name__}") from error
        raise EngineFailure("MODEL_MISSING", f"WhisperX model could not be loaded: {type(error).__name__}") from error

    audio = extract_mono_audio(av, numpy, request["source"], request["clip_range"])
    if session.cancelled.is_set():
        return False

    with _progress_stream(session, 100, "transcribing audio"):
        result = model.transcribe(audio, language=request["language"], print_progress=True)
    if session.cancelled.is_set():
        return False

    detected_language = result.get("language") or request["language"]
    segments = result.get("segments") or []

    try:
        with _progress_stream(session, 200, "aligning subtitle timestamps"):
            align_model, metadata = whisperx.load_align_model(language_code=detected_language, device=device)
            aligned = whisperx.align(
                segments,
                align_model,
                metadata,
                audio,
                device=device,
                return_char_alignments=False,
                print_progress=True,
            )
            segments = aligned.get("segments") or segments
    except Exception as error:
        if is_out_of_memory(error):
            raise
        session.emit("warning", message=f"alignment skipped: {type(error).__name__}")

    if session.cancelled.is_set():
        return False

    cues = []
    for segment in segments:
        raw_start = segment.get("start")
        start_s = float(raw_start) if raw_start is not None else 0.0
        if not math.isfinite(start_s):
            start_s = 0.0
        raw_end = segment.get("end")
        end_s = float(raw_end) if raw_end is not None else start_s + 0.001
        if not math.isfinite(end_s):
            end_s = start_s + 0.001
        start_ms = max(0, int(round(start_s * 1000.0)))
        end_ms = max(start_ms + 1, int(round(end_s * 1000.0)))
        text = (segment.get("text") or "").strip()
        if text:
            cues.append({"start_ms": start_ms, "end_ms": end_ms, "text": text})

    write_track_json(request["output"], detected_language, cues)
    session.progress(300, 300, "transcribing and aligning audio")
    return True


def run(session, request):
    av, numpy = load_av_numpy()
    finished = False
    try:
        if request["dry_run"]:
            finished = run_dry(session, request, av)
        elif APPLE:
            sys.path.insert(0, str(Path(__file__).resolve().parent / "macos-arm64"))
            from whisperx_mps import transcribe

            audio = extract_mono_audio(av, numpy, request["source"], request["clip_range"])
            track = transcribe(session, request, audio, EngineFailure)
            if track is not None and not session.cancelled.is_set():
                language, cues = track
                write_track_json(request["output"], language, cues)
                finished = True
        else:
            finished = run_whisperx(session, request, av, numpy)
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
            session.error("OOM", "out of memory during transcription")
        elif APPLE and isinstance(error, NotImplementedError):
            session.error("UNSUPPORTED", "An operation is unavailable on Apple MPS")
        elif type(error).__module__.startswith("av") and type(error).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "source media is corrupt")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(error).__name__}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
