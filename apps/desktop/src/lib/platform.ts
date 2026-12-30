import type { EngineCatalogItem, FfmpegStatus, VideoCodec } from "./types";

export const macEnabled = { watermark_removal: false, mosaic_restoration: true, upscaling: false };
export const defaultEnabled = { watermark_removal: true, mosaic_restoration: false, upscaling: false };
export const macStageHints = {
  watermark_removal: "macMask",
  mosaic_restoration: "macMosaic",
  upscaling: "macUpscale",
} as const;

export function isMacBackend(engines: EngineCatalogItem[], ffmpeg: FfmpegStatus | null) {
  return ffmpeg?.video_backend === "video_toolbox" ||
    engines.some(engine => engine.compute_backend === "apple_mps");
}

export function needsMacH264(id: string) {
  return id === "mosaic-kukkiri-kiyo-v4" || id === "mosaic-kukkiri-kiyo-ltx-v12";
}

export function isMacDiffu(engine?: EngineCatalogItem | null) {
  return engine?.compute_backend === "apple_mps" && engine.id === "watermark-diffueraser";
}

export function macMemoryWarning(engine?: EngineCatalogItem) {
  if (engine?.unavailable_reason !== "insufficient_unified_memory") return null;
  return engine.id === "upscale-seedvr2-7b" ? "macSeed7Blocked" as const : "macLtxBlocked" as const;
}

export function macExperimentHint(engine: EngineCatalogItem) {
  if (isMacDiffu(engine)) return "macDiffuWarning";
  if (engine.compute_backend !== "apple_mps") return null;
  const blocked = macMemoryWarning(engine);
  if (blocked) return blocked;
  if (engine.id === "mosaic-kukkiri-kiyo-ltx-v12") return "macLtxRequirements";
  if (engine.id === "upscale-seedvr2-7b") return "macSeed7Requirements";
  return null;
}

export function exportCodecs(mac: boolean, status: FfmpegStatus | null): VideoCodec[] {
  if (!mac) return ["hevc", "av1", "h264"];
  if (!status?.available || status.video_backend !== "video_toolbox") return [];
  return (["h264", "hevc"] as const).filter(codec => status.supported_codecs?.includes(codec));
}

export function macVideoError(status: FfmpegStatus | null, engines: EngineCatalogItem[], needsH264: boolean, hasVideo = true) {
  const blocked = macMemoryWarning(engines.find(e => e.unavailable_reason === "insufficient_unified_memory"));
  if (blocked) return blocked;
  if (engines.some(e => e.unavailable_reason === "missing_resources")) return "macResources" as const;
  if (engines.some(e => e.unavailable_reason === "metal_unavailable")) return "macMetalMissing" as const;
  if (!hasVideo) return null;
  if (!status?.available) return "macFfmpeg" as const;
  const codecs = exportCodecs(true, status);
  if (!codecs.length) return "macNoEncoder" as const;
  if (needsH264 && !codecs.includes("h264")) return "macVideoMissing" as const;
  return null;
}
