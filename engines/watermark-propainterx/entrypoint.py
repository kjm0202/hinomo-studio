"""IPC v1. Opt-in non-commercial ProPainterX (S-Lab License 1.0).

HINOMO_PROPAINTERX_DIR points to a trusted Zarxrax/ProPainterX checkout.
model_path selects a weights directory or its parent, never executable code.
"""

import sys
from pathlib import Path

REVISION = "2db605d5e84c879ef2e7c69f4908d90795ee9b97"


def optimize_raft(raft, torch):
    """Only the final high-resolution prediction is consumed in test mode."""
    from RAFT.corr import CorrBlock
    from RAFT.utils.utils import bilinear_sampler

    original = raft.forward
    update = raft.update_block

    def forward(image1, image2, iters=12, flow_init=None, test_mode=True):
        if (not test_mode or raft.training or flow_init is not None or iters < 1
                or raft.args.mixed_precision or raft.args.alternate_corr or raft.args.small):
            return original(image1, image2, iters, flow_init, test_mode)
        first = image1.contiguous()
        features = raft.fnet([first, image2.contiguous()])
        radius = raft.args.corr_radius
        pyramid = CorrBlock(*features, radius=radius).corr_pyramid
        state, context = raft.cnet(first).split([raft.hidden_dim, raft.context_dim], dim=1)
        state, context = state.tanh(), context.relu()
        origin, points = raft.initialize_flow(first)

        # Keep the exact ij ordering and sampling arithmetic of CorrBlock.
        # The neighbourhood offsets are identical for every level and step.
        axis = torch.linspace(-radius, radius, 2 * radius + 1, device=first.device)
        offsets = torch.stack(torch.meshgrid(axis, axis, indexing="ij"), -1)
        batch, _, height, width = origin.shape
        for _ in range(iters):
            center = points.permute(0, 2, 3, 1).reshape(-1, 1, 1, 2)
            levels = [bilinear_sampler(volume, center / (2 ** i) + offsets)
                      .view(batch, height, width, -1) for i, volume in enumerate(pyramid)]
            corr = torch.cat(levels, -1).permute(0, 3, 1, 2).contiguous()
            motion = update.encoder(points - origin, corr)
            state = update.gru(state, torch.cat((context, motion), dim=1))
            points = points + update.flow_head(state)
        flow = points - origin
        return flow, raft.upsample_flow(flow, 0.25 * update.mask(state))

    raft.forward = forward


def optimize_attention(model, torch):
    """Gather only the keys and values actually read by each attention branch."""
    import torch.nn.functional as F
    from model.modules.sparse_transformer import window_partition

    def install(layer):
        original = layer.forward
        wh, ww = layer.window_size
        heads = layer.n_head
        spatial = None
        shape = None

        def forward(x, mask=None, T_ind=None, attn_mask=None):
            nonlocal spatial, shape
            if (layer.training or x.size(0) != 1 or mask is None or T_ind is None
                    or attn_mask is not None or not layer.pooling_token):
                return original(x, mask, T_ind, attn_mask)
            _, t, h, w, channels = x.shape
            depth = channels // heads
            pad = (0, 0, 0, (-w) % ww, 0, (-h) % wh)
            if pad[3] or pad[5]:
                x, mask = F.pad(x, pad), F.pad(mask, pad)
            height, width = x.shape[2:4]
            rows, cols = height // wh, width // ww
            windows = rows * cols
            area = wh * ww

            # Use the upstream window order, including corner roll direction.
            # Retain only the latest geometry, never frame or mask data.
            if shape != (height, width, x.device):
                grid = torch.arange(height * width, device=x.device).view(height, width)

                def partition(indices):
                    return indices.view(rows, wh, cols, ww).transpose(1, 2).reshape(windows, area)

                dy, dx = layer.expand_size
                shifted = [partition(grid.roll((y, z), (0, 1)))
                           for y in (-dy, dy) for z in (-dx, dx)]
                border = torch.cat(shifted, 1).index_select(1, layer.valid_ind_rolled)
                spatial = torch.cat((partition(grid), border), 1)
                shape = (height, width, x.device)

            q, k, v = layer.qkv(x).chunk(3, dim=-1)

            def split(tokens):
                return window_partition(tokens.contiguous(), layer.window_size, heads).view(
                    windows, heads, t, area, depth)

            queries = split(q)
            output = torch.empty_like(queries)
            active = layer.max_pool(mask.view(-1, height, width)).sum(0).flatten()
            selected = active.nonzero().flatten()
            other = (active == 0).nonzero().flatten()
            if selected.numel():
                frames = T_ind.flatten().to(x.device)
                positions = spatial.index_select(0, selected)
                pool = layer.pool_layer(x.view(t, height, width, channels).permute(0, 3, 1, 2))
                bias = layer.qkv.bias
                pooled = F.linear(pool.permute(0, 2, 3, 1).unsqueeze(0),
                                  layer.qkv.weight[channels:], None if bias is None else bias[channels:])

                def gather(tokens, global_tokens):
                    # Preserve time-major order and the original sequence of
                    # local, shifted and pooled tokens within each frame.
                    local = tokens.reshape(t, height * width, channels)[frames[:, None, None], positions]
                    shared = global_tokens.reshape(t, -1, channels)[frames, None].expand(-1, len(selected), -1, -1)
                    combined = torch.cat((local, shared), 2).view(len(frames), len(selected), -1, heads, depth)
                    return combined.permute(1, 3, 0, 2, 4).contiguous().flatten(2, 3)

                pk, pv = pooled.chunk(2, -1)
                result = F.scaled_dot_product_attention(queries[selected].flatten(2, 3),
                                                       gather(k, pk), gather(v, pv))
                output[selected] = result.view(-1, heads, t, area, depth)
            if other.numel():
                output[other] = F.scaled_dot_product_attention(queries[other], split(k)[other], split(v)[other])
            result = output.view(rows, cols, heads, t, wh, ww, depth).permute(3, 0, 4, 1, 5, 2, 6)
            result = result.contiguous().view(1, t, height, width, channels)
            return layer.proj_drop(layer.proj(result[:, :, :h, :w]))

        layer.forward = forward

    for block in model.transformers.transformer:
        install(block.attention)


