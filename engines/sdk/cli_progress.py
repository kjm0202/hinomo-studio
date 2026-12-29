import io
import re
import time

MAX_LINE_BYTES = 4096
_ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
_PERCENT = re.compile(r"(\d{1,3}(?:\.\d+)?)\s*%")
_COUNT = re.compile(r"(\d{1,12})\s*/\s*(\d{1,12})")
_STAGE = re.compile(r"^(preparing|detect|detecting|ltx|remaster|restoring|processing|remux|encoding|loading|pass)\b\s*:?\s*", re.I)
_DIAGNOSTIC = re.compile(r"^(?:(?:the gpu|health|setup|input|log file|resuming|done)\s*:|watch it\b)", re.I)
_SIZE = r"\d+(?:\.\d+)?\s*(?:[KMGTPE]i?B?|B)"
_BYTES = re.compile(rf"\b({_SIZE})\s*/\s*({_SIZE})\b", re.I)
_RATE = re.compile(rf"\b({_SIZE}/s)\b", re.I)
_ETA = re.compile(r"(?:<|\beta\s*[:=]?\s*)(\d{1,3}:\d{2}(?::\d{2})?)\b", re.I)
_MODEL = re.compile(r"([^/\\:\s\"']+\.(?:safetensors|bin|pt|pth|ckpt|gguf|onnx))\b", re.I)


def iter_cr_lines(stream):
    read = getattr(stream, "read1", None)
    if isinstance(stream, io.RawIOBase):
        read = stream.read
    line = bytearray()
    while True:
        chunk = read(MAX_LINE_BYTES) if read else stream.read(1)
        if not chunk:
            break
        if isinstance(chunk, str):
            chunk = chunk.encode("utf-8", errors="replace")
        for byte in chunk:
            if byte in (10, 13):
                if line:
                    yield line.decode("utf-8", errors="replace")
                    line.clear()
            elif len(line) < MAX_LINE_BYTES:
                line.append(byte)
    if line:
        yield line.decode("utf-8", errors="replace")


def _download_message(line, percent, count, private_mode):
    fetching = re.search(r"\bfetching\b", line, re.I)
    model = _MODEL.search(line)
    size = _BYTES.search(line)
    downloading = re.search(r"\b(?:downloading\b|download\s*:)", line, re.I)
    if not (fetching or downloading or size or (model and percent)):
        return None

    label = "downloading"
    details = []
    if fetching:
        if count:
            details.append(f"{count[1]}/{count[2]} files")
        else:
            label += " files"
    elif model and not private_mode:
        label += " " + model[1]
    if percent:
        prefix = "" if fetching else "file "
        details.append(f"{prefix}{percent[1]}%")
    if size:
        details.append(f"{size[1]}/{size[2]}")
    elif downloading or model:
        received = re.search(rf"\b({_SIZE})\b(?!\s*/\s*s\b)", line, re.I)
        if received:
            details.append(received[1])
    rate = _RATE.search(line)
    if rate:
        details.append(rate[1])
    eta = _ETA.search(line)
    if eta:
        details.append(f"ETA {eta[1]}")
    return label + f" ({', '.join(details)})" if details else label


def parse_cli_progress(line, total_frames, previous, *, private_mode=False):
    line = _ANSI.sub("", line).strip()
    if line.lower().startswith("check:"):
        return previous[0], "checking"
    if _DIAGNOSTIC.match(line):
        return previous
    percent = _PERCENT.search(line)
    count = _COUNT.search(line)
    download = _download_message(line, percent, count, private_mode)
    if download:
        return 0, download

    stage = _STAGE.match(line)
    remainder = line[stage.end():] if stage else line
    frame = re.match(r"^frames?\s*[=:]?\s*(\d{1,12})\b", remainder, re.I)
    percent = _PERCENT.match(remainder)
    count = _COUNT.match(remainder, frame.start(1) if frame else 0)
    if percent and (stage or percent.end() == len(remainder) or remainder[percent.end():].startswith("|")):
        value = int(float(percent[1]) * 0.9)
    elif count and int(count[2]):
        value = 90 * int(count[1]) // int(count[2])
    elif frame and total_frames:
        value = 90 * int(frame[1]) // total_frames
    elif stage and not remainder:
        value = previous[0]
    else:
        return previous
    label = stage[1].lower() if stage else previous[1]
    return max(previous[0], min(90, value)), label


class ProgressThrottle:
    def __init__(self, interval=0.5):
        self.interval = interval
        self.last_label = None
        self.last_time = 0.0

    def should_send(self, label):
        now = time.monotonic()
        if label == self.last_label and now - self.last_time < self.interval:
            return False
        self.last_label = label
        self.last_time = now
        return True


def drain_cli_progress(stream, session, frames, tail, *, private_mode, log=None):
    previous = (0, "restoring")
    throttle = ProgressThrottle()
    for line in iter_cr_lines(stream):
        tail.append(line.strip())
        if log is not None and not private_mode:
            log.write(line + "\n")
            log.flush()
        if session.cancelled.is_set():
            continue
        current = parse_cli_progress(line, frames, previous, private_mode=private_mode)
        completed, message = current
        if message.startswith("downloading"):
            label = message.partition(" (")[0]
        else:
            if current == previous:
                continue
            previous = current
            label = message = f"kukkiri {message}"
        if throttle.should_send(label):
            session.progress(completed, 100, message)
