"""Experimental Apple Silicon adapter for the isolated Lada process (IPC v1)."""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc  # Reserve stdout before importing any native libraries.

import math
import re
import tempfile
import time
from contextlib import contextmanager
from fractions import Fraction

import seedvr2_runner as video
from apple_mps import require_mps
from seedvr2_runner import EngineFailure


ENGINE_ID = "mosaic-lada-basicvsrpp"
MODEL = "basicvsrpp-v1.2"
DETECTION = "lada_mosaic_detection_model_v4_fast.pt"
RESTORATION = "lada_mosaic_restoration_model_generic_v1.2.pth"
WEIGHTS_URL = "https://huggingface.co/ladaapp/lada/resolve/bcf461d46d9a98981fc64b815df5178f42215cdf/"


def parse_request(spec):
    params = spec["params"]
    source, output = Path(spec["source_media"]), Path(spec["output_path"])
    if os.environ.get("HINOMO_COMPUTE_BACKEND") != "apple_mps":
        raise EngineFailure("UNSUPPORTED", "Lada requires the Apple MPS engine environment")
    if params.get("device", "auto") not in ("auto", "mps"):
        raise EngineFailure("UNSUPPORTED", "Lada requires Apple MPS")
    if not source.is_file() or output.exists() or output.is_symlink() or output.suffix.lower() != ".mkv":
        raise EngineFailure("INVALID_INPUT", "Lada requires a source file and a new MKV intermediate")
    if params.get("model", MODEL) != MODEL or params.get("model_path") is not None:
        raise EngineFailure("INVALID_INPUT", "Lada requires the managed BasicVSR++ v1.2 model")
    if params.get("dry_run_restore", False) is not False:
        raise EngineFailure("UNSUPPORTED", "Lada does not implement dry-run restoration")
    allow = params.get("allow_download", True)
    if type(allow) is not bool:
        raise EngineFailure("INVALID_INPUT", "allow_download must be a boolean")
    return dict(source=source.resolve(), output=output, clip_range=spec.get("clip_range"),
                model_path=None, allow_download=allow, private_mode=spec["private_mode"])


def prepare_models(session, request):
    try:
        digests = video.WEIGHT_SETS[ENGINE_ID]
        files = {name: (WEIGHTS_URL + name, digests[name]) for name in (DETECTION, RESTORATION)}
    except KeyError as error:
        raise EngineFailure("UNSUPPORTED", "Lada model manifest is incomplete") from error
    return video.prepare_weights(session, ENGINE_ID, request, files)


def _detector_classes(torch):
    # The upstream v4-fast .pt stores a segmentation network. Only permit the
    # classes used by that specific, digest-checked checkpoint.
    from ultralytics.nn.modules import block, conv, head
    from ultralytics.nn.tasks import SegmentationModel

    nn = torch.nn
    return [
        SegmentationModel, nn.Sequential, nn.ModuleList, nn.Conv2d, nn.ConvTranspose2d,
        nn.BatchNorm2d, nn.SiLU, nn.Identity, nn.Upsample, nn.MaxPool2d, head.Segment,
        conv.Conv, conv.Concat, conv.DWConv, block.DFL, block.C3k, block.C3k2, block.C2PSA,
        block.PSABlock, block.Attention, block.Proto, block.SPPF, block.Bottleneck,
    ]


def _count_forward(counts, key):
    def check(_module, inputs, _output):
        if inputs[0].device.type != "mps":
            raise EngineFailure("UNSUPPORTED", "Lada received a non-MPS model input")
        counts[key] += 1
    return check


def load_models(root, scratch):
    # One job per Python process. Configure offline operation before importing
    # Ultralytics, which otherwise performs a DNS check at import time.
    os.environ.update(
        YOLO_OFFLINE="true", YOLO_AUTOINSTALL="false", YOLO_CONFIG_DIR=str(scratch),
        MPLCONFIGDIR=str(scratch), MPLBACKEND="Agg", LADA_MODEL_WEIGHTS_DIR=str(root),
        TORCH_FORCE_WEIGHTS_ONLY_LOAD="1",
    )
    import torch
    device = require_mps(torch, "mps", EngineFailure)
    from lada.restorationpipeline import load_models as load_lada

    with torch.serialization.safe_globals(_detector_classes(torch)):
        detector, restorer, padding = load_lada(
            device=device, mosaic_restoration_model_name=MODEL,
            mosaic_restoration_model_path=str(root / RESTORATION),
            mosaic_restoration_config_path=None, mosaic_detection_model_path=str(root / DETECTION),
            fp16=False, detect_face_mosaics=False,
        )
    counts = {"detector": 0, "restorer": 0}
    for name, module in (("detector", detector.model), ("restorer", restorer.model.generator_ema)):
        if next(module.parameters()).device.type != "mps":
            raise EngineFailure("UNSUPPORTED", "Lada did not load both models on MPS")
        # Register after the detector's built-in warmup so only real batches count.
        module.register_forward_hook(_count_forward(counts, name))
    return device, detector, restorer, padding, counts


@contextmanager
def video_reader(av):
    from lada.utils import video_utils

    # PyAV 19 handles non-UTF8 tags automatically and removed metadata_errors.
    # Both upstream readers need the same seek point, including the stream origin.
    original = video_utils.VideoReader

    class Reader(original):
        def __enter__(self):
            self.container = av.open(self.file)
            return self

        def seek(self, offset_ns):
            video.seek_video(self.container, self.container.streams.video[0], Fraction(offset_ns, 1_000_000_000))

    try:
        video_utils.VideoReader = Reader
        yield
    finally:
        video_utils.VideoReader = original


