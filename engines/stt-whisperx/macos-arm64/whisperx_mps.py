"""Multilingual WhisperX with offline MPS inference and Japanese Wav2Vec2 alignment."""

import json
import logging
import math
import os
import re
from functools import partial
from itertools import chain
from pathlib import Path


ENGINE = "stt-whisperx"
SAMPLE_RATE = 16_000
_SOURCES = {
    "asr": "https://huggingface.co/Systran/faster-whisper-large-v3/resolve/"
           "edaa852ec7e145841d8ffdb056a99866b5f0a478/",
    "ja": "https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-japanese/resolve/"
          "2785e99ab97df77a32b5bd0ece5c9fa188a02f19/",
}


class _Cancelled(Exception):
    pass


def _check_cancel(session):
    if session.cancelled.is_set():
        raise _Cancelled


def _progress(session, base, message):
    last = -1

    def report(percent):
        nonlocal last
        _check_cancel(session)
        value = min(100, max(0, int(percent)))
        if value > last:
            session.progress(base + value, 300, message)
            last = value

    return report


def _prepare(session, request, failure):
    import seedvr2_runner as sdk

    manifest = json.loads(Path(__file__).with_name("weights.json").read_text(encoding="utf-8"))
    files = {}
    for name, digest in manifest.items():
        group, filename = name.split("/")
        files[name] = (_SOURCES[group] + filename, digest)
    policy = {"model_path": None, "allow_download": request["allow_download"], "private_mode": request["private_mode"]}
    try:
        root = sdk.prepare_weights(session, ENGINE, policy, files)
        _check_cancel(session)
        # Libraries discover optional sidecars in addition to the files they are
        # given. Keep loader search directories limited to the verified set.
        for group in _SOURCES:
            for path in sdk.checked_path(root / group).iterdir():
                # Finder metadata and the SDK's NamedTemporaryFile(suffix=".part").
                known = (f"{group}/{path.name}" in files or path.name == ".DS_Store"
                         or re.fullmatch(r"tmp[a-z0-9_]{8}\.part", path.name))
                if path.is_symlink() or not path.is_file() or not known:
                    raise failure("MODEL_MISSING", "Unexpected file in a WhisperX model folder")
    except sdk.EngineFailure as error:
        raise failure(error.code, "WhisperX requires the verified local model set") from error
    except OSError as error:
        raise failure("MODEL_MISSING", "WhisperX model files are unavailable") from error
    return root


def _check_mps(model, failure):
    if any(t.device.type != "mps" for t in chain(model.parameters(), model.buffers())):
        raise failure("UNSUPPORTED", "WhisperX requires all model tensors on Apple MPS")


class _SileroModel:
    """Check the actual device of each VAD call before extracting the probability."""

    def __init__(self, device, failure):
        from silero_vad import load_silero_vad

        self.failure = failure
        self.model = load_silero_vad(onnx=False).eval().to(device)
        _check_mps(self.model, failure)

    def reset_states(self):
        self.model.reset_states()

    def __call__(self, audio, rate):
        if audio.device.type != "mps":
            raise self.failure("UNSUPPORTED", "Silero VAD requires MPS audio")
        result = self.model(audio, rate)
        if result.device.type != "mps":
            raise self.failure("UNSUPPORTED", "Silero VAD did not return an MPS tensor")
        return result


def make_vad(torch, device, failure, progress):
    from silero_vad import get_speech_timestamps
    from whisperx.vads import Silero

    class LocalSilero(Silero):
        # Upstream __init__ calls torch.hub.load on a mutable remote repository.
        # Keep its segmentation and chunk merging, using the locked wheel's JIT.
        def __init__(self):
            self.vad_onset = 0.5
            self.chunk_size = 30
            self.vad_pipeline = _SileroModel(device, failure)
            self.get_speech_timestamps = partial(get_speech_timestamps, progress_tracking_callback=progress)

        def preprocess_audio(self, audio):
            return torch.from_numpy(audio).to(device)

    return LocalSilero()


def _speech_windows(speech, max_seconds):
    # Keep short pauses for context. Decoding across long gaps can move the
    # next cue into the silence even when Silero found the correct onset.
    windows = []
    for region in speech:
        if (windows and region.start - windows[-1][1] <= 1.0
                and region.end - windows[-1][0] <= max_seconds):
            windows[-1] = (windows[-1][0], region.end)
        else:
            windows.append((region.start, region.end))
    return windows


