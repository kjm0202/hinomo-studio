"""Local, frame-wise Diffusers compatibility mode. The video DiffuEraser pipeline is separate."""

import json
import os
from itertools import chain

from apple_mps import require_mps


_SD = "StableDiffusionInpaintPipeline"
_XL = "StableDiffusionXLInpaintPipeline"
_COMPONENTS = {
    "unet": ("diffusers", ("UNet2DConditionModel",)),
    "vae": ("diffusers", ("AutoencoderKL",)),
    "scheduler": ("diffusers", (
        "DDIMScheduler", "PNDMScheduler", "EulerDiscreteScheduler", "EulerAncestralDiscreteScheduler",
        "DPMSolverMultistepScheduler", "UniPCMultistepScheduler", "LCMScheduler",
    )),
    "text_encoder": ("transformers", ("CLIPTextModel",)),
    "text_encoder_2": ("transformers", ("CLIPTextModelWithProjection",)),
    "tokenizer": ("transformers", ("CLIPTokenizer", "CLIPTokenizerFast")),
    "tokenizer_2": ("transformers", ("CLIPTokenizer", "CLIPTokenizerFast")),
    "feature_extractor": ("transformers", ("CLIPImageProcessor", "CLIPFeatureExtractor")),
    "safety_checker": ("stable_diffusion", ("StableDiffusionSafetyChecker",)),
    "image_encoder": ("transformers", ("CLIPVisionModelWithProjection",)),
}
_METADATA = {
    "_class_name", "_diffusers_version", "_name_or_path", "requires_safety_checker",
    "force_zeros_for_empty_prompt", "requires_aesthetics_score",
}
_WEIGHT_STEMS = {
    "unet": "diffusion_pytorch_model", "vae": "diffusion_pytorch_model",
    "text_encoder": "model", "text_encoder_2": "model", "safety_checker": "model", "image_encoder": "model",
}


def _check_files(root, failure):
    # Do not resolve a user-selected path before checking its ancestors for links.
    if not root.is_absolute() or ".." in root.parts or any(p.is_symlink() for p in (root, *root.parents)):
        raise failure("MODEL_MISSING", "Expected an absolute, unlinked local model directory")
    if not root.is_dir():
        raise failure("MODEL_MISSING", "Local inpainting model directory not found")
    if any((root / name).is_dir() for name in ("brushnet", "unet_main", "diffuEraser/brushnet")):
        raise failure("UNSUPPORTED", "The original DiffuEraser video pipeline requires BrushNet and a ProPainter prior")
    if not (root / "model_index.json").is_file():
        raise failure("MODEL_MISSING", "A local model_index.json is required")
    pending = [root]
    while pending:
        for path in pending.pop().iterdir():
            if path.is_symlink():
                raise failure("MODEL_MISSING", "Linked model files are unsupported")
            if path.is_dir():
                pending.append(path)
                continue
            # Shard indices and PEFT adapters can redirect a loader to files outside this folder.
            name = path.name.lower()
            if not path.is_file() or ".index." in name or name == "adapter_config.json" or (
                path.suffix.lower() not in {".safetensors", ".txt", ".json", ".md"}
                and name not in {".gitattributes", ".ds_store"}
            ):
                raise failure("MODEL_MISSING", "Expected a weights-only folder with unsharded safetensors")
            if name in ("config.json", "tokenizer_config.json"):
                config = json.loads(path.read_text(encoding="utf-8"))
                if not isinstance(config, dict) or {"auto_map", "configuration_files", "kernel_config"} & config.keys():
                    raise failure("UNSUPPORTED", "Custom component loaders are unsupported")


def _pipeline_spec(root, failure):
    _check_files(root, failure)
    index = json.loads((root / "model_index.json").read_text(encoding="utf-8"))
    if not isinstance(index, dict) or index.get("_class_name") not in (_SD, _XL):
        raise failure("UNSUPPORTED", "Select a built-in Stable Diffusion image inpainting pipeline")
    required = {"unet", "vae", "text_encoder", "tokenizer", "scheduler"}
    if index["_class_name"] == _XL:
        required.update(("text_encoder_2", "tokenizer_2"))
    if not required.issubset(index):
        raise failure("MODEL_MISSING", "Incomplete image inpainting model index")
    variant = None
    for name, entry in index.items():
        if name in _METADATA and type(entry) in (str, bool):
            continue
        if name not in _COMPONENTS:
            raise failure("UNSUPPORTED", "Unknown pipeline component or metadata")
        if name not in required and entry == [None, None]:
            continue
        library, classes = _COMPONENTS[name]
        if not isinstance(entry, list) or len(entry) != 2 or entry[0] != library or entry[1] not in classes:
            raise failure("UNSUPPORTED", "Custom pipeline components are unsupported")
        component = root / name
        if not component.is_dir():
            raise failure("MODEL_MISSING", f"Missing local {name} directory")
        if name in _WEIGHT_STEMS:
            stem = _WEIGHT_STEMS[name]
            weights = component / f"{stem}.fp16.safetensors"
            if weights.is_file():
                variant = "fp16"
            else:
                weights = component / f"{stem}.safetensors"
            if not weights.is_file() or not weights.stat().st_size:
                raise failure("MODEL_MISSING", f"Missing local {name} safetensors")
    return index["_class_name"], variant


def load_pipeline(root, requested, failure, is_oom):
    # Each Engine runs in its own process. Set these before importing the Hub
    # libraries, even outside private mode. This adapter never downloads weights.
    os.environ.update(HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1",
                      HF_HUB_DISABLE_IMPLICIT_TOKEN="1", USE_HUB_KERNELS="0")
    try:
        name, variant = _pipeline_spec(root, failure)
        import torch
        device = require_mps(torch, requested, failure)
        import diffusers

        cls = diffusers.StableDiffusionInpaintPipeline if name == _SD else diffusers.StableDiffusionXLInpaintPipeline
        pipe = cls.from_pretrained(
            str(root), torch_dtype=torch.float16, variant=variant, local_files_only=True,
            trust_remote_code=False, use_safetensors=True,
        ).to(device)
        # Reject partial placement as well as an entirely CPU-backed pipeline.
        for component in pipe.components.values():
            if isinstance(component, torch.nn.Module):
                tensors = chain(component.parameters(), component.buffers())
                if any(t.device.type != "mps" for t in tensors):
                    raise failure("UNSUPPORTED", "Inpainting model did not fully load on Apple MPS")
        pipe.enable_attention_slicing()
        pipe.set_progress_bar_config(disable=True)
        return torch, pipe
    except (failure, NotImplementedError):
        raise
    except ImportError as error:
        raise failure("UNSUPPORTED", "Required Mac Diffusers package unavailable") from error
    except Exception as error:
        if is_oom(error):
            raise
        raise failure("MODEL_MISSING", f"Could not load local inpainting model ({type(error).__name__})") from error