def video_duration(av, meta):
    # Lada falls back to the container duration when ffprobe does not report a
    # stream duration. In Matroska this can include both a PTS offset and audio
    # extending beyond the last frame. Prefer the video track's own end time.
    if getattr(meta, "video_file", None):
        with av.open(meta.video_file) as source:
            stream = source.streams.video[0]
            if stream.duration:
                return stream.duration * stream.time_base
            if "matroska" in source.format.name:
                origin = (stream.start_time or 0) * stream.time_base
                match = re.fullmatch(r"([0-9]{1,8}):([0-5][0-9]):([0-5][0-9](?:\.[0-9]{1,9})?)",
                                     stream.metadata.get("DURATION", ""))
                if not match:
                    return None
                hours, minutes, seconds = match.groups()
                return int(hours) * 3600 + int(minutes) * 60 + Fraction(seconds) - origin
    duration = getattr(meta, "duration", None)
    if duration and math.isfinite(duration):
        return Fraction(str(duration))
    return None


def encode_frames(session, request, pipeline, av, counts):
    meta = pipeline.video_meta_data
    clip = request["clip_range"]
    start = Fraction(clip["start_ms"], 1000) if clip else 0
    end = Fraction(clip["end_ms"], 1000) if clip else math.inf
    rate = meta.video_fps_exact
    total = max(1, math.ceil((end - start) * rate) if clip else meta.frames_count)
    session.progress(0, total, "Lada MPS")
    done, last = 0, 0.0
    try:
        duration = video_duration(av, meta)
        pipeline.start(start_ns=int(start * 1_000_000_000))
        with av.open(str(request["output"]), "w") as sink:
            stream = sink.add_stream("ffv1", rate=rate)
            context = stream.codec_context
            context.width, context.height = meta.video_width, meta.video_height
            context.pix_fmt = "bgr0"
            context.options = {"level": "3", "slicecrc": "1"}
            writer = video.VideoWriter(sink, stream, rate, preserve_pts=True)
            if duration is not None:
                writer.last_end = min(end, duration)
            for item in pipeline:
                if session.cancelled.is_set():
                    return False
                if isinstance(item, Exception):
                    raise item
                if not isinstance(item, tuple):
                    raise EngineFailure("ENGINE_CRASH", "Lada worker stopped early")
                tensor, pts = item
                moment = (pts - (meta.start_pts or 0)) * meta.time_base if pts is not None else None
                if clip:
                    # Upstream seeks to a keyframe. Trim preroll and the exclusive end.
                    if pts is None:
                        raise EngineFailure("INVALID_INPUT", "Clip selection requires frame timestamps")
                    if moment < start:
                        continue
                    if moment >= end:
                        writer.last_end = end
                        break
                pixels = tensor.cpu().numpy()
                if pixels.shape != (meta.video_height, meta.video_width, 3):
                    raise EngineFailure("ENGINE_CRASH", "Lada returned an unexpected frame shape")
                frame = av.VideoFrame.from_ndarray(pixels, format="bgr24").reformat(format="bgr0")
                frame_end = min(moment + writer.period, end) if moment is not None else None
                writer.write(frame, (moment, frame_end))
                done += 1
                now = time.monotonic()
                if now - last >= 0.25:
                    session.progress(done, max(done, total), "Lada MPS")
                    last = now
            if session.cancelled.is_set():
                return False
            if not done:
                raise EngineFailure("INVALID_INPUT", "No video frames in the requested range")
            if not counts["detector"]:
                raise EngineFailure("ENGINE_CRASH", "Lada did not run the detector")
            writer.finish()
    finally:
        pipeline.stop()
    session.progress(done, done, f"Lada MPS batches (YOLO={counts['detector']}, BasicVSR++={counts['restorer']})")
    return True


def run(session, request):
    root = prepare_models(session, request)
    if session.cancelled.is_set():
        return False
    output = request["output"]
    output.parent.mkdir(parents=True, exist_ok=True)
    session.progress(0, 1, "loading Lada on Apple MPS")
    with tempfile.TemporaryDirectory(dir=output.parent, prefix=".lada-") as scratch:
        device, detector, restorer, padding, counts = load_models(root, scratch)
        if session.cancelled.is_set():
            return False
        import av
        from lada.restorationpipeline.frame_restorer import FrameRestorer
        pipeline = FrameRestorer(device, str(request["source"]), 30, MODEL, detector, restorer, padding)
        finished = False
        try:
            with video_reader(av):
                finished = encode_frames(session, request, pipeline, av, counts)
            return finished
        finally:
            if not finished:
                output.unlink(missing_ok=True)


def main():
    session = hinomo_ipc.EngineSession()
    try:
        spec = session.receive_run()
    except (EOFError, ValueError):
        return 2
    session.emit("ready")
    try:
        request = parse_request(spec)
        if run(session, request):
            session.result(request["output"])
        else:
            session.emit("cancelled")
        return 0
    except EngineFailure as error:
        session.error(error.code, str(error))
    except ImportError as error:
        session.error("UNSUPPORTED", f"Missing Lada dependency: {error.name}")
    except Exception as error:
        if video.is_out_of_memory(error):
            session.error("OOM", "Out of memory during Lada restoration")
        elif isinstance(error, NotImplementedError) or "not implemented for" in str(error).lower():
            session.error("UNSUPPORTED", "Lada requires an operation unavailable on MPS")
        else:
            session.error("ENGINE_CRASH", f"Lada failed ({type(error).__name__})")
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
