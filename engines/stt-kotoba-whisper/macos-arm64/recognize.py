"""Japanese Kotoba-Whisper v2.0 with local, verified weights and Apple MPS."""

import math
import os

REVISION = "7eb575277d18909a4af8a24e3ae8cce2e99794ae"
ENGINE = "stt-kotoba-whisper"
SAMPLE_RATE = 16000


def timestamp_cues(result, duration_ms):
    """Clamp model timestamps to the submitted audio, including a missing last boundary."""
    cues = []
    chunks = result.get("chunks") or []
    for chunk in chunks:
        text = chunk["text"].strip()
        if not text:
            continue
        start, end = chunk["timestamp"]
        previous = cues[-1]["end_ms"] if cues else 0
        start = previous if start is None else max(previous, round(start * 1000))
        end = duration_ms if end is None else min(duration_ms, round(end * 1000))
        if end > start:
            cues.append({"start_ms": start, "end_ms": end, "text": text})
    return cues


def transcribe(session, request, audio, failure):
    import apple_mps
    import seedvr2_runner as sdk

    # The app's verified downloader is the only network path, including on a first run.
    os.environ.update(HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1", TOKENIZERS_PARALLELISM="false")
    try:
        import torch
        from transformers import AutomaticSpeechRecognitionPipeline, WhisperForConditionalGeneration, WhisperProcessor
    except ImportError as error:
        raise failure("UNSUPPORTED", "Kotoba-Whisper dependencies are unavailable") from error
    device = apple_mps.require_mps(torch, request["device"], failure)
    duration = max(1, math.ceil(len(audio) * 1000 / SAMPLE_RATE))
    if request["clip_range"]:
        clip = request["clip_range"]
        duration = min(duration, clip["end_ms"] - clip["start_ms"])
    session.progress(0, duration, "loading model")
    base = f"https://huggingface.co/{request['model_id']}/resolve/{REVISION}/"
    try:
        root = sdk.prepare_weights(session, ENGINE, {
            "allow_download": True, "model_path": None, "private_mode": request["private_mode"],
        }, {name: (base + name, digest) for name, digest in sdk.WEIGHT_SETS[ENGINE].items()})
    except sdk.EngineFailure as error:
        raise failure(error.code, str(error)) from error
    if session.cancelled.is_set():
        return None
    processor = WhisperProcessor.from_pretrained(root, local_files_only=True)
    model = WhisperForConditionalGeneration.from_pretrained(
        root, local_files_only=True, use_safetensors=True, dtype=torch.float16,
    ).eval().to(device)
    recognizer = AutomaticSpeechRecognitionPipeline(
        model=model, tokenizer=processor.tokenizer, feature_extractor=processor.feature_extractor,
        device=device, dtype=torch.float16,
    )
    if model.device.type != "mps":
        raise failure("UNSUPPORTED", "Kotoba-Whisper requires Apple MPS")
    if session.cancelled.is_set():
        return None
    with torch.inference_mode():
        result = recognizer(audio, return_timestamps=True, chunk_length_s=15,
                            generate_kwargs={"language": request["language"], "task": "transcribe"})
    if session.cancelled.is_set():
        return None
    session.progress(duration, duration, "transcribing audio")
    return timestamp_cues(result, duration)
