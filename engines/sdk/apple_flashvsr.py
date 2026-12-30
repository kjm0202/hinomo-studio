"""MPS tile inference for OpenImagingLab/FlashVSR_Plus at b515ffc6.

The pinned StreamRunner parks latents, decoder outputs and color correction on
the host. Keep the same single-step, four-latent schedule on the device.
"""

import math
from contextlib import contextmanager

import torch

from seedvr2_runner import EngineFailure


def _time_embedding(dim, position):
    # The upstream embeddings use float64, which Metal does not support.
    half = dim // 2
    exponents = torch.arange(half, device=position.device, dtype=torch.float32) / -half
    phases = position.float().reshape(-1, 1) * (10000.0 ** exponents)
    return torch.cat((phases.cos(), phases.sin()), dim=-1).to(position.dtype)


def _rope(x, shape, *, temporal_offset=0):
    from models.embeddings import rope_angles_3d

    angles = rope_angles_3d(shape, x.shape[-1], x.device, temporal_offset=temporal_offset)
    cos, sin = angles.cos(), angles.sin()
    even, odd = x.float().unflatten(-1, (-1, 2)).unbind(-1)
    pairs = torch.stack((even * cos - odd * sin, even * sin + odd * cos), dim=-1)
    return pairs.flatten(-2).to(x.dtype)


def _block_sdpa(q, k, v, *, kernel, block_mask, block_token_size):
    if kernel != "sdpa":
        raise EngineFailure("UNSUPPORTED", "FlashVSR+ on Apple MPS requires SDPA")
    # Each row of the upstream stream mask applies to an entire query window.
    # Broadcast it over that window instead of materializing the full Q x K mask.
    mask = block_mask.repeat_interleave(block_token_size, dim=-1)
    outputs = [
        torch.nn.functional.scaled_dot_product_attention(
            window, k, v, attn_mask=mask[:, :, index:index + 1]
        )
        for index, window in enumerate(q.split(block_token_size, dim=2))
    ]
    return torch.cat(outputs, dim=2)


@contextmanager
def _mps_kernels():
    # One IPC attempt per process. Scope changes to FlashVSR's imported names,
    # leaving torch and the on-disk dependency untouched.
    from models import attention, dit

    saved = dit.sinusoidal_embedding_1d, attention.apply_rope_3d, attention.run_attention
    try:
        dit.sinusoidal_embedding_1d = _time_embedding
        attention.apply_rope_3d = _rope
        attention.run_attention = _block_sdpa
        yield
    finally:
        dit.sinusoidal_embedding_1d, attention.apply_rope_3d, attention.run_attention = saved


def _denoise(pipeline, video, chunks, cancelled):
    from inference.streaming import StreamState

    config, bundle, runner = pipeline.config, pipeline.bundle, pipeline.runner
    dtype, device = runner._execution_dtype(), video.device
    context = runner._context(None, video.shape[0], device, dtype)
    timestep = bundle.scheduler.timesteps(1, device, dtype)[0]
    generator = torch.Generator(device=device).manual_seed(config.seed)
    spatial = (video.shape[-2] // 128) * (video.shape[-1] // 128)
    state = StreamState(
        attention_topk=int(spatial * spatial * config.sparse_topk_ratio) - 1,
        attention_cache_blocks=int(config.sparse_kv_ratio),
        attention_block_size=config.block_size,
        attention_cache_pin_memory=False,
        release_attention_workspaces=True,
    )
    latents = []
    with _mps_kernels():
        for index in range(chunks):
            if cancelled.is_set():
                return None
            state.chunk_index = index
            state.write_cache = index + 1 < chunks
            conditions = runner._project_lq_chunk(video, index, device=device, dtype=dtype)
            noise = runner._stream_noise_chunk(
                video, config.streaming.chunk_latents, generator=generator, device=device, dtype=dtype
            )
            prediction = bundle.denoiser.forward_stream(
                noise, timestep.expand(video.shape[0]), context, layer_conditions=conditions, state=state
            )
            latents.append(bundle.scheduler.step(prediction, timestep, noise))
    return latents


def _decode(pipeline, video, latents, cancelled):
    decoder = pipeline.bundle.decoder
    if pipeline.config.decoder.kind == "vae":
        return decoder.decode(torch.cat(latents, dim=2), stream=True).video

    # TCDecoder trims the first three frames only on its initial call.
    outputs = []
    start = 0
    for latent in latents:
        if cancelled.is_set():
            return None
        stop = start + 4 * latent.shape[2] - (3 if not start else 0)
        condition = video[:, :, start:stop].to(dtype=latent.dtype)
        decoded = decoder.module.decode_video(
            latent.transpose(1, 2), parallel=False, show_progress_bar=False, cond=condition
        )
        outputs.append(decoded.transpose(1, 2))
        start = stop
    return torch.cat(outputs, dim=2).mul_(2).sub_(1)


@torch.inference_mode()
def infer_tile(pipeline, pixels, device, cancelled):
    from inference.preprocessing import repeat_last_frame

    denoiser, decoder = pipeline.bundle.denoiser, pipeline.bundle.decoder
    if (device.type != "mps" or next(denoiser.parameters()).device.type != "mps"
            or next(decoder.module.parameters()).device.type != "mps"):
        raise EngineFailure("UNSUPPORTED", "FlashVSR+ models must be loaded on Apple MPS")
    source = pixels.to(device=device, dtype=torch.float32).div_(127.5).sub_(1)
    frames = source.shape[2]
    # One stream chunk consumes 16 projection frames after the warm-up frame.
    # It produces 13 output frames on the first chunk and 16 thereafter.
    chunks = math.ceil((frames + 3) / 16)
    video = repeat_last_frame(source, 1 + 16 * chunks)
    projection = denoiser.LQ_proj_in
    projection.clear_cache()
    decoder.reset()
    try:
        latents = _denoise(pipeline, video, chunks, cancelled)
        if latents is None or cancelled.is_set():
            return None
        result = _decode(pipeline, video, latents, cancelled)
        if result is None or cancelled.is_set():
            return None
        if result.device.type != "mps":
            raise EngineFailure("UNSUPPORTED", "FlashVSR+ returned a non-MPS tensor")
        result = result[:, :, :frames]
        if pipeline.color_corrector is not None:
            result = pipeline.color_corrector(result, source)
        return result
    except NotImplementedError as error:
        raise EngineFailure("UNSUPPORTED", "FlashVSR+ needs an operation unavailable on MPS") from error
    finally:
        projection.clear_cache()
        decoder.reset()
