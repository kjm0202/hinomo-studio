import type { HardwareTierInfo, MosaicEngineId, MosaicSensitivity, SystemResourcesInfo, UpscaleEngineId, WatermarkEngineId } from "./types.ts";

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

// The default 2x SPAN model fits a 720p frame in one pass on a 16 GB Navi 21.
// Keep the normal tile budget if other workloads are already using the card.
export function gfx1030TspanTile(info: HardwareTierInfo | null) {
  if (!info?.detected || info.total_vram_mb < 15360 || info.compute_backend !== "rocm" ||
      info.gpu_arch?.split(":")[0] !== "gfx1030") {
    return undefined;
  }
  return info.available_vram_mb >= 6144 ? 1280 : 512;
}

export function recommendPreset(resources: SystemResourcesInfo, goal: PresetGoal, gpu: HardwareTierInfo | null = null): Preset {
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
  const tile = gfx1030TspanTile(gpu);
  if (gpu?.compute_backend === "rocm" && tile && row >= 1 && resources.detected) {
    const video = goal === "max_quality" ? quality : { ...fast, tile };
    return { ...video, mosaic: preset.mosaic, mosaicSensitivity,
      watermark: goal === "fast" ? "watermark-lama" : "watermark-propainterx" };
  }
  return { ...preset, mosaicSensitivity };
}