def optimize_flow_completion(model, torch):
    """Fold only the verified dilated kernels of the pinned completion net."""
    import torch.nn.functional as F

    def install(layer):
        original = layer.forward

        def forward(x):
            if layer.training or not torch.is_autocast_enabled():
                return original(x)
            if layer.kernel_size == (3, 1, 1):
                # Treat H*W as one dimension; the filter only moves in time.
                result = F.conv2d(x.flatten(3), layer.weight.squeeze(-1), layer.bias,
                                  padding=layer.padding[:2], dilation=layer.dilation[:2])
                return result.view_as(x)
            # These kernels have no temporal extent. Keep every frame and
            # channel separate and preserve the spatial dilation and padding.
            b, c, t, h, w = x.shape
            frames = x.transpose(1, 2).reshape(b * t, c, h, w).contiguous()
            result = F.conv2d(frames, layer.weight.squeeze(2), layer.bias,
                              padding=layer.padding[1:], dilation=layer.dilation[1:])
            return result.view(b, t, c, h, w).transpose(1, 2).contiguous()

        layer.forward = forward

    for layer in model.mid_dilation:
        if (isinstance(layer, torch.nn.Conv3d) and layer.kernel_size == (1, 3, 3)
                and layer.dilation in ((1, 2, 2), (1, 3, 3))):
            install(layer)

    for encoder in (model.encoder1, model.encoder2):
        for layer in encoder.modules():
            if (isinstance(layer, torch.nn.Conv3d) and layer.kernel_size == (3, 1, 1)
                    and layer.dilation == (2, 1, 1)):
                install(layer)


def reuse_models(torch=None):
    """Cache only the three constructors in the per-video CLI subprocess."""
    from model.modules import flow_comp_raft
    from model import recurrent_flow_completion, propainter

    models = {}

    def install(module, name):
        constructor = getattr(module, name)
        previous = None

        def build(*args, **kwargs):
            nonlocal previous
            if previous == (args, kwargs):
                # Upstream progress messages only run in the constructors.
                print(f"HINOMO_REUSE={name}", flush=True)
                return models[name]
            # InpaintGenerator.__init__ uses super(InpaintGenerator, self).
            # Its global must resolve to the class during construction.
            setattr(module, name, constructor)
            try:
                print(f"HINOMO_MODEL_LOAD={name}", flush=True)
                models[name] = constructor(*args, **kwargs)
                if torch is not None:
                    if name == "RAFT_bi":
                        optimize_raft(models[name].fix_raft, torch)
                    elif name == "RecurrentFlowCompleteNet":
                        optimize_flow_completion(models[name], torch)
                    elif name == "InpaintGenerator":
                        optimize_attention(models[name], torch)
                previous = (args, kwargs)
                return models[name]
            finally:
                setattr(module, name, build)

        setattr(module, name, build)

    install(flow_comp_raft, "RAFT_bi")
    install(recurrent_flow_completion, "RecurrentFlowCompleteNet")
    install(propainter, "InpaintGenerator")
    return models