def _timed_segments(session, model, vad, audio, language):
    # WhisperX's batched decoder disables timestamps. Use the same loaded
    # large-v3 model's native word alignment outside the Japanese CTC path.
    speech = vad({"waveform": vad.preprocess_audio(audio), "sample_rate": SAMPLE_RATE})
    chunks = _speech_windows(speech, vad.chunk_size)
    progress = _progress(session, 100, "transcribing audio")
    segments = []
    for i, (start, end) in enumerate(chunks):
        _check_cancel(session)
        first = round(start * SAMPLE_RATE)
        last = round(end * SAMPLE_RATE)
        decoded, _ = model.transcribe(
            audio[first:last], language=language, word_timestamps=True,
            condition_on_previous_text=False, vad_filter=False,
        )
        for segment in decoded:
            _check_cancel(session)
            if segment.text.strip():
                segments.append({
                    "start": first / SAMPLE_RATE + segment.start,
                    "end": min(last / SAMPLE_RATE, first / SAMPLE_RATE + segment.end),
                    "text": segment.text,
                })
        progress(100 * (i + 1) / len(chunks))
    progress(100)
    return segments


def _recognize(session, torch, device, root, audio, language, failure):
    import whisperx

    vad = make_vad(torch, device, failure, _progress(session, 0, "detecting speech"))
    _check_cancel(session)
    pipeline = whisperx.load_model(
        str(root / "asr"), device="mps", compute_type="float16",
        language="ja" if language == "ja" else None,
        local_files_only=True, vad_model=vad,
    )
    runtime = pipeline.model.model
    if runtime.device != "mps" or runtime.compute_type != "float16":
        raise failure("UNSUPPORTED", "CTranslate2 did not load Whisper large-v3 on Apple MPS in FP16")
    _check_cancel(session)
    with torch.inference_mode():
        if language == "auto":
            language = pipeline.detect_language(audio)
        if language not in pipeline.model.supported_languages:
            raise failure("INVALID_INPUT", "Unsupported Whisper language code")
        if language != "ja":
            return language, _timed_segments(session, pipeline.model, vad, audio, language)
        result = pipeline.transcribe(
            audio, language="ja", batch_size=1, num_workers=0,
            progress_callback=_progress(session, 100, "transcribing audio"),
        )
    return language, [s for s in result["segments"] if s["text"].strip()]


class _JapaneseSentences:
    """Yield half-open character offsets into the original Japanese transcript."""

    _ends = re.compile(r"""([。！？!?.．…‥]+)([」』】》〉〕）”’"')\]]*)|[\r\n\u2028\u2029]+|\Z""")

    @classmethod
    def span_tokenize(cls, text):
        start = 0
        for match in cls._ends.finditer(text):
            marks, closers = match.groups()
            if marks:
                # Keep pauses, decimal numbers, numbered headings and dotted names intact.
                if re.fullmatch(r"[.．…‥]{2,}|[…‥]|。{2,}", marks):
                    continue
                if marks in (".", "．"):
                    i = match.start()
                    before, after = text[max(0, i - 1):i], text[i + 1:i + 2]
                    if before.isdecimal() or re.search(r"第[一二三四五六七八九十百千〇零]+$", text[start:i]):
                        continue
                    if before.isascii() and before.isalnum() and after.isascii() and after.isalnum():
                        continue
                if closers and text.startswith(("と", "って", "、", "。", "！", "？", "!", "?"), match.end()):
                    continue
            end = match.end() if marks else match.start()
            while start < end and text[start].isspace():
                start += 1
            while end > start and text[end - 1].isspace():
                end -= 1
            if start < end:
                yield start, end
            start = match.end()

    @classmethod
    def for_alignment(cls, text):
        # WhisperX slices text at end but includes index end in the timestamps.
        # Put an untimed ASCII space there so it cannot consume the next sentence.
        cuts = [end for _, end in cls.span_tokenize(text) if end < len(text) and text[end] != " "]
        return " ".join(text[a:b] for a, b in zip([0, *cuts], [*cuts, len(text)]))


