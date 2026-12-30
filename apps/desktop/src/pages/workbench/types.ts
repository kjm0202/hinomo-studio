import { type SettingsTarget } from "../../lib/engineSettings";
import type { OperationSnapshot } from "../../lib/types";
import type { SchedulePowerActionInput } from "../../lib/types";
import { type CSSProperties } from "react";
import type { EngineCatalogItem, JobSummary, TermDictionary, TranslationProfileView, VideoStage } from "../../lib/types";

export const styles: Record<string, CSSProperties> = {
  contentFill: {
    height: "100%",
  },
  besideEndHandle: {
    paddingInlineEnd: "var(--spacing-2)",
  },
  drawerContent: {
    minHeight: 0,
    overflow: "auto",
    paddingInline: "var(--spacing-4)",
    paddingBlock: "var(--spacing-3)",
  },
  tabListPadding: {
    paddingTop: "var(--spacing-2)",
    paddingInline: "var(--spacing-4)",
  },
  metadataCompact: {
    gap: "var(--spacing-1) var(--spacing-3)",
  },
  editorArea: {
    overflow: "auto",
    minHeight: 0,
    padding: "var(--spacing-4)",
  },
  panelScroll: {
    padding: "var(--spacing-4)",
    minWidth: 0,
    height: "100%",
    overflow: "auto",
  },
  propertiesPanel: {
    height: "100%",
    minHeight: 0,
    overflow: "hidden",
  },
  propertiesContent: {
    flex: 1,
    minHeight: 0,
    overflow: "auto",
  },
  propertyActions: {
    flexShrink: 0,
  },
  drawerPanel: {
    flexShrink: 0,
    overflow: "hidden",
  },
};

export const DEFAULT_STAGE_ORDER: VideoStage[] = [
  "watermark_removal",
  "mosaic_restoration",
  "upscaling",
];

export const WATERMARK_ENGINE_OPTIONS = [
  { label: "ProPainterX", value: "watermark-propainterx" },
  { label: "LaMa", value: "watermark-lama" },
  { label: "DiffuEraser", value: "watermark-diffueraser" },
];

export const MOSAIC_ENGINE_OPTIONS = [
  { label: "kukkiri kiyo-v4", value: "mosaic-kukkiri-kiyo-v4" },
  {
    label: "kukkiri kiyo-ltx-v1.2 (LTX-2.5)",
    value: "mosaic-kukkiri-kiyo-ltx-v12",
  },
];

export const UPSCALE_ENGINE_OPTIONS = [
  { label: "FlashVSR+", value: "upscale-flashvsr-plus" },
  { label: "TSPAN", value: "upscale-tspan" },
  { label: "SeedVR2 3B FP8", value: "upscale-seedvr2-3b" },
  { label: "SeedVR2 7B", value: "upscale-seedvr2-7b" },
];

export const LTX_STAGED_MODE_OPTIONS = [
  { label: "Auto (VRAM/Resolution)", value: "auto" },
  { label: "Single Pass", value: "single" },
  { label: "Staged (Multi-pass)", value: "staged" },
];

export const SEEDVR2_PRECISION_OPTIONS = [
  { label: "FP8 (Recommended)", value: "fp8" },
  { label: "BF16", value: "bf16" },
  { label: "FP16", value: "fp16" },
];

export const SEEDVR2_COLOR_CORRECTION_OPTIONS = [
  { label: "LAB (Recommended)", value: "lab" },
  { label: "None", value: "none" },
];

export const SEEDVR2_BATCH_SIZE_OPTIONS = [
  { label: "1 frame (4×0+1)", value: "1" },
  { label: "5 frames (4×1+1)", value: "5" },
  { label: "9 frames (4×2+1)", value: "9" },
  { label: "13 frames (4×3+1)", value: "13" },
  { label: "17 frames (4×4+1)", value: "17" },
];

export const STT_ENGINE_OPTIONS = [
  { label: "Kotoba-Whisper (faster-whisper)", value: "stt-kotoba-whisper" },
  { label: "WhisperX (silero-vad default)", value: "stt-whisperx" },
];

export const ENGINE_LABELS: Record<string, string> = {
  "watermark-propainterx": "ProPainterX",
  "upscale-flashvsr-plus": "FlashVSR+",
  "watermark-lama": "LaMa",
  "watermark-diffueraser": "DiffuEraser",
  "mosaic-kukkiri-kiyo-v4": "kukkiri kiyo-v4",
  "mosaic-lada-basicvsrpp": "lada BasicVSR++",
  "mosaic-kukkiri-kiyo-ltx-v12": "kukkiri kiyo-ltx-v1.2 (LTX-2.5)",
  "upscale-tspan": "TSPAN",
  "upscale-seedvr2-3b": "SeedVR2 3B FP8",
  "upscale-seedvr2-7b": "SeedVR2 7B",
};

export interface WorkbenchPageProps {
  mac: boolean;
  ffmpegStatus: import("../../lib/types").FfmpegStatus | null;
  isVisible: boolean;
  operations: OperationSnapshot[];
  cancelling: ReadonlySet<string>;
  onCancelling: (id: string, pending: boolean) => void;
  engines: EngineCatalogItem[];
  enginesLoaded?: boolean;
  engineLoadFailed?: boolean;
  jobs: JobSummary[];
  translationProfiles: TranslationProfileView[];
  termDictionaries: TermDictionary[];
  privateMode: boolean;
  powerEventsReady: boolean;
  onSchedulePower: (ready: boolean, input: SchedulePowerActionInput) => Promise<boolean>;
  activityLog: string[];
  onPrivateModeChange: (value: boolean) => void;
  onJobSubmitted: (job: JobSummary) => void;
  onJobResumed: (job: JobSummary) => void;
  onRefreshJobs: () => Promise<void>;
  onOpenEngineSettings: (target?: SettingsTarget) => void;
  onAppendActivity: (message: string) => void;
}