def run_inference():
    """Run the trusted upstream CLI in its own process, without opening IPC."""
    import gc
    import json
    import os
    import runpy

    persistent = sys.argv[1] == "--worker"
    sys.argv = sys.argv[2:]
    sys.path[0] = str(Path(sys.argv[0]).parent)
    os.environ.setdefault("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")
    import torch

    hip = bool(torch.version.hip)
    if os.getenv("HINOMO_COMPUTE_BACKEND") == "rocm" and not (hip and torch.cuda.is_available()):
        raise SystemExit("HINOMO_ROCM_UNAVAILABLE")

    # The pinned model.misc version regex rejects the dotted +rocm... suffix.
    # Restrict the workaround to this import and preserve the managed source hash.
    version = torch.__version__
    try:
        if hip:
            torch.__version__ = version.partition("+")[0]
        from model.misc import get_device
    finally:
        torch.__version__ = version
    device = get_device()
    if hip and device.type != "cuda":
        raise SystemExit("HINOMO_ROCM_UNAVAILABLE")
    label = "ROCm" if hip else device.type.upper()
    print(f"HINOMO_DEVICE={label}", flush=True)
    if not persistent:
        runpy.run_path(sys.argv[0], run_name="__main__")
        return

    script = sys.argv[0]
    optimized = (hip and sys.platform == "win32" and
                 getattr(torch.cuda.get_device_properties(0), "gcnArchName", "").split(":")[0] == "gfx1030")
    models = reuse_models(torch if optimized else None)
    for line in sys.stdin.buffer:
        sys.argv = [script, *json.loads(line)]
        hook = sys.excepthook
        release = torch.cuda.empty_cache
        try:
            if optimized:
                # This isolated worker runs one video at a time. Reuse freed
                # buffers across windows and release the cache at chunk end.
                torch.cuda.empty_cache = lambda: None
            runpy.run_path(script, run_name="__main__")
        finally:
            torch.cuda.empty_cache = release
            if optimized:
                release()
        # The CLI installs a hook closing over its globals, including frames.
        sys.excepthook = hook
        generator = models.get("InpaintGenerator")
        if generator is not None:
            for layer in generator.modules():
                if hasattr(layer, "_normalizer_cache"):
                    layer._normalizer_cache.clear()
        gc.collect()
        Path("chunk.done").touch()


if __name__ == "__main__" and sys.argv[1:2] in (["--inference"], ["--worker"]):
    run_inference()
    raise SystemExit(0)

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import hinomo_ipc

import hashlib
import json
from contextlib import ExitStack
import shutil
import math
import os
import re
import subprocess
import tempfile
from fractions import Fraction
from itertools import islice

import seedvr2_runner as sdk
import watermark_detect as wm
from cli_progress import MAX_LINE_BYTES
from watermark_detect import EngineFailure, require

WEIGHTS = sdk.WEIGHT_SETS["watermark-propainterx"]
BASE_URL = "https://github.com/sczhou/ProPainter/releases/download/v0.1.0/"
CODECS = {".mkv": "ffv1", ".mp4": "libx264rgb"}


