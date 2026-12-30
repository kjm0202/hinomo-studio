import type { NormalizedMaskRegion, VideoStage } from "../../lib/types";
import type { detectionDefaults, detectionInput } from "../../lib/watermarkDetection";

export function isValidFourNPlusOne(value: number): boolean {
  return Number.isInteger(value) && value >= 1 && (value - 1) % 4 === 0;
}

export function jobBadgeVariant(
  state: string
): "info" | "success" | "error" | "warning" | "neutral" {
  switch (state) {
    case "running":
      return "info";
    case "completed":
      return "success";
    case "failed":
      return "error";
    case "cancelled":
    case "interrupted":
      return "warning";
    default:
      return "neutral";
  }
}

export function runDisabled(isProbing: boolean, isSubmittingJob: boolean) {
  return isProbing || isSubmittingJob;
}

export function previewButtonState(
  isRunningPreview: boolean, hasRunningJob: boolean, needsVideoStage: boolean,
  blockReason?: "macLtxBlocked" | "macSeed7Blocked" | "macCheckingEngines" | "macEngineCheckFailed",
) {
  if (blockReason) return { disabled: true, reason: blockReason };
  return {
    disabled: isRunningPreview || hasRunningJob || needsVideoStage,
    reason: hasRunningJob ? "busy" as const : needsVideoStage ? "noPreviewVideo" as const : undefined,
  };
}

export function pipelineError({
  useClipRange, durationMs, activeStageOrder, subtitleEnabled, watermarkEnabled, isPainter,
  detection, autoDetect, keepZones, maskRegions, clipStartMs, clipEndMs,
}: {
  useClipRange: boolean;
  durationMs: number;
  activeStageOrder: VideoStage[];
  subtitleEnabled: boolean;
  watermarkEnabled: boolean;
  isPainter: boolean;
  detection: typeof detectionDefaults;
  autoDetect: ReturnType<typeof detectionInput>;
  keepZones: NormalizedMaskRegion[];
  maskRegions: NormalizedMaskRegion[];
  clipStartMs: number | null;
  clipEndMs: number | null;
}) {
  return useClipRange && !durationMs ? "probeClip"
    : !activeStageOrder.length && !subtitleEnabled ? "noStage"
    : watermarkEnabled && isPainter && detection.enabled && !autoDetect
      ? (detection.backend === "ocr" ? "ocrTargets" : "autoTargets")
    : watermarkEnabled && !isPainter && keepZones.length ? "needsPainter"
    : watermarkEnabled && !maskRegions.length && !(isPainter && detection.enabled) ? "noMask"
    : useClipRange && (clipStartMs === null || clipEndMs === null || clipEndMs <= clipStartMs) ? "invalidRange"
    : null;
}