def _align(session, device, root, audio, segments, failure):
    from transformers import Wav2Vec2ForCTC, Wav2Vec2Processor
    from whisperx import alignment

    processor = Wav2Vec2Processor.from_pretrained(root / "ja", local_files_only=True, trust_remote_code=False)
    model = Wav2Vec2ForCTC.from_pretrained(
        root / "ja", local_files_only=True, trust_remote_code=False, use_safetensors=True,
    ).eval().to(device)
    _check_mps(model, failure)
    metadata = {
        "language": "ja", "type": "huggingface",
        "dictionary": {key.lower(): val for key, val in processor.tokenizer.get_vocab().items()},
    }
    _check_cancel(session)
    segments = [s | {"text": _JapaneseSentences.for_alignment(s["text"])} for s in segments]
    original_loader = alignment.nltk_load
    try:
        # WhisperX otherwise requests English Punkt and downloads it on a cache miss.
        alignment.nltk_load = lambda _: _JapaneseSentences
        result = alignment.align(
            segments, model, metadata, audio, device="mps", return_char_alignments=False,
            progress_callback=_progress(session, 200, "aligning subtitle timestamps"),
        )
    finally:
        alignment.nltk_load = original_loader
    aligned = result["segments"]
    # On alignment failure upstream can return the original segment with no words.
    if not aligned or any(not segment.get("words") for segment in aligned):
        raise failure("UNSUPPORTED", "WhisperX could not align all speech segments")
    return aligned


def _cues(segments, duration, failure):
    cues = []
    for segment in segments:
        start, end = segment["start"], segment["end"]
        if not all(isinstance(v, (int, float)) and math.isfinite(v) for v in (start, end)):
            raise failure("UNSUPPORTED", "WhisperX returned an invalid timestamp")
        start = max(cues[-1]["end_ms"] if cues else 0, round(start * 1000))
        end = min(duration, round(end * 1000))
        if end > start and segment["text"].strip():
            cues.append({"start_ms": start, "end_ms": end, "text": segment["text"].strip()})
    return cues


def transcribe(session, request, audio, failure):
    from apple_mps import require_mps

    os.environ.update(
        HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1", HF_HUB_DISABLE_IMPLICIT_TOKEN="1",
        PYANNOTE_METRICS_ENABLED="0", TOKENIZERS_PARALLELISM="false", OTEL_SDK_DISABLED="true",
        MPLBACKEND="Agg",
    )
    os.environ.setdefault("HINOMO_DATA_DIR", str(Path.home() / "Library/Application Support/io.hinomo.studio"))
    previous_logging = logging.root.manager.disable
    if request["private_mode"]:
        # Upstream alignment diagnostics can contain the transcript.
        logging.disable(logging.CRITICAL)
    try:
        _check_cancel(session)
        import ctranslate2
        import torch

        device = require_mps(torch, request["device"], failure)
        try:
            supported = ctranslate2.get_supported_compute_types("mps")
        except (ValueError, RuntimeError) as error:
            raise failure("UNSUPPORTED", "CTranslate2 MPS backend unavailable") from error
        if "float16" not in supported:
            raise failure("UNSUPPORTED", "CTranslate2 MPS requires FP16 support")
        session.progress(0, 300, "loading model")
        root = _prepare(session, request, failure)
        language, segments = _recognize(session, torch, device, root, audio, request["language"], failure)
        _check_cancel(session)
        if segments and language == "ja":
            session.progress(200, 300, "aligning subtitle timestamps")
            segments = _align(session, device, root, audio, segments, failure)
            _check_cancel(session)
        duration = max(1, math.ceil(len(audio) * 1000 / SAMPLE_RATE))
        if request["clip_range"]:
            clip = request["clip_range"]
            duration = min(duration, clip["end_ms"] - clip["start_ms"])
        cues = _cues(segments, duration, failure)
        session.progress(300, 300, "transcribing and aligning audio")
        return language, cues
    except _Cancelled:
        return None
    except ImportError as error:
        raise failure("UNSUPPORTED", "Apple WhisperX dependencies are unavailable") from error
    finally:
        if request["private_mode"]:
            logging.disable(previous_logging)