def parse_request(spec):
    source, output = Path(spec["source_media"]), Path(spec["output_path"])
    require(source.is_file() and not output.exists() and output.suffix.lower() in CODECS, "media paths")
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
        script = sdk.source_script("propainterx", REVISION,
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


def inference_status(line):
    # One pass each for optical flow, completion, propagation and transformer.
    # Estimate work from pass/iteration counts, not elapsed time or output frames.
    if line.startswith(b"Processing:"):
        return "optical flow", 0
    if line.startswith(b"Pretrained flow completion") or line == b"HINOMO_REUSE=RecurrentFlowCompleteNet":
        return "flow completion", 0.25
    if line.startswith(b"Pretrained ProPainter") or line == b"HINOMO_REUSE=InpaintGenerator":
        return "image propagation", 0.5
    match = re.match(rb"Stage (1|3b): .*?\|\s*(\d{1,6})/(\d{1,6})\s*\[", line)
    if match:
        stage, index = ("optical flow", 0) if match[1] == b"1" else ("transformer", 3)
        step, count = int(match[2]), int(match[3])
        if count and step <= count:
            return f"{stage} {step}/{count}", (index + step / count) / 4


class InferenceWorker(ExitStack):
    """One worker per video. Keep per-chunk files in separate directories."""

    def __init__(self, model, directory):
        super().__init__()
        self.script, self.weights = model
        self.directory = directory
        self.persistent = ("HINOMO_PROPAINTERX_DIR" not in os.environ
                           and self.script.parent.name == REVISION)
        self.child = None
        self.device = ""

    def _stop(self):
        if self.child.poll() is None:
            if self.persistent:
                self.child.stdin.close()
                try:
                    self.child.wait(timeout=2)
                    return
                except subprocess.TimeoutExpired:
                    pass
            self.child.kill()
        self.child.wait()

    def _start(self, args, work):
        cwd = self.directory if self.persistent else work
        (cwd / "weights").mkdir()
        for name, expected in WEIGHTS.items():
            target = cwd / "weights" / name
            try:
                os.link(self.weights / name, target)
            except OSError:
                shutil.copyfile(self.weights / name, target)
            if not valid_weight(target, expected):
                raise EngineFailure("MODEL_MISSING", f"invalid staged weight: {name}")

        env = os.environ.copy()
        env.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", PYTHONDONTWRITEBYTECODE="1")
        executable = sys.executable
        if sys.platform == "win32" and sys.prefix != sys.base_prefix:
            # Launch CPython directly with the venv redirector's environment.
            # Otherwise kill()/wait() can stop just the redirector while the
            # actual GPU process still holds temporary files open.
            base = getattr(sys, "_base_executable", None)
            if base and Path(base).is_file():
                env["__PYVENV_LAUNCHER__"] = executable
                executable = base
        command = [executable, "-u", str(Path(__file__).resolve()),
                   "--worker" if self.persistent else "--inference", str(self.script)]
        if not self.persistent:
            command.extend(args)
        log = cwd / "inference.log"
        writer = self.enter_context(log.open("wb"))
        self.reader = self.enter_context(log.open("rb"))
        self.child = self.enter_context(subprocess.Popen(
            command, cwd=cwd, env=env, stdout=writer, stderr=subprocess.STDOUT,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            stdin=subprocess.PIPE if self.persistent else subprocess.DEVNULL))
        self.callback(self._stop)

    def run(self, session, args, work, done, total, batch_size):
        reused = self.child is not None
        if not reused:
            self._start(args, work)
        child, reader = self.child, self.reader
        marker = self.directory / "chunk.done"
        if self.persistent:
            try:
                child.stdin.write((json.dumps(args) + "\n").encode())
                child.stdin.flush()
            except OSError as exc:
                raise EngineFailure("ENGINE_CRASH", "ProPainterX worker unavailable") from exc
        stage, last = ("reusing models" if reused else "loading"), None
        progress = done
        pending = b""
        while True:
            finished = child.poll() is not None
            chunk_done = self.persistent and marker.is_file()
            # A live log can stop mid-line between polls. Flush the last fragment
            # only after the worker has completed this chunk or exited.
            data = pending + reader.read()
            lines = data.splitlines()
            pending = b""
            if not (finished or chunk_done) and data and not data.endswith((b"\r", b"\n")):
                pending = lines.pop()[:MAX_LINE_BYTES]
            for line in lines:
                match = re.fullmatch(rb"HINOMO_DEVICE=(ROCm|CUDA|CPU|MPS)", line)
                if match:
                    self.device = " " + match[1].decode("ascii")
                status = inference_status(line)
                if status:
                    stage, fraction = status
                    # Reserve the chunk boundary for successful encoding.
                    partial = min(batch_size - 1, int(batch_size * fraction))
                    progress = max(progress, done + partial)
            message = f"ProPainterX{self.device} · {stage}"
            if message != last:
                session.progress(progress, total, message)
                last = message
            if finished:
                break
            if chunk_done:
                marker.unlink()
                return
            if session.cancelled.wait(0.2):
                child.kill()
                child.wait()
                raise Cancelled()
        if child.returncode or self.persistent:
            reader.seek(max(0, reader.tell() - 8192))
            tail = reader.read().lower()
            if b"hinomo_rocm_unavailable" in tail:
                raise EngineFailure("UNSUPPORTED", "ProPainterX requires a working ROCm PyTorch environment on AMD")
            if b"out of memory" in tail:
                raise EngineFailure("OOM", "ProPainterX out of memory")
            if b"modulenotfounderror" in tail or b"importerror" in tail:
                raise EngineFailure("UNSUPPORTED", "ProPainterX dependencies unavailable")
            if b"urlerror" in tail or b"httperror" in tail or b"filenotfounderror" in tail:
                raise EngineFailure("MODEL_MISSING", "ProPainterX model unavailable")
            raise EngineFailure("ENGINE_CRASH", f"ProPainterX exited with {child.returncode}")


def inpaint(session, batch, p, worker, directory, done, total):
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

    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        work = Path(tmp).resolve()
        frames, masks = work / "input", work / "masks"
        frames.mkdir()
        masks.mkdir()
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
        args = ["-i", str(frames), "-m", str(masks), "-o", str(work / "out"),
                "--flow_model", "raft", "--save_frames", "--mask_dilation", "0"]
        for key in ("neighbor_length", "ref_stride", "subvideo_length", "raft_iter"):
            args.extend(["--" + key, str(p[key])])
        if not p["fp16"]:
            args.append("--no-fp16")
        if worker.persistent:
            worker.run(session, args, work, done, total, len(batch))
        else:
            with InferenceWorker((worker.script, worker.weights), work) as single:
                single.run(session, args, work, done, total, len(batch))
        for index, (rgb, mask) in enumerate(batch):
            result = cv2.imread(str(work / "out" / "input" / "frames" / f"{index:04}.png"))
            if result is None or result.shape != image.shape:
                raise EngineFailure("ENGINE_CRASH", "invalid ProPainterX output frame")
            np.copyto(rgb[roi], result[:height, :width, ::-1], where=mask[roi][..., None] != 0)


def masked_frames(session, source, stream, clip, p, detector):
    cfg = p["cfg"]
    interval = cfg["sample_interval_frames"] if cfg["enabled"] else 1
    pending = []
    previous = None

    def flush(current):
        for i, rgb in enumerate(pending):
            check_cancel(session)
            dynamic, keep = (wm.interpolate(a, b, i / len(pending), cfg)
                             for a, b in zip(previous, current))
            yield rgb, wm.render_mask(rgb.shape[1], rgb.shape[0], p["static"], dynamic,
                                      p["zones"], cfg, p["mask_dilation"], keep)

    index = 0
    for frame in source.decode(stream):
        check_cancel(session)
        if clip:
            ms = frame.time * 1000 if frame.time is not None else clip["start_ms"]
            if ms < clip["start_ms"]:
                continue
            if ms >= clip["end_ms"]:
                break
        rgb = frame.to_ndarray(format="rgb24").copy()
        if index % interval == 0:
            current = wm.select(detector(index, rgb), cfg, p["zones"])
            yield from flush(current)
            previous = current
            pending.clear()
        pending.append(rgb)
        index += 1
    if len(pending) > 1:
        last = pending.pop()
        current = wm.select(detector(index-1, last), cfg, p["zones"])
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
    with source, ExitStack() as stack:
        worker = stack.enter_context(InferenceWorker(model, output.parent)) if model else None
        require(source.streams.video, "video stream")
        stream = source.streams.video[0]
        rate = stream.average_rate or stream.guessed_rate
        require(rate and rate > 0, "frame rate")
        duration = (clip["end_ms"]-clip["start_ms"])/1000 if clip else (source.duration or 0)/1e6
        total = max(1, math.ceil(duration * rate) if clip else stream.frames or math.ceil(duration * rate))
        session.progress(0, total, "detect masks")
        if clip:
            source.seek(clip["start_ms"] * 1000, backward=True)
        codec = CODECS[output.suffix.lower()]
        with av.open(str(output), "w") as sink:
            video = sink.add_stream(codec, rate=rate)
            video.width, video.height = stream.width, stream.height
            video.pix_fmt = "bgr0" if codec == "ffv1" else "rgb24"
            if codec == "libx264rgb":
                video.options = {"crf": "0"}
            video.time_base = Fraction(1, rate)
            frames = masked_frames(session, source, stream, clip, p, detector)
            done = 0
            while batch := list(islice(frames, p["subvideo_length"])):
                inpaint(session, batch, p, worker, output.parent, done, max(total, done + len(batch)))
                for rgb, _ in batch:
                    check_cancel(session)
                    frame = av.VideoFrame.from_ndarray(rgb, format="rgb24")
                    frame.pts, frame.time_base = done, Fraction(1, rate)
                    for packet in video.encode(frame):
                        sink.mux(packet)
                    done += 1
                session.progress(done, max(done, total), "inpaint chunk")
            require(done, "empty clip")
            for packet in video.encode(None):
                sink.mux(packet)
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
