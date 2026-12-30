"""Apple Silicon helpers used only by the Mac engine adapters."""

import math
import os
from fractions import Fraction


def extract_audio_clip(av, numpy, source, clip, rate, failure):
    """Decode a half-open IPC clip, with sample zero at the requested start."""
    try:
        container = av.open(str(source))
    except (av.error.FFmpegError, OSError) as error:
        raise failure("INVALID_INPUT", "source media cannot be opened") from error
    with container:
        if not container.streams.audio:
            raise failure("INVALID_INPUT", "source media has no audio stream")
        stream = container.streams.audio[0]
        reference = container.streams.video[0] if container.streams.video else stream
        origin = (reference.start_time or 0) * reference.time_base
        start = origin + Fraction(clip["start_ms"], 1000)
        length = (clip["end_ms"] - clip["start_ms"]) * rate // 1000
        # Leave enough preroll for the decoder and the resampling filter.
        seek = start - Fraction(1, 10)
        if seek > (stream.start_time or 0) * stream.time_base:
            container.seek(math.floor(seek / stream.time_base), backward=True, stream=stream)
        resampler = av.audio.resampler.AudioResampler(format="fltp", layout="mono", rate=rate)
        chunks = []
        offset = None

        def append(frame):
            nonlocal offset
            # Matroska packet timestamps have millisecond precision. Anchor once
            # and count samples instead of re-rounding every packet boundary.
            if offset is None:
                if frame.pts is None:
                    raise failure("INVALID_INPUT", "Audio clip selection requires timestamps")
                offset = round((frame.pts * frame.time_base - start) * rate)
                if 0 < offset < length:
                    chunks.append(numpy.zeros(offset, dtype=numpy.float32))
            left, right = max(0, -offset), min(frame.samples, length - offset)
            if left < right:
                chunks.append(frame.to_ndarray()[0, left:right].astype(numpy.float32, copy=True))
            offset += frame.samples

        for frame in container.decode(stream):
            for converted in resampler.resample(frame):
                append(converted)
            if offset is not None and offset >= length:
                break
        else:
            for converted in resampler.resample(None):
                append(converted)
    if not chunks:
        raise failure("INVALID_INPUT", "no audio samples fall inside the requested range")
    return numpy.concatenate(chunks)


def require_mps(torch, requested, failure):
    if requested not in ("auto", "mps"):
        raise failure("UNSUPPORTED", "This engine requires Apple MPS on macOS")
    if not torch.backends.mps.is_available():
        raise failure("UNSUPPORTED", "Apple MPS is unavailable")
    if os.environ.get("PYTORCH_ENABLE_MPS_FALLBACK", "0") != "0":
        raise failure("UNSUPPORTED", "Disable the PyTorch CPU fallback to run on Apple MPS")
    return torch.device("mps")


def verified_weight(session, engine, name, url, request, failure):
    # Reuse the shared downloader's path, private mode, cancellation and digest checks.
    import seedvr2_runner as sdk

    policy = {
        "model_path": None,
        "allow_download": request.get("allow_download", True),
        "private_mode": request["private_mode"],
    }
    try:
        root = sdk.prepare_weights(session, engine, policy, {
            name: (url, sdk.WEIGHT_SETS[engine][name]),
        })
    except sdk.EngineFailure as error:
        raise failure(error.code, str(error)) from error
    return root / name


def load_lama(torch, numpy, weights, device):
    from simple_lama_inpainting.utils import prepare_img_and_mask

    # The upstream TorchScript archive records CUDA storage. Remap storage on load,
    # then move the entire model to Metal before running any inference.
    model = torch.jit.load(str(weights), map_location="cpu").eval().to(device)

    def inpaint(crop, mask):
        image, region = prepare_img_and_mask(crop, mask, device)
        with torch.inference_mode():
            prediction = model(image, region)
            pixels = prediction[0].permute(1, 2, 0).clamp(0, 1).mul(255).byte().cpu().numpy()
        return numpy.ascontiguousarray(pixels[:mask.shape[0], :mask.shape[1]])

    return inpaint
