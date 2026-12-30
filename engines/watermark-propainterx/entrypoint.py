"""IPC v1. Opt-in non-commercial ProPainterX (S-Lab License 1.0).

HINOMO_PROPAINTERX_DIR points to a trusted Zarxrax/ProPainterX checkout.
model_path selects a weights directory or its parent, never executable code.
"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc

import hashlib
import shutil
import math
import os
import subprocess
import tempfile
from itertools import islice

import seedvr2_runner as sdk
import watermark_detect as wm
from watermark_detect import EngineFailure, require

WEIGHTS = sdk.WEIGHT_SETS["watermark-propainterx"]
BASE_URL = "https://github.com/sczhou/ProPainter/releases/download/v0.1.0/"
CODECS = {".mkv": "ffv1", ".mp4": "libx264rgb"}


def parse_request(spec):
    source, output = Path(spec["source_media"]), Path(spec["output_path"])
    require(source.is_file() and not output.exists() and output.suffix.lower() in CODECS, "media paths")
    if os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps" and output.suffix.lower() != ".mkv":
        raise EngineFailure("UNSUPPORTED", "ProPainterX on Apple Silicon requires a lossless MKV checkpoint")
    p = spec["params"].copy()
    for key, default in (("fp16", True), ("allow_download", True), ("dry_run_inpaint", False)):
        require(type(p.setdefault(key, default)) is bool, key)
    for key, default, minimum in (("neighbor_length", 10, 2), ("ref_stride", 10, 1),
                                  ("subvideo_length", 80, 2), ("raft_iter", 20, 1),
                                  ("mask_dilation", 4, 0), ("crop_padding", 64, 0)):
        value = p.setdefault(key, default)
        require(type(value) is int and minimum <= value <= 4096, key)
    if "model_path" in p:
        require(isinstance(p["model_path"], str) and p["model_path"].strip(), "model_path")
    p["static"] = wm.regions(p.get("mask_regions", []))
    p["zones"] = wm.regions(p.get("keep_zones", []))
    p["cfg"] = wm.parse_auto_detect(
        p.get("auto_detect", {"enabled": False}), has_manual_mask=bool(p["static"])
    )
    require(p["static"] or p["cfg"]["enabled"], "mask_regions or auto_detect")
    if os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps" and p["cfg"]["enabled"]:
        raise EngineFailure("UNSUPPORTED", "ProPainterX on Apple Silicon requires manual masks")
    p["offline"] = spec["private_mode"] or not p["allow_download"] or os.getenv("HINOMO_OFFLINE") == "1"
    return source, output, p


def valid_weight(path, expected):
    if not sdk.checked_path(path).is_file():
        return False
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest() == expected


def prepare_model(session, p):
    try:
        custom = p.get("model_path")
        root = Path(custom) if custom else sdk.resolve_default_model_dir("watermark-propainterx")
        if (root / "weights").is_dir():
            root /= "weights"
        missing = [name for name, digest in WEIGHTS.items() if not valid_weight(root / name, digest)]
        if missing and custom and "HINOMO_PROPAINTERX_DIR" not in os.environ:
            raise EngineFailure("MODEL_MISSING", f"missing or invalid RAFT weight: {missing[0]}")
        script = sdk.source_script("propainterx", "2db605d5e84c879ef2e7c69f4908d90795ee9b97",
                                   "inference_propainter.py", Path(__file__).parent / "ProPainterX")
        if missing and not custom:
            local = script.parent / "weights"
            if (local / "weights").is_dir():
                local /= "weights"
            if all(valid_weight(local / name, digest) for name, digest in WEIGHTS.items()):
                return script, local
        if missing and (p["offline"] or custom or root.resolve().is_relative_to(script.parent)
                        or os.getenv("HINOMO_PROPAINTERX_ACCEPTED") != "1"):
            raise EngineFailure("MODEL_MISSING", f"missing or invalid RAFT weight: {missing[0]}")
        for name in missing:
            session.progress(0, 1, f"downloading {name}")
            sdk.download_weight(root / name, BASE_URL + name, WEIGHTS[name], session)
            check_cancel(session)
        return script, root
    except sdk.EngineFailure as exc:
        raise EngineFailure(exc.code, str(exc)) from exc
    except OSError as exc:
        raise EngineFailure("MODEL_MISSING", f"weight preparation failed: {type(exc).__name__}") from exc


class Cancelled(Exception):
    pass


def check_cancel(session):
    if session.cancelled.is_set():
        raise Cancelled()


def run_cli(session, args, cwd, offline):
    env = os.environ.copy()
    if offline:
        env.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    with tempfile.TemporaryFile() as log:
        with subprocess.Popen(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                              stdout=log, stderr=subprocess.STDOUT) as child:
            while child.poll() is None:
                if session.cancelled.wait(0.2):
                    child.kill()
                    raise Cancelled()
        if child.returncode:
            log.seek(max(0, log.tell() - 8192))
            tail = log.read().lower()
            if b"out of memory" in tail:
                raise EngineFailure("OOM", "ProPainterX out of memory")
            if b"floatingpointerror" in tail:
                raise EngineFailure("ENGINE_CRASH", "ProPainterX produced invalid pixel values")
            if b"modulenotfounderror" in tail or b"importerror" in tail:
                raise EngineFailure("UNSUPPORTED", "ProPainterX dependencies unavailable")
            if b"urlerror" in tail or b"httperror" in tail or b"filenotfounderror" in tail:
                raise EngineFailure("MODEL_MISSING", "ProPainterX model unavailable")
            raise EngineFailure("ENGINE_CRASH", f"ProPainterX exited with {child.returncode}")


def inpaint(session, batch, p, model, directory):
    import cv2
    import numpy as np

    union = np.maximum.reduce([mask for _, mask in batch])
    x, y, w, h = cv2.boundingRect(union)
    if not w:
        return
    pad = p["crop_padding"]
    roi = np.s_[max(0, y-pad):y+h+pad, max(0, x-pad):x+w+pad]
    if p["dry_run_inpaint"]:
        for rgb, mask in batch:
            check_cancel(session)
            if mask.any():
                crop, active = rgb[roi], mask[roi]
                result = cv2.inpaint(crop, active, 3, cv2.INPAINT_TELEA)
                np.copyto(crop, result, where=active[..., None] != 0)
        return

    script, weights = model
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        work = Path(tmp).resolve()
        frames, masks = work / "input", work / "masks"
        frames.mkdir()
        masks.mkdir()
        # The upstream CLI looks up weights relative to cwd and downloads missing files.
        (work / "weights").mkdir()
        for name, expected in WEIGHTS.items():
            target = work / "weights" / name
            try:
                os.link(weights / name, target)
            except OSError:
                shutil.copyfile(weights / name, target)
            if not valid_weight(target, expected):
                raise EngineFailure("MODEL_MISSING", f"invalid staged weight: {name}")
        for index in range(max(2, len(batch))):
            check_cancel(session)
            rgb, mask = batch[min(index, len(batch)-1)]
            crop = rgb[roi]
            height, width = crop.shape[:2]
            # RAFT needs a pyramid with a non-degenerate coarsest level.
            bottom = max(128-height, -height % 8)
            right = max(128-width, -width % 8)
            image = cv2.copyMakeBorder(crop[:, :, ::-1], 0, bottom, 0, right, cv2.BORDER_REPLICATE)
            active = cv2.copyMakeBorder(mask[roi], 0, bottom, 0, right, cv2.BORDER_CONSTANT)
            name = f"{index:06}.png"
            if not cv2.imwrite(str(frames / name), image) or not cv2.imwrite(str(masks / name), active):
                raise EngineFailure("ENGINE_CRASH", "cannot stage ProPainterX frames")
        args = [sys.executable, str(script), "-i", str(frames), "-m", str(masks), "-o", str(work / "out"),
                "--flow_model", "raft", "--save_frames", "--mask_dilation", "0"]
        apple = os.getenv("HINOMO_COMPUTE_BACKEND") == "apple_mps"
        if apple:
            args[1:1] = ["-I", "-B", str(Path(__file__).resolve().parent / "macos-arm64" / "frames.py")]
        for key in ("neighbor_length", "ref_stride", "subvideo_length", "raft_iter"):
            args.extend(["--" + key, str(p[key])])
        # MPS autocast can yield non-finite predictions. Older saved jobs may
        # still request FP16, so enforce full precision at the CLI boundary too.
        if apple or not p["fp16"]:
            args.append("--no-fp16")
        run_cli(session, args, work, True)
        for index, (rgb, mask) in enumerate(batch):
            result = cv2.imread(str(work / "out" / "input" / "frames" / f"{index:04}.png"))
            if result is None or result.shape != image.shape:
                raise EngineFailure("ENGINE_CRASH", "invalid ProPainterX output frame")
            np.copyto(rgb[roi], result[:height, :width, ::-1], where=mask[roi][..., None] != 0)


def masked_frames(session, frames, p, detector):
    cfg = p["cfg"]
    interval = cfg["sample_interval_frames"] if cfg["enabled"] else 1
    pending = []
    previous = None

    def flush(current):
        for i, (rgb, timing) in enumerate(pending):
            check_cancel(session)
            dynamic, keep = (wm.interpolate(a, b, i / len(pending), cfg)
                             for a, b in zip(previous, current))
            mask = wm.render_mask(rgb.shape[1], rgb.shape[0], p["static"], dynamic,
                                  p["zones"], cfg, p["mask_dilation"], keep)
            yield (rgb, mask), timing

    index = 0
    for frame, timing in frames:
        check_cancel(session)
        rgb = frame.to_ndarray(format="rgb24").copy()
        if index % interval == 0:
            current = wm.select(detector(index, rgb), cfg, p["zones"])
            yield from flush(current)
            previous = current
            pending.clear()
        pending.append((rgb, timing))
        index += 1
    if len(pending) > 1:
        last = pending.pop()
        current = wm.select(detector(index-1, last[0]), cfg, p["zones"])
        yield from flush(current)
        previous = current
        pending = [last]
    yield from flush(previous)


def encode(session, path, output, clip, p, model, detector):
    import av

    try:
        source = av.open(str(path))
    except (av.error.FFmpegError, OSError) as exc:
        raise EngineFailure("INVALID_INPUT", "cannot open video") from exc
    with source:
        require(source.streams.video, "video stream")
        stream = source.streams.video[0]
        rate = stream.average_rate or stream.guessed_rate
        require(rate and rate > 0, "frame rate")
        duration = (clip["end_ms"]-clip["start_ms"])/1000 if clip else (source.duration or 0)/1e6
        total = max(1, math.ceil(duration * rate) if clip else stream.frames or math.ceil(duration * rate))
        session.progress(0, total, "detect masks")
        codec = CODECS[output.suffix.lower()]
        with av.open(str(output), "w") as sink:
            video = sink.add_stream(codec, rate=rate)
            context = video.codec_context
            context.width, context.height = stream.codec_context.width, stream.codec_context.height
            context.pix_fmt = "bgr0" if codec == "ffv1" else "rgb24"
            if codec == "libx264rgb":
                context.options = {"crf": "0"}
            writer = sdk.VideoWriter(sink, video, rate, codec == "ffv1")
            frames = masked_frames(session, writer.decode(source, stream, clip), p, detector)
            done = 0
            while batch := list(islice(frames, p["subvideo_length"])):
                inpaint(session, [pair for pair, _ in batch], p, model, output.parent)
                for (rgb, _), timing in batch:
                    check_cancel(session)
                    frame = av.VideoFrame.from_ndarray(rgb, format="rgb24")
                    writer.write(frame, timing)
                    done += 1
                session.progress(done, max(done, total), "inpaint chunk")
            require(done, "empty clip")
            writer.finish()
        session.progress(done, done, "inpaint complete")


def main():
    session = hinomo_ipc.EngineSession()
    try:
        spec = session.receive_run()
    except (EOFError, ValueError):
        return 2
    session.emit("ready")
    try:
        source, output, p = parse_request(spec)
        model = None if p["dry_run_inpaint"] else prepare_model(session, p)
        detector = wm.make_detector(p["cfg"], private_mode=spec["private_mode"],
                                    allow_download=not p["offline"] and os.getenv("HINOMO_PROPAINTERX_ACCEPTED") == "1")
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
            staged = Path(tmp) / output.name
            encode(session, source, staged, spec.get("clip_range"), p, model, detector)
            check_cancel(session)
            staged.rename(output)
        session.result(output)
        return 0
    except Cancelled:
        session.emit("cancelled")
        return 0
    except EngineFailure as exc:
        session.error(exc.code, str(exc))
    except ImportError:
        session.error("UNSUPPORTED", "video dependencies unavailable")
    except Exception as exc:
        if isinstance(exc, MemoryError) or "out of memory" in str(exc).lower():
            session.error("OOM", "out of memory during inpainting")
        elif type(exc).__name__ == "InvalidDataError":
            session.error("INVALID_INPUT", "corrupt video")
        else:
            session.error("ENGINE_CRASH", f"unexpected {type(exc).__name__}")
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
