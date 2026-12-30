import type {
  EngineCatalogItem, HardwareTierInfo, MediaInfo, MosaicEngineId, MosaicSensitivity,
  SystemResourcesInfo, UpscaleEngineId, VideoStageInput, WatermarkEngineId,
} from "./types.ts";

// The scheduler probes the actual input again at launch, including checkpoints.
export function seedOffloadMinimum(
  limits: EngineCatalogItem["seedvr2_offload"],
  media: Pick<MediaInfo, "width" | "height"> | null,
  settings: Pick<Extract<VideoStageInput, { stage: "upscaling" }>, "precision" | "batch_size" | "dry_run_upscale"> &
    { scale: number | null },
) {
  if (!limits || !media || media.width <= 0 || media.height <= 0 ||
      settings.dry_run_upscale || settings.precision !== "fp8" || settings.batch_size !== 1 ||
      (settings.scale !== 2 && settings.scale !== 4)) return undefined;
  return media.width * media.height * settings.scale ** 2 <= limits.max_output_pixels
    ? limits.min_free_mb : undefined;
}

export function painterPreset(info: Pick<HardwareTierInfo, "tier" | "recommended_params"> | null) {
  const preset = info?.recommended_params["watermark-propainterx"];
  const low = info?.tier === "gb8" || info?.tier === "below8_gb";
  const mid = info?.tier === "gb12";
  return {
    neighbor_length: typeof preset?.neighbor_length === "number" ? preset.neighbor_length : low ? 6 : mid ? 8 : 10,
    subvideo_length: typeof preset?.subvideo_length === "number" ? preset.subvideo_length : low ? 40 : mid ? 60 : 80,
    crop_padding: typeof preset?.crop_padding === "number" ? preset.crop_padding : low ? 32 : 64,
  };
}

export type PresetGoal = "fast" | "balanced" | "max_quality";

interface Preset {
  mosaic: MosaicEngineId;
  mosaicSensitivity: MosaicSensitivity;
  watermark: WatermarkEngineId;
  upscale: UpscaleEngineId;
  tile: number;
  batch: number;
  blocks: number;
}

type EnginePreset = Omit<Preset, "mosaicSensitivity">;

const compact: EnginePreset = {
  mosaic: "mosaic-kukkiri-kiyo-v4",
  watermark: "watermark-lama",
  upscale: "upscale-tspan",
  tile: 256,
  batch: 1,
  blocks: 0,
};
const fast: EnginePreset = { ...compact, tile: 512 };
const balanced: EnginePreset = { ...fast, upscale: "upscale-flashvsr-plus" };
const quality: EnginePreset = { ...balanced, upscale: "upscale-seedvr2-3b", batch: 5, blocks: 16 };
const maximum: EnginePreset = {
  ...quality,
  mosaic: "mosaic-kukkiri-kiyo-ltx-v12",
  watermark: "watermark-diffueraser",
};

const fallback = { fast: compact, balanced: fast, max_quality: balanced };

const matrix: Record<PresetGoal, EnginePreset>[] = [
  { fast: compact, balanced: compact, max_quality: compact },
  { fast, balanced, max_quality: { ...quality, batch: 1 } },
  {
    fast: balanced,
    balanced: quality,
    max_quality: { ...quality, watermark: "watermark-diffueraser" },
  },
  { fast: balanced, balanced: quality, max_quality: maximum },
  { fast: balanced, balanced: quality, max_quality: { ...maximum, upscale: "upscale-seedvr2-7b", blocks: 8 } },
];

export function recommendPreset(resources: SystemResourcesInfo, goal: PresetGoal): Preset {
  const vram = resources.total_vram_mb;
  const ram = resources.total_ram_gb;
  const row =
    vram < 8192 || ram < 16
      ? 0
      : vram < 12288 || ram < 24
        ? 1
        : vram < 15360
          ? 2
          : vram >= 20480 && ram >= 30 ? 4 : 3;
  const preset = resources.detected ? matrix[row][goal] : fallback[goal];
  const mosaicSensitivity = goal === "fast" ? "low" : goal === "balanced" ? "medium" : "high";
  return { ...preset, mosaicSensitivity };
}
