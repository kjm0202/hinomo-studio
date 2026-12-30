"""Run the private, offline WhisperX IPC check using the engine's Python."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unicodedata
import wave


ENGINE = "stt-whisperx"
ENTRYPOINT = Path(__file__).resolve().parents[1] / "entrypoint.py"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run_engine(source, output, data_dir, clip, device, timeout, language):
    identity = dict(protocol_version="1", job_id="check", stage_id=ENGINE, attempt_id=device)
    params = dict(
        model_id="large-v3", language=language, device=device, compute_type="float16",
        vad_method="silero", diarize=False, allow_download=False, dry_run_stt=False,
    )
    spec = dict(
        engine_id=ENGINE, source_media=str(source), output_path=str(output),
        attempt=1, private_mode=True, params=params, clip_range=clip,
    )
    command = dict(**identity, type="run", sequence=1, spec=spec)
    env = dict(
        os.environ, HINOMO_COMPUTE_BACKEND="apple_mps", PYTORCH_ENABLE_MPS_FALLBACK="0",
        HINOMO_DATA_DIR=str(data_dir), HINOMO_OFFLINE="1", HF_HUB_OFFLINE="1",
        HF_HUB_DISABLE_TELEMETRY="1", PYANNOTE_METRICS_ENABLED="0", MPLBACKEND="Agg",
    )
    # Private media paths and model diagnostics must not reach the console.
    process = subprocess.run(
        [sys.executable, "-I", "-B", str(ENTRYPOINT)], env=env, cwd=output.parent,
        input=(json.dumps(command) + "\n").encode(), stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, timeout=timeout,
    )
    events = [json.loads(line) for line in process.stdout.splitlines()]
    require(len(events) >= 2, f"{device} returned incomplete IPC events (exit {process.returncode})")
    for sequence, event in enumerate(events, 1):
        require(isinstance(event, dict) and all(event.get(k) == v for k, v in identity.items())
                and type(event.get("sequence")) is int and event["sequence"] == sequence,
                "Invalid IPC identity or event sequence")
    require(events[0].get("type") == "ready", "Missing IPC ready event")
    last = events[-1]
    if device == "cpu":
        require(process.returncode == 1 and len(events) == 2 and last.get("type") == "error"
                and last.get("code") == "INVALID_INPUT" and "params.device" in last.get("message", "")
                and not output.exists(), "Explicit CPU request was not rejected at input validation")
        return

    if last.get("type") == "error":
        code = last.get("code")
        if code in ("OOM", "INVALID_INPUT", "MODEL_MISSING", "UNSUPPORTED", "ENGINE_CRASH"):
            raise ValueError(f"WhisperX reported {code}")
    require(process.returncode == 0 and last.get("type") == "result"
            and last.get("artifact_path") == str(output) and not output.is_symlink() and output.is_file(),
            "Missing or invalid IPC result")
    phases = set()
    completed = 0
    for event in events[1:-1]:
        if event.get("type") == "heartbeat":
            continue
        report = event.get("report")
        require(event.get("type") == "progress" and isinstance(report, dict)
                and report.get("total") == 300 and type(report.get("completed")) is int
                and completed <= report["completed"] <= 300, "Unexpected IPC event or progress")
        completed = report["completed"]
        phases.add((completed, report.get("message")))
    require({(100, "detecting speech"), (200, "transcribing audio"),
             (300, "transcribing and aligning audio")} <= phases, "Missing speech progress")
    if json.loads(output.read_bytes())["language"] == "ja":
        require((300, "aligning subtitle timestamps") in phases, "Missing Japanese alignment")


def normalize(text):
    return "".join(unicodedata.normalize("NFKC", text).split())


def check_track(track, duration_ms, expected, language):
    require(isinstance(track, dict) and set(track) == {"language", "cues"} and track["language"] == language
            and isinstance(track["cues"], list) and track["cues"], "Wrong language or empty subtitle track")
    previous = 0
    for cue in track["cues"]:
        require(isinstance(cue, dict) and set(cue) == {"start_ms", "end_ms", "text"}
                and isinstance(cue["text"], str) and cue["text"].strip(), "Invalid subtitle cue")
        start, end = cue["start_ms"], cue["end_ms"]
        require(type(start) is int and type(end) is int and previous <= start < end <= duration_ms,
                "Cue timestamps overlap or exceed the selected duration")
        previous = end
    text = normalize("".join(cue["text"] for cue in track["cues"]))
    for index, word in enumerate(expected, 1):
        require(normalize(word) in text, f"Expected phrase {index} was absent")
    return [(cue["start_ms"], cue["end_ms"]) for cue in track["cues"]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wav", type=Path, help="PCM WAV containing speech")
    parser.add_argument("--language", default="ja", help="Expected Whisper language code")
    parser.add_argument("--auto", action="store_true", help="Detect the language and verify it")
    parser.add_argument("model_dir", type=Path, help="Verified application folder ending in models/stt-whisperx")
    parser.add_argument("--clip-ms", type=int, nargs=2, metavar=("START", "END"), help="Check this source interval")
    parser.add_argument("--expect", action="append", default=[], help="Required phrase, repeatable")
    parser.add_argument("--timeout", type=int, default=600, help="Maximum seconds per engine invocation")
    args = parser.parse_args()
    source = args.wav.expanduser().absolute()
    root = args.model_dir.expanduser().absolute()
    require(root.parts[-2:] == ("models", ENGINE) and root.is_dir(), "Expected a models/stt-whisperx directory")
    require(args.timeout > 0 and all(normalize(word) for word in args.expect), "Invalid timeout or empty phrase")
    with wave.open(str(source), "rb") as wav:
        rate = wav.getframerate()
        duration = (wav.getnframes() * 1000 + rate - 1) // rate
    require(duration > 0, "Empty WAV")
    clip = None
    if args.clip_ms:
        start, end = args.clip_ms
        require(0 <= start < end <= duration, "Invalid WAV interval")
        clip = dict(start_ms=start, end_ms=end)
        duration = end - start
    with tempfile.TemporaryDirectory(prefix="whisperx-check-") as work:
        for device in ("cpu", "mps"):
            output = Path(work) / f"{device}.json"
            run_engine(source, output, root.parents[1], clip, device, args.timeout,
                       "auto" if args.auto else args.language)
        intervals = check_track(json.loads(output.read_bytes()), duration, args.expect, args.language)
    print(json.dumps(dict(device="mps", cpu_rejected=True, language=args.language, auto=args.auto,
                          duration_ms=duration, cue_ranges_ms=intervals, matched=len(args.expect))))


if __name__ == "__main__":
    try:
        main()
    except subprocess.TimeoutExpired:
        raise SystemExit("WhisperX IPC check timed out") from None
    except (OSError, EOFError, wave.Error, UnicodeError, json.JSONDecodeError):
        raise SystemExit("Cannot read PCM WAV, engine events or result file") from None
    except ValueError as error:
        raise SystemExit(str(error)) from None
