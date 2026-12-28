import { PrivateRecoveryBanner } from "../components/PrivateRecoveryBanner";
import { stageNames, useTranslation } from "../lib/language";
import { clampTimecode, clipTime, parseTimecode, formatTimecode } from "../lib/timecode";
import { painterPreset, recommendPreset, type PresetGoal } from "../lib/hardwarePresets";
import { readPreferences, outputDirectoryBinding, updatePreferences, saveMaskPreset, deleteMaskPreset, loadMaskPreset, sourceDirectory } from "../lib/preferences";
import { onVideoDrop, getSystemResources } from "../lib/tauriBridge";
import { approvedFor, httpsOrigin, type RemoteApproval } from "../lib/remoteApproval";
import { trackQueue, isTerminalJobState } from "../lib/jobState";
import type { SystemResourcesInfo, PowerAction, SchedulePowerActionInput } from "../lib/types";
import { detectionDefaults, detectionInput } from "../lib/watermarkDetection";
import { PainterOptions, DetectionOptions, FlashOptions, flashDefaults, painterDefaults } from "../components/StageOptions";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { Badge } from "@astryxdesign/core/Badge";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Divider } from "@astryxdesign/core/Divider";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { useMediaQuery } from "@astryxdesign/core/hooks";
import { Icon } from "@astryxdesign/core/Icon";
import {
  HStack,
  Layout,
  LayoutContent,
  LayoutPanel,
  Stack,
  StackItem,
  VStack,
} from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { MetadataList, MetadataListItem } from "@astryxdesign/core/MetadataList";
import { NumberInput } from "@astryxdesign/core/NumberInput";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { ResizeHandle, useResizable } from "@astryxdesign/core/Resizable";
import {
  SegmentedControl,
  SegmentedControlItem,
} from "@astryxdesign/core/SegmentedControl";
import { Selector } from "@astryxdesign/core/Selector";
import { Slider } from "@astryxdesign/core/Slider";
import { Switch } from "@astryxdesign/core/Switch";
import { Tab, TabList } from "@astryxdesign/core/TabList";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { useToast } from "@astryxdesign/core/Toast";
import { VisuallyHidden } from "@astryxdesign/core/VisuallyHidden";
import {
  ArrowDownIcon,
  ArrowPathIcon,
  ArrowUpIcon,
  CpuChipIcon,
  DocumentTextIcon,
  EyeIcon,
  FilmIcon,
  FolderOpenIcon,
  PlayIcon,
  ShieldCheckIcon,
  SparklesIcon,
  StopIcon,
  TrashIcon,
  WrenchScrewdriverIcon,
} from "@heroicons/react/24/outline";
import { MaskEditorCanvas, SplitCompareCanvas } from "../components/MediaCanvas";
import {
  cancelJob,
  detectHardwareTier,
  extractPreviewFrame,
  formatDurationMs,
  formatFps,
  isTauriRuntime,
  pickDirectory,
  pickVideoFile,
  probeMedia,
  resumeJob,
  runPreviewSample,
  submitJob,
} from "../lib/tauriBridge";
import type {
  EngineCatalogItem,
  HardwareTierInfo,
  JobSummary,
  LtxStagedMode,
  MediaInfo,
  MosaicEngineId,
  MosaicSensitivity,
  NormalizedMaskRegion,
  NvencCodec,
  PreviewSampleResponse,
  SeedVr2ColorCorrection,
  SeedVr2Precision,
  SttEngineId,
  SubtitleJobInput,
  TermDictionary,
  TranslationProfileView,
  TspanScale,
  UpscaleEngineId,
  VideoStage,
  VideoStageInput,
  WatermarkEngineId,
} from "../lib/types";

const styles: Record<string, CSSProperties> = {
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

const DEFAULT_STAGE_ORDER: VideoStage[] = [
  "watermark_removal",
  "mosaic_restoration",
  "upscaling",
];

const WATERMARK_ENGINE_OPTIONS = [
  { label: "ProPainterX", value: "watermark-propainterx" },
  { label: "LaMa", value: "watermark-lama" },
  { label: "DiffuEraser", value: "watermark-diffueraser" },
];

const MOSAIC_ENGINE_OPTIONS = [
  { label: "kukkiri kiyo-v4", value: "mosaic-kukkiri-kiyo-v4" },
  {
    label: "kukkiri kiyo-ltx-v1.2 (LTX-2.5)",
    value: "mosaic-kukkiri-kiyo-ltx-v12",
  },
];

const UPSCALE_ENGINE_OPTIONS = [
  { label: "FlashVSR+", value: "upscale-flashvsr-plus" },
  { label: "TSPAN", value: "upscale-tspan" },
  { label: "SeedVR2 3B FP8", value: "upscale-seedvr2-3b" },
  { label: "SeedVR2 7B", value: "upscale-seedvr2-7b" },
];

const LTX_STAGED_MODE_OPTIONS = [
  { label: "Auto (VRAM/Resolution)", value: "auto" },
  { label: "Single Pass", value: "single" },
  { label: "Staged (Multi-pass)", value: "staged" },
];

const SEEDVR2_PRECISION_OPTIONS = [
  { label: "FP8 (Recommended)", value: "fp8" },
  { label: "BF16", value: "bf16" },
  { label: "FP16", value: "fp16" },
];

const SEEDVR2_COLOR_CORRECTION_OPTIONS = [
  { label: "LAB (Recommended)", value: "lab" },
  { label: "None", value: "none" },
];

const SEEDVR2_BATCH_SIZE_OPTIONS = [
  { label: "1 frame (4×0+1)", value: "1" },
  { label: "5 frames (4×1+1)", value: "5" },
  { label: "9 frames (4×2+1)", value: "9" },
  { label: "13 frames (4×3+1)", value: "13" },
  { label: "17 frames (4×4+1)", value: "17" },
];

const STT_ENGINE_OPTIONS = [
  { label: "Kotoba-Whisper (faster-whisper)", value: "stt-kotoba-whisper" },
  { label: "WhisperX (silero-vad default)", value: "stt-whisperx" },
];

const ENGINE_LABELS: Record<string, string> = {
  "watermark-propainterx": "ProPainterX",
  "upscale-flashvsr-plus": "FlashVSR+",
  "watermark-lama": "LaMa",
  "watermark-diffueraser": "DiffuEraser",
  "mosaic-kukkiri-kiyo-v4": "kukkiri kiyo-v4",
  "mosaic-kukkiri-kiyo-ltx-v12": "kukkiri kiyo-ltx-v1.2 (LTX-2.5)",
  "upscale-tspan": "TSPAN",
  "upscale-seedvr2-3b": "SeedVR2 3B FP8",
  "upscale-seedvr2-7b": "SeedVR2 7B",
};

function isValidFourNPlusOne(value: number): boolean {
  return Number.isInteger(value) && value >= 1 && (value - 1) % 4 === 0;
}

interface WorkbenchPageProps {
  isVisible: boolean;
  engines: EngineCatalogItem[];
  enginesLoaded?: boolean;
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
  onOpenEngineSettings: () => void;
  onAppendActivity: (message: string) => void;
}

function jobBadgeVariant(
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

export default function WorkbenchPage({
  isVisible,
  engines,
  enginesLoaded = false,
  jobs,
  translationProfiles,
  termDictionaries,
  privateMode,
  powerEventsReady,
  onSchedulePower,
  activityLog,
  onPrivateModeChange,
  onJobSubmitted,
  onJobResumed,
  onRefreshJobs,
  onOpenEngineSettings,
  onAppendActivity,
}: WorkbenchPageProps) {
  const showToast = useToast();
  const toastRef = useRef(showToast);
  toastRef.current = showToast;
  const t = useTranslation();
  const [activePresetGoal, setActivePresetGoal] = useState<PresetGoal | null>(null);
  const [preferences, setPreferences] = useState(readPreferences);
  const [privateOutputDirectory, setPrivateOutputDirectory] = useState("");
  const pickerGeneration = useRef(0);
  const { sameAsSource, checkpointMode, powerAction, onlyIfAllSucceeded, maskPresets } = preferences;
  const [presetName, setPresetName] = useState("");
  const [editingKeepZones, setKeepMode] = useState(false);
  const [keepZones, setKeepZones] = useState<NormalizedMaskRegion[]>([]);
  const [detection, setDetection] = useState(detectionDefaults);
  const [painterEdits, setPainterEdits] = useState<typeof painterDefaults | null>(null);
  const [painterCrop, setPainterCrop] = useState<number | null>(null);
  const [flash, setFlash] = useState(flashDefaults);
  const [resources, setResources] = useState<SystemResourcesInfo | null>(null);
  const [batch, setBatch] = useState<string[]>([]);
  const [pendingQueue, setPendingQueue] = useState<{ ids: string[]; failed: boolean } | null>(null);
  const [startText, setStartText] = useState("00:00");
  const [endText, setEndText] = useState("00:03");
  const probeGeneration = useRef(0);
  const currentFrame = useRef<number | null>(null);
  const [frameRequest, setFrameRequest] = useState(0);
  const [powerError, setPowerError] = useState(false);
  const persist = (changes: Partial<typeof preferences>) => {
    setActivePresetGoal(null);
    try {
      setPreferences(updatePreferences(changes));
    } catch {
      showToast({ body: t("storageError"), type: "error", uniqueID: "preferences-error" });
      setPreferences(prev => ({ ...prev, ...changes }));
    }
  };
  const { value: outputDirectory, onChange: setOutputDirectory } = outputDirectoryBinding(
    privateMode, preferences.outputDirectory, privateOutputDirectory, setPrivateOutputDirectory, persist,
  );
  useEffect(() => {
    if (!privateMode) setPrivateOutputDirectory("");
    return () => { pickerGeneration.current++; };
  }, [privateMode]);
  const changePreset = (name: string, remove: boolean) => {
    try {
      const maskPresets = remove ? deleteMaskPreset(name) : saveMaskPreset({ name, maskRegions, keepZones });
      setPreferences({ ...preferences, maskPresets });
      if (!remove) setPresetName("");
    } catch {
      showToast({ body: t("storageError"), type: "error", uniqueID: "preset-error" });
    }
  };
  const changeMode = (keep: boolean) => {
    markManualEdit();
    setKeepMode(keep);
    setSelectedRegionIndex(null);
    setCenterMode("mask");
  };

  const isMobile = useMediaQuery("(max-width: 48rem)");

  const [sourcePath, setSourcePath] = useState("");

  const [mediaInfo, setMediaInfo] = useState<MediaInfo | null>(null);
  const [frameDataUrl, setFrameDataUrl] = useState<string | null>(null);
  const [frameTimestampMs, setFrameTimestampMs] = useState(0);
  const [isProbing, setIsProbing] = useState(false);
  const [isExtractingFrame, setIsExtractingFrame] = useState(false);

  const [useClipRange, setUseClipRange] = useState(false);

  const [hardwareTierInfo, setHardwareTierInfo] =
    useState<HardwareTierInfo | null>(null);
  const [stageOrder, setStageOrder] =
    useState<VideoStage[]>(DEFAULT_STAGE_ORDER);
  const [enabledStages, setEnabledStages] = useState<
    Record<VideoStage, boolean>
  >({
    watermark_removal: true,
    mosaic_restoration: false,
    upscaling: false,
  });

  const [watermarkEngineId, setWatermarkEngineId] =
    useState<WatermarkEngineId>("watermark-lama");
  const [maskRegions, setMaskRegions] = useState<NormalizedMaskRegion[]>([]);
  const autoDetect = detectionInput(detection, maskRegions.length > 0);
  const isPainter = watermarkEngineId === "watermark-propainterx";
  const keepMode = isPainter && editingKeepZones;
  const regions = keepMode ? keepZones : maskRegions;
  const setRegions = keepMode ? setKeepZones : setMaskRegions;
  const [selectedRegionIndex, setSelectedRegionIndex] = useState<number | null>(
    null
  );
  const { crop_padding: recommendedCrop, ...recommendedPainter } = painterPreset(hardwareTierInfo);
  const painter = painterEdits ?? { ...painterDefaults, ...recommendedPainter };
  const [otherCrop, setOtherCrop] = useState(64);
  const cropPadding = isPainter ? painterCrop ?? recommendedCrop : otherCrop;
  const setCropPadding = isPainter ? setPainterCrop : setOtherCrop;
  const [diffuChunkFrames, setDiffuChunkFrames] = useState(16);
  const [diffuMaxImgSize, setDiffuMaxImgSize] = useState(960);
  const [diffuInferenceSteps, setDiffuInferenceSteps] = useState(2);
  const [diffuModelPath, setDiffuModelPath] = useState("");
  const [dryRunInpaint, setDryRunInpaint] = useState(false);

  const [mosaicEngineId, setMosaicEngineId] = useState<MosaicEngineId>(
    "mosaic-kukkiri-kiyo-v4"
  );
  const [mosaicSensitivity, setMosaicSensitivity] =
    useState<MosaicSensitivity>("high");
  const [ltxStagedMode, setLtxStagedMode] = useState<LtxStagedMode>("auto");
  const [ltxStagedPasses, setLtxStagedPasses] = useState(3);
  const [mosaicSkipCheck, setMosaicSkipCheck] = useState(false);
  const [dryRunRestore, setDryRunRestore] = useState(false);

  const [upscaleEngineId, setUpscaleEngineId] =
    useState<UpscaleEngineId>("upscale-tspan");
  const [tspanScale, setTspanScale] = useState<TspanScale>(2);
  const [tspanTileSize, setTspanTileSize] = useState(512);
  const [tspanTileOverlap, setTspanTileOverlap] = useState(32);
  const [tspanModelPath, setTspanModelPath] = useState("");
  const [seedPrecision, setSeedPrecision] = useState<SeedVr2Precision>("fp8");
  const [seedColorCorrection, setSeedColorCorrection] =
    useState<SeedVr2ColorCorrection>("lab");
  const [seedEncodeTile, setSeedEncodeTile] = useState(512);
  const [seedDecodeTile, setSeedDecodeTile] = useState(512);
  const [seedVaeOverlap, setSeedVaeOverlap] = useState(64);
  const [seedBatchSize, setSeedBatchSize] = useState(5);
  const [seedBlocksToSwap, setSeedBlocksToSwap] = useState(0);
  const [seedModelPath, setSeedModelPath] = useState("");
  const [dryRunUpscale, setDryRunUpscale] = useState(false);

  const [subtitleEnabled, setSubtitleEnabled] = useState(false);
  const [sttEngineId, setSttEngineId] = useState<SttEngineId>(
    "stt-kotoba-whisper"
  );
  const [sourceLanguage, setSourceLanguage] = useState("ja");
  const [targetLanguage, setTargetLanguage] = useState("ko");
  const [dryRunStt, setDryRunStt] = useState(false);
  const [remoteProfileId, setRemoteProfileId] = useState("");
  const [localProfileId, setLocalProfileId] = useState("");
  const [localOnly, setLocalOnly] = useState(false);
  const [dictionaryName, setDictionaryName] = useState("");
  const [writeSrt, setWriteSrt] = useState(true);
  const [dualSubtitles, setDualSubtitles] = useState(false);
  const [softMux, setSoftMux] = useState(false);
  const [remoteApproval, setRemoteApproval] = useState<RemoteApproval | null>(null);
  const remoteOrigin = httpsOrigin(translationProfiles.find(p => p.id === remoteProfileId && !p.is_local)?.base_url ?? "");
  const privateRemote = privateMode && subtitleEnabled && !localOnly && !!remoteProfileId;
  const approval = privateRemote && isVisible
    ? approvedFor(remoteApproval, remoteProfileId, remoteOrigin, batch.length ? batch : [sourcePath.trim()])
    : null;

  const [previewDurationSec, setPreviewDurationSec] = useState(2);
  const [previewResult, setPreviewResult] =
    useState<PreviewSampleResponse | null>(null);
  const [previewFrameIndex, setPreviewFrameIndex] = useState(0);
  const [splitPercent, setSplitPercent] = useState(50);
  const [isRunningPreview, setIsRunningPreview] = useState(false);

  const [codec, setCodec] = useState<NvencCodec>("hevc");
  const [isSubmittingJob, setIsSubmittingJob] = useState(false);
  const [resumingJobId, setResumingJobId] = useState<string | null>(null);

  const [centerMode, setCenterMode] = useState("mask");
  const [activeInspectorTab, setActiveInspectorTab] = useState("export");
  const [activeDrawerTab, setActiveDrawerTab] = useState("queue");

  const [showDeveloperOptions, setShowDeveloperOptions] = useState(false);
  const [showAdvancedPanel, setShowAdvancedPanel] = useState(false);
  const hasManualPresetEditsRef = useRef(false);

  const isAmf = hardwareTierInfo?.encoder_backend === "amf";
  const av1Supported =
    !hardwareTierInfo?.supported_codecs ||
    hardwareTierInfo.supported_codecs.includes("av1");
  const codecOptions = useMemo(
    () => [
      { label: t(isAmf ? "codecHevcAmf" : "codecHevc"), value: "hevc" },
      {
        label: `${t(isAmf ? "codecAv1Amf" : "codecAv1")}${av1Supported ? "" : ` ${t("codecAv1Unsupported")}`}`,
        value: "av1",
      },
      { label: t(isAmf ? "codecH264Amf" : "codecH264"), value: "h264" },
    ],
    [t, isAmf, av1Supported]
  );

  const sensitivityOptions = useMemo(
    () => [
      { label: t("highRecommended"), value: "high" },
      { label: t("medium"), value: "medium" },
      { label: t("low"), value: "low" },
    ],
    [t]
  );

  const scaleOptions = useMemo(
    () => [
      { label: t("scale2x"), value: "2" },
      { label: t("scale4x"), value: "4" },
    ],
    [t]
  );

  const hasAnyInstalledEngine = useMemo(
    () => engines.some((engine) => engine.installed),
    [engines]
  );

  const markManualEdit = () => {
    hasManualPresetEditsRef.current = true;
    setActivePresetGoal(null);
  };

  const manualChange = <T,>(update: (value: T) => void) => (value: T) => {
    markManualEdit();
    update(value);
  };

  const toggleDeveloperOptions = (enabled: boolean) => {
    setShowDeveloperOptions(enabled);
    if (enabled) return;
    if (dryRunInpaint || dryRunRestore || dryRunUpscale || dryRunStt || detection.backend === "dry_run") {
      markManualEdit();
    }
    setDryRunInpaint(false);
    setDryRunRestore(false);
    setDryRunUpscale(false);
    setDryRunStt(false);
    setDetection(prev => prev.backend === "dry_run" ? { ...prev, backend: "auto" } : prev);
  };

  const applySeedVr2Preset = useCallback(
    (
      info: HardwareTierInfo,
      engineId: "upscale-seedvr2-3b" | "upscale-seedvr2-7b",
      includeScale = false
    ) => {
      const preset = info.recommended_params[engineId];
      if (!preset) return;
      if (includeScale && (preset.scale === 2 || preset.scale === 4)) {
        setTspanScale(preset.scale);
      }
      if (
        preset.precision === "fp8" ||
        preset.precision === "bf16" ||
        preset.precision === "fp16"
      ) {
        setSeedPrecision(preset.precision);
      }
      if (
        preset.color_correction === "lab" ||
        preset.color_correction === "none"
      ) {
        setSeedColorCorrection(preset.color_correction);
      }
      if (typeof preset.vae_encode_tile_size === "number") {
        setSeedEncodeTile(preset.vae_encode_tile_size);
      }
      if (typeof preset.vae_decode_tile_size === "number") {
        setSeedDecodeTile(preset.vae_decode_tile_size);
      }
      if (typeof preset.vae_overlap === "number") {
        setSeedVaeOverlap(preset.vae_overlap);
      }
      if (
        typeof preset.batch_size === "number" &&
        isValidFourNPlusOne(preset.batch_size)
      ) {
        setSeedBatchSize(preset.batch_size);
      }
      if (typeof preset.blocks_to_swap === "number") {
        setSeedBlocksToSwap(preset.blocks_to_swap);
      }
    },
    []
  );

  const applyTierPresetsWithEngines = useCallback(
    (
      info: HardwareTierInfo,
      enginesSelection: {
        watermark: WatermarkEngineId;
        mosaic: MosaicEngineId;
        upscale: UpscaleEngineId;
      }
    ) => {
      setPainterEdits(null);
      setPainterCrop(null);
      const lamaPreset = info.recommended_params["watermark-lama"];
      const diffuPreset = info.recommended_params["watermark-diffueraser"];
      if (
        enginesSelection.watermark === "watermark-diffueraser" &&
        diffuPreset &&
        typeof diffuPreset.crop_padding === "number"
      ) {
        setOtherCrop(diffuPreset.crop_padding);
      } else if (lamaPreset && typeof lamaPreset.crop_padding === "number") {
        setOtherCrop(lamaPreset.crop_padding);
      }
      if (diffuPreset) {
        if (typeof diffuPreset.chunk_frames === "number") {
          setDiffuChunkFrames(diffuPreset.chunk_frames);
        }
        if (typeof diffuPreset.max_img_size === "number") {
          setDiffuMaxImgSize(diffuPreset.max_img_size);
        }
        if (typeof diffuPreset.num_inference_steps === "number") {
          setDiffuInferenceSteps(diffuPreset.num_inference_steps);
        }
      }

      const kukkiriPreset = info.recommended_params["mosaic-kukkiri-kiyo-v4"];
      const ltxPreset = info.recommended_params["mosaic-kukkiri-kiyo-ltx-v12"];
      const activeMosaicPreset =
        enginesSelection.mosaic === "mosaic-kukkiri-kiyo-ltx-v12"
          ? ltxPreset
          : kukkiriPreset;
      if (
        activeMosaicPreset &&
        (activeMosaicPreset.sensitivity === "low" ||
          activeMosaicPreset.sensitivity === "medium" ||
          activeMosaicPreset.sensitivity === "high")
      ) {
        setMosaicSensitivity(activeMosaicPreset.sensitivity);
      }
      if (ltxPreset) {
        if (
          ltxPreset.staged_mode === "auto" ||
          ltxPreset.staged_mode === "single" ||
          ltxPreset.staged_mode === "staged"
        ) {
          setLtxStagedMode(ltxPreset.staged_mode);
        }
        if (typeof ltxPreset.staged_passes === "number") {
          setLtxStagedPasses(ltxPreset.staged_passes);
        }
      }

      const tspanPreset = info.recommended_params["upscale-tspan"];
      if (tspanPreset) {
        if (tspanPreset.scale === 2 || tspanPreset.scale === 4) {
          setTspanScale(tspanPreset.scale);
        }
        if (typeof tspanPreset.tile_size === "number") {
          setTspanTileSize(tspanPreset.tile_size);
        }
        if (typeof tspanPreset.tile_overlap === "number") {
          setTspanTileOverlap(tspanPreset.tile_overlap);
        }
      }

      if (
        enginesSelection.upscale === "upscale-seedvr2-3b" ||
        enginesSelection.upscale === "upscale-seedvr2-7b"
      ) {
        applySeedVr2Preset(info, enginesSelection.upscale, true);
      } else {
        applySeedVr2Preset(info, "upscale-seedvr2-3b", true);
      }
    },
    [applySeedVr2Preset]
  );

  const applyTierPresetsFromInfo = useCallback(
    (info: HardwareTierInfo) => {
      applyTierPresetsWithEngines(info, {
        watermark: watermarkEngineId,
        mosaic: mosaicEngineId,
        upscale: upscaleEngineId,
      });
    },
    [
      applyTierPresetsWithEngines,
      mosaicEngineId,
      upscaleEngineId,
      watermarkEngineId,
    ]
  );

  const selectedEngineIdForStage = useCallback(
    (stage: VideoStage): string => {
      switch (stage) {
        case "watermark_removal":
          return watermarkEngineId;
        case "mosaic_restoration":
          return mosaicEngineId;
        case "upscaling":
          return upscaleEngineId;
      }
    },
    [mosaicEngineId, upscaleEngineId, watermarkEngineId]
  );

  // Detect once on mount so switching stage engines does not re-query GPU telemetry.
  useEffect(() => {
    let active = true;
    void detectHardwareTier()
      .then((info) => {
        if (!active) return;
        setHardwareTierInfo(info);
        if (!hasManualPresetEditsRef.current) {
          applyTierPresetsWithEngines(info, {
            watermark: "watermark-lama",
            mosaic: "mosaic-kukkiri-kiyo-v4",
            upscale: "upscale-tspan",
          });
        }
      })
      .catch(() => {
        // Fallback already handled inside bridge/backend.
      });
    return () => {
      active = false;
    };
  }, [applyTierPresetsWithEngines]);

  const startPanel = useResizable({
    defaultSize: 300,
    minSize: 220,
    maxSize: 440,
    collapsible: true,
    collapsedSize: 50,
  });

  const endPanel = useResizable({
    defaultSize: 340,
    minSize: 240,
    maxSize: 500,
    collapsible: true,
    collapsedSize: 50,
  });

  const bottomPanel = useResizable({
    defaultSize: 240,
    minSize: 96,
    maxSize: 520,
    direction: "vertical",
    collapsible: true,
    collapsedSize: 44,
  });

  const enginesById = useMemo(() => {
    const map = new Map<string, EngineCatalogItem>();
    for (const engine of engines) {
      map.set(engine.id, engine);
    }
    return map;
  }, [engines]);

  const activeStageOrder = useMemo(
    () => stageOrder.filter((stage) => enabledStages[stage]),
    [stageOrder, enabledStages]
  );

  const remoteProfileOptions = useMemo(
    () => [
      { label: "None (disabled)", value: "" },
      ...translationProfiles
        .filter((profile) => !profile.is_local)
        .map((profile) => ({
          label: `${profile.name} (${profile.model})`,
          value: profile.id,
        })),
    ],
    [translationProfiles]
  );

  const localProfileOptions = useMemo(
    () => [
      { label: "None (disabled)", value: "" },
      ...translationProfiles
        .filter((profile) => profile.is_local)
        .map((profile) => ({
          label: `${profile.name} (${profile.model})`,
          value: profile.id,
        })),
    ],
    [translationProfiles]
  );

  const dictionaryOptions = useMemo(
    () => [
      { label: "None", value: "" },
      ...termDictionaries.map((dict) => ({
        label: `${dict.name} (${dict.entries.length})`,
        value: dict.name,
      })),
    ],
    [termDictionaries]
  );

  useEffect(() => {
    setRemoteApproval(null);
  }, [privateMode, remoteProfileId, remoteOrigin, translationProfiles, localOnly, subtitleEnabled, sourcePath, batch, isVisible]);

  const missingActiveEngines = useMemo(
    () => {
      const ids = activeStageOrder.map((stage) =>
        selectedEngineIdForStage(stage)
      );
      if (subtitleEnabled) {
        ids.push(sttEngineId);
      }
      return ids
        .map((id) => enginesById.get(id))
        .filter((engine): engine is EngineCatalogItem =>
          Boolean(engine && !engine.installed)
        );
    },
    [
      activeStageOrder,
      enginesById,
      selectedEngineIdForStage,
      sttEngineId,
      subtitleEnabled,
    ]
  );

  const hasRunningJob = useMemo(
    () => jobs.some((job) => job.state === "running"),
    [jobs]
  );

  const handleApplyTierPresets = () => {
    if (!hardwareTierInfo) return;
    setActivePresetGoal(null);
    applyTierPresetsFromInfo(hardwareTierInfo);
    hasManualPresetEditsRef.current = false;
    const summary = `${hardwareTierInfo.tier_label} · ${t("tierApplied")}`;
    onAppendActivity(summary);
    showToast({
      body: summary,
      uniqueID: "tier-presets-applied",
    });
  };

  const handleToggleStage = (stage: VideoStage, enabled: boolean) => {
    markManualEdit();
    setEnabledStages((prev) => ({ ...prev, [stage]: enabled }));
  };

  const handleMoveStage = (index: number, delta: -1 | 1) => {
    markManualEdit();
    const target = index + delta;
    if (target < 0 || target >= stageOrder.length) return;
    setStageOrder((prev) => {
      const next = [...prev];
      const [moved] = next.splice(index, 1);
      next.splice(target, 0, moved);
      return next;
    });
  };

  const handleRestoreDefaultOrder = () => {
    markManualEdit();
    setStageOrder(DEFAULT_STAGE_ORDER);
    onAppendActivity(
      "Restored default Stage Order (Watermark Removal -> Mosaic Restoration -> Upscaling)"
    );
  };

  const durationMs = mediaInfo
    ? Math.max(0, Math.round(mediaInfo.duration_seconds * 1000))
    : 0;

  const clipStartMs = clipTime(startText, durationMs);
  const clipEndMs = clipTime(endText, durationMs);

  const completedOutputs = useMemo(
    () =>
      jobs.flatMap((job) =>
        job.outputs.map((artifact) => ({
          jobId: job.id,
          privateMode: job.private_mode,
          artifact,
        }))
      ),
    [jobs]
  );

  const handleBrowseSource = async () => {
    const picked = await pickVideoFile();
    if (!picked) {
      if (!isTauriRuntime()) {
        showToast({
          body: "File picker requires the Tauri desktop app. You can still type a path directly.",
          uniqueID: "source-picker-fallback",
        });
      }
      return;
    }
    await handleProbe([picked]);
  };

  const handleBrowseOutputDir = async () => {
    const generation = ++pickerGeneration.current;
    const picked = await pickDirectory("Select Output Artifact Folder");
    if (generation !== pickerGeneration.current) return;
    if (!picked) {
      if (!isTauriRuntime()) {
        showToast({
          body: "Folder picker requires the Tauri desktop app. Type an output folder path directly.",
          uniqueID: "output-picker-fallback",
        });
      }
      return;
    }
    setOutputDirectory(picked);
  };

  const handleProbe = useCallback(async (paths: string[]) => {
    const path = paths[0]?.trim();
    if (!path) {
      showToast({
        body: t("sourceRequired"),
        type: "error",
        uniqueID: "probe-empty",
      });
      return;
    }
    const generation = ++probeGeneration.current;
    setFrameRequest(0);
    setBatch([...new Set(paths.map(item => item.trim()))]);
    setSourcePath(path);
    setMediaInfo(null);
    setFrameDataUrl(null);
    setPreviewResult(null);
    setIsProbing(true);
    try {
      const probed = await probeMedia(path);
      if (generation !== probeGeneration.current) return;
      setMediaInfo(probed.media_info);
      setFrameDataUrl(probed.preview_frame_data_url);
      currentFrame.current = probed.preview_timestamp_ms;
      setFrameTimestampMs(probed.preview_timestamp_ms);
      const totalMs = Math.max(
        0,
        Math.round(probed.media_info.duration_seconds * 1000)
      );
      setStartText(value => useClipRange ? formatTimecode(parseTimecode(value, totalMs) ?? 0) : "00:00");
      setEndText(value => formatTimecode(useClipRange ? parseTimecode(value, totalMs) ?? totalMs : totalMs));
      setPreviewResult(null);
      setCenterMode("mask");
      onAppendActivity(
        privateMode
          ? "Probed Source Media in Private Mode (no thumbnail cached on disk)"
          : `Probed Source Media (${probed.media_info.width}x${probed.media_info.height}, ${formatFps(probed.media_info.frame_rate)})`
      );
    } catch (error) {
      if (generation === probeGeneration.current) {
        toastRef.current({ body: String(error), type: "error", uniqueID: "probe-error" });
      }
    } finally {
      if (generation === probeGeneration.current) setIsProbing(false);
    }
  }, [onAppendActivity, privateMode, useClipRange]);

  useEffect(() => {
    let active = true;
    const subscription = onVideoDrop(paths => {
      if (active) void handleProbe(paths);
    }).catch(error => {
      if (active) toastRef.current({ body: String(error), type: "error", uniqueID: "drop-error" });
      return () => {};
    });
    return () => {
      active = false;
      void subscription.then(unlisten => unlisten());
    };
  }, [handleProbe]);

  useEffect(() => {
    void getSystemResources().then(setResources).catch(() => setResources(null));
  }, []);

  useEffect(() => {
    if (!mediaInfo || !sourcePath || (currentFrame.current === frameTimestampMs && !frameRequest)) return;
    let active = true;
    const timer = setTimeout(async () => {
      setIsExtractingFrame(true);
      try {
        const frame = await extractPreviewFrame(sourcePath.trim(), frameTimestampMs);
        if (active) {
          currentFrame.current = frameTimestampMs;
          setFrameDataUrl(frame.data_url);
          setFrameRequest(0);
        }
      } catch (error) {
        if (active) toastRef.current({ body: String(error), type: "error", uniqueID: "frame-extract-error" });
      } finally {
        if (active) setIsExtractingFrame(false);
      }
    }, 250);
    return () => {
      active = false;
      clearTimeout(timer);
      setIsExtractingFrame(false);
    };
  }, [mediaInfo, sourcePath, frameTimestampMs, frameRequest]);

  useEffect(() => {
    if (!mediaInfo || centerMode !== "mask" || !isVisible) return;
    const scrub = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey
          || !(event.target instanceof HTMLElement)
          || event.target.closest("input, textarea, select, button, [contenteditable], [role=slider], [role=combobox], [role=dialog]")) return;
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const rate = mediaInfo.frame_rate;
      const step = rate.numerator > 0 ? 1000 * rate.denominator / rate.numerator : 100;
      setFrameTimestampMs(ms => clampTimecode(ms + (event.key === "ArrowLeft" ? -step : step), durationMs - 1));
    };
    window.addEventListener("keydown", scrub);
    return () => window.removeEventListener("keydown", scrub);
  }, [mediaInfo, centerMode, durationMs, isVisible]);

  useEffect(() => {
    if (!pendingQueue || isSubmittingJob || resumingJobId !== null) return;
    const active = jobs.filter(job => !isTerminalJobState(job.state));
    if (active.length) {
      const added = active.filter(job => !pendingQueue.ids.includes(job.id));
      if (added.length) setPendingQueue({ ...pendingQueue, ids: [...pendingQueue.ids, ...added.map(job => job.id)] });
      return;
    }
    if (!pendingQueue.ids.every(id => jobs.some(job => job.id === id))) return;
    setPendingQueue(null);
    if (!powerEventsReady || powerAction === "none" || !pendingQueue.ids.length) return;
    if (onlyIfAllSucceeded && (pendingQueue.failed || jobs.some(job =>
      pendingQueue.ids.includes(job.id) && job.state !== "completed"
    ))) return;
    setPowerError(false);
    void onSchedulePower(powerEventsReady, {
      action: powerAction,
      only_if_all_succeeded: onlyIfAllSucceeded,
      grace_seconds: 60,
      tracked_job_ids: pendingQueue.ids,
    })
      .then(scheduled => setPowerError(!scheduled))
      .catch(() => setPowerError(true));
  }, [jobs, pendingQueue, isSubmittingJob, resumingJobId, powerAction, onlyIfAllSucceeded, powerEventsReady, onSchedulePower]);

  const applyPreset = (goal: PresetGoal) => {
    hasManualPresetEditsRef.current = true;
    setActivePresetGoal(goal);
    const preset = recommendPreset(resources ?? {
      detected: false, tier: "below8_gb", total_vram_mb: 0, available_vram_mb: 0, total_ram_gb: 0,
    }, goal);
    setPainterEdits(null);
    setPainterCrop(null);
    setWatermarkEngineId(preset.watermark);
    setUpscaleEngineId(preset.upscale);
    setTspanTileSize(preset.tile);
    setSeedEncodeTile(preset.tile);
    setSeedDecodeTile(preset.tile);
    setSeedBatchSize(preset.batch);
    setSeedBlocksToSwap(preset.blocks);
    setTspanScale(2);
    setFlash({ ...flashDefaults, mode: goal === "fast" ? "tiny" : "tiny-long" });
    setMosaicEngineId(preset.mosaic);
    setMosaicSensitivity(preset.mosaicSensitivity);

    const ids = [preset.watermark, preset.mosaic, preset.upscale];
    const names = ids.map(id => ENGINE_LABELS[id]).join(" · ");
    const upscaleSettings = preset.upscale === "upscale-flashvsr-plus"
      ? (goal === "fast" ? "tiny" : "tiny-long")
      : preset.upscale === "upscale-tspan"
        ? `2× · ${t("tile")} ${preset.tile}`
        : `${t("tile")} ${preset.tile} · ${t("batchSize")} ${preset.batch} · ${t("blocks")} ${preset.blocks}`;
    const sensitivity = `${t("sensitivity")} ${t(preset.mosaicSensitivity)}`;
    const summary = [t(goal), names, sensitivity, upscaleSettings].join(" · ");
    onAppendActivity(summary);
    showToast({ body: summary, uniqueID: "goal-preset-applied" });
  };

  const handleAddMaskRegion = (region: NormalizedMaskRegion) => {
    setRegions([...regions, region]);
    setSelectedRegionIndex(regions.length);
  };

  const handleRemoveMaskRegion = (index: number) => {
    setRegions((prev) => prev.filter((_, idx) => idx !== index));
    setSelectedRegionIndex((prev) =>
      prev === index ? null : prev !== null && prev > index ? prev - 1 : prev
    );
  };

  const validatePipeline = () => {
    const error = useClipRange && !durationMs ? "probeClip"
      : !activeStageOrder.length && !subtitleEnabled ? "noStage"
      : enabledStages.watermark_removal && isPainter && detection.enabled && !autoDetect
        ? (detection.backend === "ocr" ? "ocrTargets" : "autoTargets")
      : enabledStages.watermark_removal && !isPainter && keepZones.length ? "needsPainter"
      : enabledStages.watermark_removal && !maskRegions.length && !(isPainter && detection.enabled) ? "noMask"
      : useClipRange && (clipStartMs === null || clipEndMs === null || clipEndMs <= clipStartMs) ? "invalidRange"
      : null;
    if (error) showToast({ body: t(error), type: "error", uniqueID: "pipeline-invalid" });
    return !error;
  };

  const buildStages = (): VideoStageInput[] => activeStageOrder.map((stage) => {
      switch (stage) {
        case "watermark_removal":
          const options = isPainter ? { keep_zones: keepZones, auto_detect: autoDetect } : {};
          if (watermarkEngineId === "watermark-diffueraser") {
            return {
              stage: "watermark_removal",
              ...options,
              engine_id: "watermark-diffueraser",
              mask_regions: maskRegions,
              crop_padding: cropPadding,
              chunk_frames: diffuChunkFrames,
              max_img_size: diffuMaxImgSize,
              num_inference_steps: diffuInferenceSteps,
              model_path: diffuModelPath.trim() ? diffuModelPath.trim() : null,
              dry_run_inpaint: dryRunInpaint,
            };
          }
          return {
            stage: "watermark_removal",
            ...options,
            ...(watermarkEngineId === "watermark-propainterx" ? painter : {}),
            engine_id: watermarkEngineId,
            mask_regions: maskRegions,
            crop_padding: cropPadding,
            dry_run_inpaint: dryRunInpaint,
          };
        case "mosaic_restoration":
          if (mosaicEngineId === "mosaic-kukkiri-kiyo-ltx-v12") {
            return {
              stage: "mosaic_restoration",
              engine_id: "mosaic-kukkiri-kiyo-ltx-v12",
              model: "kiyo-ltx-v1.2",
              sensitivity: mosaicSensitivity,
              staged_mode: ltxStagedMode,
              staged_passes: ltxStagedPasses,
              min_free_vram_mb: 7680,
              skip_check: mosaicSkipCheck,
              dry_run_restore: dryRunRestore,
            };
          }
          return {
            stage: "mosaic_restoration",
            engine_id: "mosaic-kukkiri-kiyo-v4",
            model: "kiyo-v4",
            sensitivity: mosaicSensitivity,
            skip_check: mosaicSkipCheck,
            dry_run_restore: dryRunRestore,
          };
        case "upscaling":
          if (upscaleEngineId === "upscale-flashvsr-plus") {
            return { stage, engine_id: upscaleEngineId, ...flash, dry_run_upscale: dryRunUpscale };
          }
          if (
            upscaleEngineId === "upscale-seedvr2-3b" ||
            upscaleEngineId === "upscale-seedvr2-7b"
          ) {
            return {
              stage: "upscaling",
              engine_id: upscaleEngineId,
              scale: tspanScale,
              precision: seedPrecision,
              attention: "sdpa",
              color_correction: seedColorCorrection,
              vae_encode_tile_size: seedEncodeTile,
              vae_decode_tile_size: seedDecodeTile,
              vae_overlap: seedVaeOverlap,
              batch_size: seedBatchSize,
              blocks_to_swap: seedBlocksToSwap,
              model_path: seedModelPath.trim() ? seedModelPath.trim() : null,
              dry_run_upscale: dryRunUpscale,
            };
          }
          return {
            stage: "upscaling",
            engine_id: "upscale-tspan",
            scale: tspanScale,
            tile_size: tspanTileSize,
            tile_overlap: tspanTileOverlap,
            model_path: tspanModelPath.trim() ? tspanModelPath.trim() : null,
            dry_run_upscale: dryRunUpscale,
          };
      }
    });

  const handleRunPreviewSample = async () => {
    if (isRunningPreview) return;
    if (hasRunningJob) {
      showToast({
        body: t("busy"),
        uniqueID: "preview-gpu-busy",
      });
      return;
    }
    if (!sourcePath.trim() || !mediaInfo) {
      showToast({
        body: t("noPreviewSource"),
        type: "error",
        uniqueID: "preview-no-source",
      });
      return;
    }
    if (!validatePipeline()) return;
    const desiredDurationMs = Math.min(
      5000,
      Math.max(1000, Math.round(previewDurationSec * 1000))
    );
    const startMs = useClipRange ? clipStartMs! : frameTimestampMs;
    const limit = useClipRange ? clipEndMs! : durationMs;
    const clampedStart = useClipRange ? startMs : Math.max(0, Math.min(startMs, limit - desiredDurationMs));
    const endMs = Math.min(limit, clampedStart + desiredDurationMs);
    if (endMs - clampedStart < 1000) {
      showToast({ body: t("short"), type: "error", uniqueID: "preview-short" });
      return;
    }
    const generation = probeGeneration.current;

    setIsRunningPreview(true);
    try {
      const result = await runPreviewSample({
        source_path: sourcePath.trim(),
        start_ms: clampedStart,
        end_ms: endMs,
        stages: buildStages(),
        hardware_tier: hardwareTierInfo?.tier ?? null,
        mask_regions: enabledStages.watermark_removal ? maskRegions : [],
        crop_padding: cropPadding,
        dry_run_inpaint: dryRunInpaint,
        private_mode: privateMode,
        frame_samples: 3,
      });
      if (generation !== probeGeneration.current) return;
      setPreviewResult(result);
      setPreviewFrameIndex(0);
      setSplitPercent(50);
      setCenterMode("compare");
      onAppendActivity(
        `Preview Sample ready (${formatDurationMs(result.start_ms)} - ${formatDurationMs(result.end_ms)}, ${result.frames.length} comparison frames; ephemeral workspace cleaned)`
      );
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: "preview-run-error",
      });
    } finally {
      setIsRunningPreview(false);
    }
  };

  const handleSubmitJob = async () => {
    if (isSubmittingJob || isProbing || !validatePipeline()) return;
    const paths = batch.length ? batch : [sourcePath.trim()];
    if (paths.some(path => !path || !(sameAsSource ? sourceDirectory(path) : outputDirectory.trim()))) {
      showToast({ body: t("noPath"), type: "error", uniqueID: "job-missing-paths" });
      return;
    }
    if (
      subtitleEnabled &&
      (!sourceLanguage.trim() || !targetLanguage.trim())
    ) {
      showToast({
        body: "Source and target languages are required when Subtitles are enabled.",
        type: "error",
        uniqueID: "job-missing-lang",
      });
      return;
    }
    if (
      enabledStages.watermark_removal &&
      watermarkEngineId === "watermark-diffueraser" &&
      (diffuChunkFrames < 1 ||
        diffuChunkFrames > 64 ||
        diffuMaxImgSize < 256 ||
        diffuMaxImgSize > 4096 ||
        diffuInferenceSteps < 1 ||
        diffuInferenceSteps > 50)
    ) {
      showToast({
        body: "DiffuEraser requires chunk_frames 1..64, max_img_size 256..4096, and inference steps 1..50.",
        type: "error",
        uniqueID: "job-invalid-diffueraser",
      });
      return;
    }
    if (
      enabledStages.mosaic_restoration &&
      mosaicEngineId === "mosaic-kukkiri-kiyo-ltx-v12" &&
      (ltxStagedPasses < 1 || ltxStagedPasses > 8)
    ) {
      showToast({
        body: "kukkiri kiyo-ltx-v1.2 staged_passes must be between 1 and 8.",
        type: "error",
        uniqueID: "job-invalid-ltx",
      });
      return;
    }
    if (
      enabledStages.upscaling &&
      upscaleEngineId === "upscale-tspan" &&
      (tspanTileSize < 64 ||
        tspanTileSize > 2048 ||
        tspanTileOverlap < 0 ||
        tspanTileOverlap * 2 >= tspanTileSize)
    ) {
      showToast({
        body: "TSPAN tile_size must be 64..2048 and tile_overlap must be less than tile_size / 2.",
        type: "error",
        uniqueID: "job-invalid-tspan",
      });
      return;
    }
    if (
      enabledStages.upscaling &&
      (upscaleEngineId === "upscale-seedvr2-3b" ||
        upscaleEngineId === "upscale-seedvr2-7b")
    ) {
      const minTile = Math.min(seedEncodeTile, seedDecodeTile);
      if (
        seedEncodeTile < 128 ||
        seedDecodeTile < 128 || seedDecodeTile > 512 ||
        seedVaeOverlap < 0 ||
        seedVaeOverlap * 2 >= minTile
      ) {
        showToast({
          body: "SeedVR2 VAE tile sizes must be >= 128, decode <= 512 and vae_overlap must be less than min(encode, decode) / 2.",
          type: "error",
          uniqueID: "job-invalid-seedvr2-tile",
        });
        return;
      }
      if (!isValidFourNPlusOne(seedBatchSize)) {
        showToast({
          body: "SeedVR2 batch_size must satisfy 4n+1 (1, 5, 9, 13, 17, ...).",
          type: "error",
          uniqueID: "job-invalid-seedvr2-batch",
        });
        return;
      }
    }
    const stages = buildStages();
    if (privateRemote && paths.length !== 1) {
      showToast({ body: t("privateBatch"), type: "error", uniqueID: "private-batch" });
      return;
    }
    setRemoteApproval(null);
    setIsSubmittingJob(true);
    if (useClipRange && paths.length > 1) {
      const generation = probeGeneration.current;
      try {
        for (const path of paths.slice(1)) {
          const { media_info } = await probeMedia(path);
          if (generation !== probeGeneration.current || clipTime(endText, Math.round(media_info.duration_seconds * 1000)) === null) {
            throw new Error(t("invalidRange"));
          }
        }
      } catch {
        showToast({ body: t("invalidRange"), type: "error", uniqueID: "batch-clip" });
        setIsSubmittingJob(false);
        return;
      }
    }
    const ids: string[] = [];
    let failed = false;
    for (const path of paths) {
      try {
        const subtitlePayload: SubtitleJobInput | null = subtitleEnabled
          ? {
              stt_engine_id: sttEngineId,
              source_language: sourceLanguage.trim(),
              target_language: targetLanguage.trim(),
              dry_run_stt: dryRunStt,
              remote_profile_id: remoteProfileId || null,
              local_profile_id: localProfileId || null,
              local_only: localOnly,
              local_required_vram_mb: 2048,
              dictionary_name: dictionaryName || null,
              write_srt: writeSrt,
              dual_subtitles: dualSubtitles,
              soft_mux: softMux && activeStageOrder.length > 0,
              approve_private_remote: !!approval,
              approved_private_remote_origin: approval?.origin ?? null,
              private_remote_approval_id: approval?.id ?? null,
            }
          : null;
        const summary = await submitJob({
          source_path: path,
          output_directory: sameAsSource ? sourceDirectory(path) : outputDirectory.trim(),
          checkpoint_mode: checkpointMode,
          clip_range: useClipRange
            ? { start_ms: clipStartMs!, end_ms: clipEndMs! }
            : null,
          stages,
          hardware_tier: hardwareTierInfo?.tier ?? null,
          mask_regions: enabledStages.watermark_removal ? maskRegions : [],
          crop_padding: cropPadding,
          codec,
          private_mode: privateMode,
          dry_run_inpaint: dryRunInpaint,
          subtitle: subtitlePayload,
        });
        ids.push(summary.id);
        onJobSubmitted(summary);
        setActiveDrawerTab("queue");
        const summaryPipeline = [
          ...activeStageOrder.map(stage => t(stageNames[stage])),
          ...(subtitleEnabled ? [sttEngineId] : []),
        ].join(" -> ");
        showToast({
          body: t("queued") + " · " + summary.id + " · " + (privateMode ? t("private") : summaryPipeline),
          uniqueID: `job-start-${summary.id}`,
        });
      } catch (error) {
        failed = true;
        showToast({
          body: t("failed") + " · " + String(error),
          type: "error",
          uniqueID: "job-submit-error",
        });
      }
    }
    setPendingQueue(prev => trackQueue(prev, [...jobs.filter(job => !isTerminalJobState(job.state)).map(job => job.id), ...ids], failed));
    setIsSubmittingJob(false);
  };

  const registerResumedJob = (job: JobSummary) => {
    onJobResumed(job);
    setPendingQueue(prev => trackQueue(prev, [job.id]));
    setActiveDrawerTab("queue");
  };

  const handleResumeJob = async (jobId: string) => {
    if (resumingJobId !== null) return;
    setResumingJobId(jobId);
    try {
      const resumed = await resumeJob(jobId);
      registerResumedJob(resumed);
      showToast({
        body: `Resumed Job ${resumed.id} skipping ${resumed.completed_stages.length} completed stage(s).`,
        uniqueID: `job-resume-${resumed.id}`,
      });
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `job-resume-err-${jobId}`,
      });
    } finally {
      setResumingJobId(null);
    }
  };

  const handleCancelJob = async (jobId: string) => {
    try {
      await cancelJob(jobId);
      onAppendActivity(`Cancellation requested for ${jobId}`);
    } catch (error) {
      showToast({
        body: error instanceof Error ? error.message : String(error),
        type: "error",
        uniqueID: `job-cancel-${jobId}`,
      });
    }
  };

  const lowVram = resources?.detected && activeStageOrder.some(stage => {
    const minimum = enginesById.get(selectedEngineIdForStage(stage))?.min_vram_mb ?? 0;
    return minimum > resources.available_vram_mb;
  });

  return (
    <Layout
      height="fill"
      header={
        <PrivateRecoveryBanner
          outputDirectory={sameAsSource ? "" : privateOutputDirectory}
          sameAsSource={sameAsSource}
          onJobResumed={registerResumedJob}
          onRefreshJobs={onRefreshJobs}
        />
      }
      content={
        <LayoutContent role="main" padding={0}>
          <VisuallyHidden as="h1">Hinomo Studio Workbench</VisuallyHidden>
          <Layout
            height="fill"
            start={
              isMobile ? undefined : (
                <>
                  {!startPanel.isCollapsed && (
                    <LayoutPanel
                      width={startPanel.size}
                      hasDivider={false}
                      padding={0}
                    >
                      <VStack gap={4} style={styles.panelScroll}>
                        <VStack gap={2}>
                          <Heading level={3} accessibilityLevel={2}>
                            {t("source")}
                          </Heading>
                          <TextInput
                            label={t("source")}
                            value={sourcePath}
                            onChange={value => {
                              probeGeneration.current++;
                              setSourcePath(value);
                              setBatch([]);
                              setIsProbing(false);
                              setMediaInfo(null);
                              setFrameDataUrl(null);
                              setPreviewResult(null);
                            }}
                            placeholder={t("source")}
                            size="sm"
                          />
                          <HStack gap={2}>
                            <Button
                              label={t("browse")}
                              size="sm"
                              variant="secondary"
                              icon={<Icon icon={FolderOpenIcon} size="xsm" />}
                              onClick={handleBrowseSource}
                            />
                            <Button
                              label={t("loadVideo")}
                              size="sm"
                              variant="primary"
                              isLoading={isProbing}
                              onClick={() => handleProbe([sourcePath])}
                            />
                          </HStack>
                        </VStack>

                        {batch.length > 1 && (
                          <VStack gap={1}>
                            <Text>{t("batch")} · {batch.length}</Text>
                            <List density="compact">
                              {batch.map(path => <ListItem key={path} label={path.split(/[\\/]/).pop() ?? path} />)}
                            </List>
                          </VStack>
                        )}
                        {mediaInfo && (
                          <>
                            <Divider />
                            <VStack gap={2}>
                              <Heading level={4} accessibilityLevel={3}>
                                {t("media")}
                              </Heading>
                              <MetadataList style={styles.metadataCompact}>
                                <MetadataListItem label={t("resolution")}>
                                  {mediaInfo.width} x {mediaInfo.height}
                                </MetadataListItem>
                                <MetadataListItem label={t("rate")}>
                                  {formatFps(mediaInfo.frame_rate)}
                                </MetadataListItem>
                                <MetadataListItem label={t("duration")}>
                                  {formatDurationMs(
                                    mediaInfo.duration_seconds * 1000
                                  )}
                                </MetadataListItem>
                                <MetadataListItem label={t("video")}>
                                  {mediaInfo.video_codec}
                                </MetadataListItem>
                                <MetadataListItem label={t("audio")}>
                                  {mediaInfo.audio_codecs.length > 0
                                    ? `${mediaInfo.audio_codecs.join(", ")} (${t("audioPassthrough")})`
                                    : t("none")}
                                </MetadataListItem>
                              </MetadataList>
                            </VStack>
                          </>
                        )}

                        <Divider />

                        <VStack gap={2}>
                          <Switch
                            label={t("clip")}
                            value={useClipRange}
                            onChange={setUseClipRange}
                            labelPosition="start"
                            labelSpacing="spread"
                          />
                          {useClipRange && (
                            <VStack gap={2}>
                              {!durationMs && <Banner status="warning" title={t("probeClip")} />}
                              <TextInput label={t("start")} value={startText} onChange={setStartText}
                                placeholder={t("clipHint")} status={clipStartMs === null ? { type: "error", message: t("invalidTime") } : undefined}
                              />
                              <Button label={t("current")} size="sm" variant="secondary"
                                onClick={() => setStartText(formatTimecode(frameTimestampMs))}
                              />
                              <TextInput label={t("end")} value={endText} onChange={setEndText}
                                placeholder={t("clipHint")} status={clipEndMs === null ? { type: "error", message: t("invalidTime") } : undefined}
                              />
                              <Button label={t("plus")} size="sm" variant="secondary"
                                isDisabled={clipStartMs === null}
                                onClick={() => setEndText(formatTimecode(clampTimecode((clipStartMs ?? 0) + 10000, durationMs)))}
                              />
                            </VStack>
                          )}
                        </VStack>

                        <Divider />

                        <VStack gap={2}>
                          <HStack hAlign="between" vAlign="center">
                            <Heading level={4} accessibilityLevel={3}>
                              {t(keepMode ? "keep" : "mask")}
                            </Heading>
                            <Badge label={String(regions.length)} />
                          </HStack>
                          {isPainter && <Switch label={t("keep")} labelTooltip={t("keepHint")} value={keepMode} onChange={changeMode} />}
                          {regions.length === 0 ? (
                            <Text type="supporting" color="secondary">
                              {t("draw")}
                            </Text>
                          ) : (
                            <VStack gap={1}>
                              <List density="compact">
                                {regions.map(([x, y, w, h], index) => (
                                  <ListItem
                                    key={`${index}-${x}-${y}-${w}-${h}`}
                                    label={t("region") + " " + (index + 1)}
                                    description={`[${x.toFixed(2)}, ${y.toFixed(2)}, ${w.toFixed(2)}, ${h.toFixed(2)}]`}
                                    isSelected={selectedRegionIndex === index}
                                    onClick={() =>
                                      setSelectedRegionIndex(index)
                                    }
                                    endContent={
                                      <Button
                                        label={t("remove") + " " + (index + 1)}
                                        variant="ghost"
                                        size="sm"
                                        isIconOnly
                                        icon={
                                          <Icon icon={TrashIcon} size="xsm" />
                                        }
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          handleRemoveMaskRegion(index);
                                        }}
                                      />
                                    }
                                  />
                                ))}
                              </List>
                              <Button
                                label={t("clear")}
                                size="sm"
                                variant="ghost"
                                onClick={() => {
                                  setRegions([]);
                                  setSelectedRegionIndex(null);
                                }}
                              />
                            </VStack>
                          )}
                          <Divider />
                          <Heading level={4} accessibilityLevel={3}>{t("presets")}</Heading>
                          <TextInput label={t("name")} value={presetName} onChange={setPresetName} />
                          <Button label={t("save")} size="sm" variant="secondary"
                            isDisabled={!presetName.trim() || !(maskRegions.length || keepZones.length)}
                            onClick={() => changePreset(presetName, false)}
                          />
                          <List density="compact">
                            {maskPresets.map(({ name }) => (
                              <ListItem key={name} label={name} endContent={
                                <HStack gap={1}>
                                  <Button label={t("load")} size="sm" variant="secondary" onClick={() => {
                                    const preset = loadMaskPreset(name);
                                    if (!preset) return;
                                    setMaskRegions(preset.maskRegions);
                                    setKeepZones(preset.keepZones);
                                    changeMode(false);
                                  }} />
                                  <Button label={t("delete")} size="sm" variant="ghost" onClick={() =>
                                    changePreset(name, true)
                                  } />
                                </HStack>
                              } />
                            ))}
                          </List>
                        </VStack>
                      </VStack>
                    </LayoutPanel>
                  )}
                  <ResizeHandle
                    direction="horizontal"
                    hasDivider
                    isAlwaysVisible={false}
                    resizable={startPanel.props}
                    label="Resize Source and Mask panel"
                  />
                </>
              )
            }
            content={
              <LayoutContent padding={0}>
                <Layout
                  height="fill"
                  content={
                    <LayoutContent padding={0}>
                      <Stack direction="vertical" style={styles.contentFill}>
                        <StackItem
                          size="fill"
                          style={
                            isMobile
                              ? styles.editorArea
                              : {
                                  ...styles.editorArea,
                                  ...styles.besideEndHandle,
                                }
                          }
                        >
                          <VStack gap={4}>
                            {powerError && <Banner status="warning" title={t("unsupported")} />}
                            <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
                              <SegmentedControl
                                label={t("frameMode")}
                                value={centerMode}
                                onChange={setCenterMode}
                                size="sm"
                              >
                                <SegmentedControlItem
                                  label={t("editor")}
                                  value="mask"
                                />
                                <SegmentedControlItem
                                  label={t("compare")}
                                  value="compare"
                                />
                              </SegmentedControl>
                              <HStack gap={2} vAlign="center">
                                <NumberInput
                                  label={t("length")}
                                  isLabelHidden
                                  value={previewDurationSec}
                                  onChange={(val) =>
                                    setPreviewDurationSec(
                                      Math.min(5, Math.max(1, val))
                                    )
                                  }
                                  min={1}
                                  max={5}
                                  step={1}
                                  units="s"
                                  size="sm"
                                  isIntegerOnly
                                />
                                <Button
                                  label={t("preview")}
                                  size="sm"
                                  variant="secondary"
                                  icon={<Icon icon={EyeIcon} size="xsm" />}
                                  isLoading={isRunningPreview}
                                  isDisabled={isRunningPreview || hasRunningJob}
                                  tooltip={
                                    hasRunningJob
                                      ? t("busy")
                                      : undefined
                                  }
                                  onClick={handleRunPreviewSample}
                                />
                              </HStack>
                            </HStack>

                            {privateMode && (
                              <Banner
                                status="info"
                                title={t("private")}
                                description={t("privacy")}
                              />
                            )}

                            {centerMode === "mask" ? (
                              <VStack gap={3}>
                                <MaskEditorCanvas
                                  frameDataUrl={frameDataUrl}
                                  maskRegions={maskRegions}
                                  keepZones={keepZones}
                                  keepMode={keepMode}
                                  selectedRegionIndex={selectedRegionIndex}
                                  onAddRegion={handleAddMaskRegion}
                                  onSelectRegion={setSelectedRegionIndex}
                                />
                                {mediaInfo && (
                                  <HStack gap={3} vAlign="end">
                                    <StackItem size="fill">
                                      <Slider
                                        label={t("frame")}
                                        value={frameTimestampMs}
                                        min={0}
                                        max={Math.max(1, durationMs - 1)}
                                        step={100}
                                        valueDisplay="text"
                                        formatValue={(val) =>
                                          formatDurationMs(val)
                                        }
                                        onChange={(
                                          val: number | [number, number]
                                        ) => {
                                          if (typeof val === "number") {
                                            setFrameTimestampMs(val);
                                          }
                                        }}
                                      />
                                    </StackItem>
                                    <Button
                                      label={t("extract")}
                                      size="sm"
                                      variant="secondary"
                                      isLoading={isExtractingFrame}
                                      onClick={() =>
                                        setFrameRequest(n => n + 1)
                                      }
                                    />
                                  </HStack>
                                )}
                              </VStack>
                            ) : (
                              <SplitCompareCanvas
                                frames={previewResult?.frames ?? []}
                                frameIndex={previewFrameIndex}
                                splitPercent={splitPercent}
                                onFrameIndexChange={setPreviewFrameIndex}
                                onSplitPercentChange={setSplitPercent}
                              />
                            )}
                          </VStack>
                        </StackItem>

                        <ResizeHandle
                          direction="vertical"
                          hasDivider
                          isReversed
                          isAlwaysVisible={false}
                          resizable={bottomPanel.props}
                          label="Resize Job Queue drawer"
                        />

                        {!bottomPanel.isCollapsed && (
                          <Stack
                            direction="vertical"
                            height={bottomPanel.size}
                            style={styles.drawerPanel}
                          >
                            <HStack
                              hAlign="between"
                              vAlign="center"
                              style={styles.tabListPadding}
                            >
                              <TabList
                                value={activeDrawerTab}
                                onChange={setActiveDrawerTab}
                                size="sm"
                                hasDivider={false}
                              >
                                <Tab label={t("queue")} value="queue" />
                                <Tab label={t("outputs")} value="outputs" />
                                <Tab label={t("activity")} value="activity" />
                              </TabList>
                              <Button
                                label={t("refresh")}
                                size="sm"
                                variant="ghost"
                                isIconOnly
                                icon={<Icon icon={ArrowPathIcon} size="xsm" />}
                                onClick={() => void onRefreshJobs()}
                              />
                            </HStack>

                            <StackItem size="fill" style={styles.drawerContent}>
                              {activeDrawerTab === "queue" &&
                                (jobs.length === 0 ? (
                                  <EmptyState
                                    title={t("empty")}
                                    isCompact
                                  />
                                ) : (
                                  <VStack gap={3}>
                                    {jobs.map((job) => {
                                      const pct =
                                        job.total > 0
                                          ? Math.round(
                                              (job.completed / job.total) * 100
                                            )
                                          : 0;
                                      return (
                                        <VStack key={job.id} gap={1}>
                                          <HStack
                                            hAlign="between"
                                            vAlign="center"
                                            gap={2}
                                          >
                                            <HStack gap={2} vAlign="center">
                                              <Text
                                                type="body"
                                                weight="semibold"
                                              >
                                                {job.id}
                                              </Text>
                                              <Badge
                                                label={job.state}
                                                variant={jobBadgeVariant(
                                                  job.state
                                                )}
                                              />
                                              {job.private_mode && (
                                                <Badge
                                                  label={t("private")}
                                                  variant="purple"
                                                />
                                              )}
                                              {job.untranslated_count > 0 && (
                                                <Badge
                                                  label={`Untranslated: ${job.untranslated_count}`}
                                                  variant="warning"
                                                />
                                              )}
                                              {job.stage_order.length > 0 && (
                                                <Badge
                                                  label={`${job.completed_stages.length}/${job.stage_order.length} Stages`}
                                                  variant={
                                                    job.completed_stages
                                                      .length ===
                                                    job.stage_order.length
                                                      ? "success"
                                                      : "neutral"
                                                  }
                                                />
                                              )}
                                            </HStack>
                                            <HStack gap={2} vAlign="center">
                                              {job.resumable && (
                                                <Button
                                                  label={t("resumeSkipCompleted")}
                                                  size="sm"
                                                  variant="primary"
                                                  icon={
                                                    <Icon
                                                      icon={PlayIcon}
                                                      size="xsm"
                                                    />
                                                  }
                                                  isLoading={
                                                    resumingJobId === job.id
                                                  }
                                                  isDisabled={
                                                    hasRunningJob ||
                                                    resumingJobId !== null
                                                  }
                                                  onClick={() =>
                                                    handleResumeJob(job.id)
                                                  }
                                                />
                                              )}
                                              {job.state === "running" && (
                                                <Button
                                                  label={t("cancel")}
                                                  size="sm"
                                                  variant="destructive"
                                                  icon={
                                                    <Icon
                                                      icon={StopIcon}
                                                      size="xsm"
                                                    />
                                                  }
                                                  onClick={() =>
                                                    handleCancelJob(job.id)
                                                  }
                                                />
                                              )}
                                            </HStack>
                                          </HStack>
                                          {job.stage_order.length > 0 && (
                                            <Text
                                              type="supporting"
                                              color="secondary"
                                            >
                                              Stages:{" "}
                                              {job.stage_order
                                                .map(stage => t(stageNames[stage]))
                                                .join(" -> ")}
                                              {job.completed_stages.length > 0
                                                ? ` · Checkpoints: ${job.completed_stages
                                                    .map(stage => t(stageNames[stage]))
                                                    .join(", ")}`
                                                : ""}
                                            </Text>
                                          )}
                                          <Text
                                            type="supporting"
                                            color="secondary"
                                          >
                                            Phase: {job.phase}
                                            {job.message
                                              ? ` — ${job.message}`
                                              : ""}
                                            {job.failure
                                              ? ` — Error: ${job.failure}`
                                              : ""}
                                          </Text>
                                          {job.state === "running" && (
                                            <ProgressBar
                                              label={`Progress for ${job.id}`}
                                              value={pct}
                                              max={100}
                                              hasValueLabel
                                              isLabelHidden
                                            />
                                          )}
                                          {job.outputs.map((artifact) => (
                                            <HStack
                                              key={artifact.path}
                                              gap={2}
                                              vAlign="center"
                                            >
                                              <Badge
                                                label={
                                                  artifact.kind === "video"
                                                    ? t("videoArtifact")
                                                    : t("subtitleArtifact")
                                                }
                                                variant={
                                                  artifact.kind === "video"
                                                    ? "info"
                                                    : "teal"
                                                }
                                              />
                                              <Text
                                                type="supporting"
                                                color="secondary"
                                              >
                                                {artifact.path}
                                              </Text>
                                            </HStack>
                                          ))}
                                          <Divider />
                                        </VStack>
                                      );
                                    })}
                                  </VStack>
                                ))}

                              {activeDrawerTab === "outputs" &&
                                (completedOutputs.length === 0 ? (
                                  <EmptyState
                                    title={t("noOutputsTitle")}
                                    description={t("noOutputsDesc")}
                                    isCompact
                                  />
                                ) : (
                                  <List density="compact">
                                    {completedOutputs.map((entry) => (
                                      <ListItem
                                        key={`${entry.jobId}-${entry.artifact.path}`}
                                        label={entry.artifact.path}
                                        description={`Job ${entry.jobId} · ${entry.artifact.kind === "video" ? t("videoArtifact") : t("subtitleArtifact")}`}
                                        startContent={
                                          <Icon
                                            icon={
                                              entry.artifact.kind === "video"
                                                ? FilmIcon
                                                : DocumentTextIcon
                                            }
                                            size="sm"
                                          />
                                        }
                                        endContent={
                                          entry.privateMode ? (
                                            <Badge label={t("private")} variant="purple" />
                                          ) : undefined
                                        }
                                      />
                                    ))}
                                  </List>
                                ))}

                              {activeDrawerTab === "activity" &&
                                (activityLog.length === 0 ? (
                                  <EmptyState
                                    title={t("noActivityTitle")}
                                    description={t("noActivityDesc")}
                                    isCompact
                                  />
                                ) : (
                                  <List density="compact">
                                    {activityLog.map((line, index) => (
                                      <ListItem
                                        key={`${index}-${line}`}
                                        label={line}
                                      />
                                    ))}
                                  </List>
                                ))}
                            </StackItem>
                          </Stack>
                        )}
                      </Stack>
                    </LayoutContent>
                  }
                  end={
                    isMobile ? undefined : (
                      <>
                        <ResizeHandle
                          direction="horizontal"
                          hasDivider
                          isReversed
                          isAlwaysVisible={false}
                          resizable={endPanel.props}
                          label="Resize Export inspector"
                        />
                        {!endPanel.isCollapsed && (
                          <LayoutPanel
                            width={endPanel.size}
                            hasDivider={false}
                            padding={4}
                          >
                            <Stack
                              direction="vertical"
                              gap={3}
                              style={styles.propertiesPanel}
                            >
                              <SegmentedControl
                                label={t("inspector")}
                                value={activeInspectorTab}
                                onChange={setActiveInspectorTab}
                                size="sm"
                                layout="fill"
                              >
                                <SegmentedControlItem
                                  label={t("export")}
                                  value="export"
                                />
                                <SegmentedControlItem
                                  label={t("pipeline")}
                                  value="pipeline"
                                />
                                <SegmentedControlItem
                                  label={t("subtitles")}
                                  value="subtitles"
                                />
                              </SegmentedControl>

                              <Stack
                                direction="vertical"
                                gap={3}
                                style={styles.propertiesContent}
                              >
                              {enginesLoaded &&
                                isTauriRuntime() &&
                                !hasAnyInstalledEngine && (
                                  <Banner
                                    status="info"
                                    title={t("noEnginesTitle")}
                                    description={t("noEnginesDesc")}
                                    endContent={
                                      <Button
                                        label={t("goToEngines")}
                                        size="sm"
                                        variant="primary"
                                        onClick={onOpenEngineSettings}
                                      />
                                    }
                                  />
                                )}
                              {activeInspectorTab === "export" ? (
                                <VStack gap={3}>
                                  <VStack gap={2}>
                                    <HStack hAlign="between" vAlign="center">
                                      <Heading
                                        level={3}
                                        accessibilityLevel={2}
                                      >
                                        {t("tier")}
                                      </Heading>
                                      <Badge
                                        label={
                                          hardwareTierInfo
                                            ? hardwareTierInfo.detected
                                              ? hardwareTierInfo.tier_label
                                              : `${hardwareTierInfo.tier_label} (${t("fallback")})`
                                            : t("detecting")
                                        }
                                        variant={
                                          hardwareTierInfo?.detected
                                            ? "info"
                                            : "neutral"
                                        }
                                      />
                                    </HStack>
                                    {hardwareTierInfo && (
                                      <Text type="supporting" color="secondary">
                                        {hardwareTierInfo.detected
                                          ? `${hardwareTierInfo.gpu_name ? `${hardwareTierInfo.gpu_name} · ` : ""}${hardwareTierInfo.compute_backend === "rocm" ? `ROCm${hardwareTierInfo.gpu_arch ? ` (${hardwareTierInfo.gpu_arch})` : ""} · ` : ""}VRAM: ${hardwareTierInfo.total_vram_mb} MiB total · ${hardwareTierInfo.available_vram_mb} MiB free`
                                          : t("tierMissing")}
                                      </Text>
                                    )}
                                    <Text>{t("hardware")}</Text>
                                    <Text type="supporting" color="secondary">
                                      {t("memory")} · {resources?.detected
                                        ? (resources.available_vram_mb / 1024).toFixed(1) + " / " + resources.total_ram_gb + " GB"
                                        : t("unknown")}
                                    </Text>
                                    {lowVram && <Banner status="warning" title={t("lowVram")} />}
                                    <HStack gap={1} wrap="wrap">
                                      {(["fast", "balanced", "max_quality"] as const).map(goal => (
                                        <Button key={goal} label={t(goal)} size="sm"
                                          tooltip={t(`${goal}Hint`)}
                                          variant={activePresetGoal === goal ? "primary" : "secondary"}
                                          onClick={() => applyPreset(goal)} />
                                      ))}
                                    </HStack>
                                    <Button
                                      label={t("applyShort")}
                                      tooltip={t("applyHint")}
                                      size="sm"
                                      variant="secondary"
                                      icon={
                                        <Icon icon={SparklesIcon} size="xsm" />
                                      }
                                      isDisabled={!hardwareTierInfo}
                                      onClick={handleApplyTierPresets}
                                    />
                                  </VStack>

                                  <Divider />

                                  <VStack gap={1}>
                                    <HStack hAlign="between" vAlign="center">
                                      <Heading
                                        level={3}
                                        accessibilityLevel={2}
                                      >
                                        {t("active")}
                                      </Heading>
                                      <Badge
                                        label={
                                          missingActiveEngines.length === 0
                                            ? t("ready")
                                            : t("required")
                                        }
                                        variant={
                                          missingActiveEngines.length === 0
                                            ? "success"
                                            : "warning"
                                        }
                                      />
                                    </HStack>
                                    <Text type="supporting" color="secondary">
                                      {[
                                        ...activeStageOrder.map((stage, idx) => {
                                          const eid =
                                            selectedEngineIdForStage(stage);
                                          return `${idx + 1}. ${t(stageNames[stage])} (${ENGINE_LABELS[eid] ?? eid})`;
                                        }),
                                        ...(subtitleEnabled
                                          ? [`STT (${sttEngineId})`]
                                          : []),
                                      ].join(" -> ") || t("inactive")}
                                    </Text>
                                    {missingActiveEngines.length > 0 && (
                                      <Button
                                        label={t("engines")}
                                        size="sm"
                                        variant="secondary"
                                        icon={
                                          <Icon
                                            icon={WrenchScrewdriverIcon}
                                            size="xsm"
                                          />
                                        }
                                        onClick={onOpenEngineSettings}
                                      />
                                    )}
                                  </VStack>

                                  <Divider />

                                  <Selector
                                    label={t(isAmf ? "codecAmf" : "codec")} labelTooltip={t("codecHint")}
                                    value={codec}
                                    onChange={(val) => {
                                      if (
                                        val === "hevc" ||
                                        (val === "av1" && av1Supported) ||
                                        val === "h264"
                                      ) {
                                        markManualEdit();
                                        setCodec(val);
                                      }
                                    }}
                                    options={codecOptions}
                                  />

                                  <MetadataList style={styles.metadataCompact}>
                                    <MetadataListItem label={t("audio")}>
                                      {t("passthrough")}
                                    </MetadataListItem>
                                  </MetadataList>

                                  <VStack gap={2}>
                                    <Selector label={t("checkpoint")} labelTooltip={t(isAmf ? "checkpointHintAmf" : "checkpointHint")} value={checkpointMode}
                                      options={[
                                        { value: "lossless_ffv1", label: t("lossless") },
                                        { value: "near_lossless_nvenc", label: t(isAmf ? "nearAmf" : "near") },
                                      ]}
                                      onChange={value => persist({
                                        checkpointMode: value === "near_lossless_nvenc" ? value : "lossless_ffv1",
                                      })}
                                    />
                                    <Selector label={t("power")} labelTooltip={t("powerHint")} value={powerEventsReady ? powerAction : "none"}
                                      isDisabled={!powerEventsReady}
                                      disabledMessage={t("unsupported")}
                                      options={ (["none", "sleep", "shutdown"] as const).map(value => ({ value, label: t(value) })) }
                                      onChange={value => persist({ powerAction: value as PowerAction })}
                                    />
                                    {powerEventsReady && powerAction !== "none" && (
                                      <Switch label={t("successOnly")} value={onlyIfAllSucceeded}
                                        onChange={value => persist({ onlyIfAllSucceeded: value })}
                                      />
                                    )}
                                    <Switch label={t("same")} value={sameAsSource}
                                      onChange={value => persist({ sameAsSource: value })}
                                    />
                                    <TextInput
                                      isDisabled={sameAsSource}
                                      label={t("output")}
                                      value={sameAsSource ? sourceDirectory(sourcePath) : outputDirectory}
                                      onChange={setOutputDirectory}
                                      placeholder={t("output")}
                                      size="sm"
                                    />
                                    <Button
                                      label={t("choose")}
                                      size="sm"
                                      variant="secondary"
                                      icon={
                                        <Icon
                                          icon={FolderOpenIcon}
                                          size="xsm"
                                        />
                                      }
                                      isDisabled={sameAsSource}
                                      onClick={handleBrowseOutputDir}
                                    />
                                  </VStack>

                                  <Divider />

                                  <VStack gap={2}>
                                    <Switch
                                      label={t("private")} labelTooltip={[t("privateHint"), t("privacy"), t("guideRecovery")].join(" ")}
                                      description={t("privacy")}
                                      value={privateMode}
                                      onChange={manualChange(onPrivateModeChange)}
                                      labelPosition="start"
                                      labelSpacing="spread"
                                    />
                                    {privateMode && (
                                      <HStack gap={2} vAlign="center">
                                        <Icon
                                          icon={ShieldCheckIcon}
                                          size="sm"
                                        />
                                        <Badge
                                          label={t("private")}
                                          variant="purple"
                                        />
                                      </HStack>
                                    )}
                                  </VStack>
                                </VStack>
                              ) : activeInspectorTab === "pipeline" ? (
                                <VStack gap={3}>
                                  <HStack hAlign="between" vAlign="center">
                                    <Heading level={3} accessibilityLevel={2}>
                                      {t("order")}
                                    </Heading>
                                    <Button
                                      label={t("defaultOrder")}
                                      size="sm"
                                      variant="ghost"
                                      onClick={handleRestoreDefaultOrder}
                                    />
                                  </HStack>

                                  {hardwareTierInfo && (
                                    <HStack hAlign="between" vAlign="center" gap={2} wrap="wrap">
                                      <Text type="supporting" color="secondary">
                                        {t("tier")} · {hardwareTierInfo.tier_label}
                                        {hardwareTierInfo.detected
                                          ? ` (${hardwareTierInfo.total_vram_mb} MiB)`
                                          : ` (${t("fallback")})`}
                                      </Text>
                                      <Button
                                        label={t("applyShort")}
                                        tooltip={t("applyHint")}
                                        size="sm"
                                        variant="secondary"
                                        onClick={handleApplyTierPresets}
                                      />
                                    </HStack>
                                  )}

                                  <Divider />

                                  {stageOrder.map((stage, index) => {
                                    const title = t(stageNames[stage]);
                                    const activeEngineId =
                                      selectedEngineIdForStage(stage);
                                    const activeEngineName =
                                      ENGINE_LABELS[activeEngineId] ??
                                      activeEngineId;
                                    const isEnabled = enabledStages[stage];
                                    const engineItem =
                                      enginesById.get(activeEngineId);
                                    return (
                                      <VStack key={stage} gap={2}>
                                        <HStack
                                          hAlign="between"
                                          vAlign="center"
                                          gap={2}
                                        >
                                          <StackItem size="fill">
                                            <Switch
                                              label={`${index + 1}. ${title}`}
                                              labelTooltip={t(`${stageNames[stage]}Hint`)}
                                              description={activeEngineName}
                                              value={isEnabled}
                                              onChange={(checked) =>
                                                handleToggleStage(
                                                  stage,
                                                  checked
                                                )
                                              }
                                              size="sm"
                                            />
                                          </StackItem>
                                          <HStack gap={1} vAlign="center">
                                            <Button
                                              label={t("up") + " · " + title}
                                              size="sm"
                                              variant="ghost"
                                              isIconOnly
                                              isDisabled={index === 0}
                                              icon={
                                                <Icon
                                                  icon={ArrowUpIcon}
                                                  size="xsm"
                                                />
                                              }
                                              onClick={() =>
                                                handleMoveStage(index, -1)
                                              }
                                            />
                                            <Button
                                              label={t("down") + " · " + title}
                                              size="sm"
                                              variant="ghost"
                                              isIconOnly
                                              isDisabled={
                                                index === stageOrder.length - 1
                                              }
                                              icon={
                                                <Icon
                                                  icon={ArrowDownIcon}
                                                  size="xsm"
                                                />
                                              }
                                              onClick={() =>
                                                handleMoveStage(index, 1)
                                              }
                                            />
                                          </HStack>
                                        </HStack>

                                        {isEnabled && (
                                          <VStack gap={2}>
                                            <HStack
                                              hAlign="between"
                                              vAlign="center"
                                            >
                                              <Text
                                                type="supporting"
                                                color="secondary"
                                              >
                                                {t("status")}{" "}
                                                {engineItem?.installed
                                                  ? t("installed")
                                                  : t("required")}
                                              </Text>
                                              {engineItem && (
                                                <Text
                                                  type="supporting"
                                                  color="secondary"
                                                >
                                                  {t("minVram")}{" "}
                                                  {engineItem.min_vram_mb} MB
                                                </Text>
                                              )}
                                            </HStack>

                                            {stage === "watermark_removal" && (
                                              <VStack gap={2}>
                                                <Selector
                                                  label={t("watermarkEngine")} labelTooltip={t("watermarkHint")}
                                                  value={watermarkEngineId}
                                                  onChange={(val) => {
                                                    if (
                                                      val ===
                                                        "watermark-lama" ||
                                                      val === "watermark-propainterx" ||
                                                      val ===
                                                        "watermark-diffueraser"
                                                    ) {
                                                      markManualEdit();
                                                      setWatermarkEngineId(val);
                                                    }
                                                  }}
                                                  options={
                                                    WATERMARK_ENGINE_OPTIONS
                                                  }
                                                  size="sm"
                                                />
                                                <Text>{t("mask")} · {maskRegions.length}</Text>
                                                {isPainter && (
                                                  <>
                                                    <Switch label={t("keep")} labelTooltip={t("keepHint")} value={keepMode} onChange={changeMode} />
                                                    <DetectionOptions
                                                      showDeveloperOptions={showDeveloperOptions}
                                                      value={detection}
                                                      onChange={manualChange(setDetection)}
                                                      missingTargets={!autoDetect}
                                                    />
                                                    <PainterOptions value={painter} onChange={manualChange(setPainterEdits)} />
                                                  </>
                                                )}
                                                <NumberInput
                                                  label={t("crop")}
                                                  value={cropPadding}
                                                  onChange={(val) => {
                                                    markManualEdit();
                                                    setCropPadding(val);
                                                  }}
                                                  min={0}
                                                  max={256}
                                                  step={8}
                                                  units={t("pixels")}
                                                  size="sm"
                                                  isIntegerOnly
                                                />
                                                {watermarkEngineId ===
                                                  "watermark-diffueraser" && (
                                                  <VStack gap={2}>
                                                    <NumberInput
                                                      label="Chunk frames"
                                                      value={diffuChunkFrames}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setDiffuChunkFrames(
                                                          val
                                                        );
                                                      }}
                                                      min={1}
                                                      max={64}
                                                      step={1}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <NumberInput
                                                      label="Max image size"
                                                      value={diffuMaxImgSize}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setDiffuMaxImgSize(val);
                                                      }}
                                                      min={256}
                                                      max={4096}
                                                      step={64}
                                                      units={t("pixels")}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <NumberInput
                                                      label="Inference steps"
                                                      value={
                                                        diffuInferenceSteps
                                                      }
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setDiffuInferenceSteps(
                                                          val
                                                        );
                                                      }}
                                                      min={1}
                                                      max={50}
                                                      step={1}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <TextInput
                                                      label="Model weights path (optional)"
                                                      value={diffuModelPath}
                                                      onChange={manualChange(setDiffuModelPath)}
                                                      placeholder="Default app data cache"
                                                      size="sm"
                                                    />
                                                  </VStack>
                                                )}
                                                {showDeveloperOptions && (
                                                  <Switch
                                                    label={t("dryWatermark")}
                                                    labelTooltip={t("dryHint")}
                                                    value={dryRunInpaint}
                                                    onChange={manualChange(setDryRunInpaint)}
                                                    labelPosition="start"
                                                    labelSpacing="spread"
                                                    size="sm"
                                                  />
                                                )}
                                              </VStack>
                                            )}

                                            {stage === "mosaic_restoration" && (
                                              <VStack gap={2}>
                                                <Selector
                                                  label={t("mosaicEngine")} labelTooltip={t("mosaicHint")}
                                                  value={mosaicEngineId}
                                                  onChange={(val) => {
                                                    if (
                                                      val ===
                                                        "mosaic-kukkiri-kiyo-v4" ||
                                                      val ===
                                                        "mosaic-kukkiri-kiyo-ltx-v12"
                                                    ) {
                                                      markManualEdit();
                                                      setMosaicEngineId(val);
                                                    }
                                                  }}
                                                  options={MOSAIC_ENGINE_OPTIONS}
                                                  size="sm"
                                                />
                                                <Selector
                                                  label={t("sensitivity")}
                                                  value={mosaicSensitivity}
                                                  onChange={(val) => {
                                                    if (
                                                      val === "low" ||
                                                      val === "medium" ||
                                                      val === "high"
                                                    ) {
                                                      markManualEdit();
                                                      setMosaicSensitivity(val);
                                                    }
                                                  }}
                                                  options={sensitivityOptions}
                                                  size="sm"
                                                />
                                                {mosaicEngineId ===
                                                  "mosaic-kukkiri-kiyo-ltx-v12" && (
                                                  <VStack gap={2}>
                                                    <Banner
                                                      status="warning"
                                                      title="LTX-2.5 weights & memory"
                                                      description="Approx. 17 GB weights download, 32 GB RAM recommended, LTX-2.x Community License."
                                                    />
                                                    <Selector
                                                      label="Staged mode"
                                                      value={ltxStagedMode}
                                                      onChange={(val) => {
                                                        if (
                                                          val === "auto" ||
                                                          val === "single" ||
                                                          val === "staged"
                                                        ) {
                                                          markManualEdit();
                                                          setLtxStagedMode(val);
                                                        }
                                                      }}
                                                      options={
                                                        LTX_STAGED_MODE_OPTIONS
                                                      }
                                                      size="sm"
                                                    />
                                                    <NumberInput
                                                      label="Staged passes"
                                                      value={ltxStagedPasses}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setLtxStagedPasses(val);
                                                      }}
                                                      min={1}
                                                      max={8}
                                                      step={1}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                  </VStack>
                                                )}
                                                <Switch
                                                  label={t("skipCheck")}
                                                  description={t("skipNote")}
                                                  value={mosaicSkipCheck}
                                                  onChange={manualChange(setMosaicSkipCheck)}
                                                  labelPosition="start"
                                                  labelSpacing="spread"
                                                  size="sm"
                                                />
                                                {showDeveloperOptions && (
                                                  <Switch
                                                    label={t("dryMosaic")}
                                                    labelTooltip={t("dryHint")}
                                                    value={dryRunRestore}
                                                    onChange={manualChange(setDryRunRestore)}
                                                    labelPosition="start"
                                                    labelSpacing="spread"
                                                    size="sm"
                                                  />
                                                )}
                                              </VStack>
                                            )}

                                            {stage === "upscaling" && (
                                              <VStack gap={2}>
                                                <Selector
                                                  label={t("upscaleEngine")} labelTooltip={t("upscaleHint")}
                                                  value={upscaleEngineId}
                                                  onChange={(val) => {
                                                    if (
                                                      val === "upscale-tspan" ||
                                                      val === "upscale-flashvsr-plus" ||
                                                      val ===
                                                        "upscale-seedvr2-3b" ||
                                                      val ===
                                                        "upscale-seedvr2-7b"
                                                    ) {
                                                      markManualEdit();
                                                      setUpscaleEngineId(val);
                                                      if (
                                                        hardwareTierInfo &&
                                                        (val ===
                                                          "upscale-seedvr2-3b" ||
                                                          val ===
                                                            "upscale-seedvr2-7b")
                                                      ) {
                                                        applySeedVr2Preset(
                                                          hardwareTierInfo,
                                                          val,
                                                          false
                                                        );
                                                      }
                                                    }
                                                  }}
                                                  options={
                                                    UPSCALE_ENGINE_OPTIONS
                                                  }
                                                  size="sm"
                                                />
                                                {upscaleEngineId !== "upscale-flashvsr-plus" && <Selector
                                                  label="Upscale Factor"
                                                  value={String(tspanScale)}
                                                  onChange={(val) => {
                                                    if (
                                                      val === "2" ||
                                                      val === "4"
                                                    ) {
                                                      markManualEdit();
                                                      setTspanScale(
                                                        Number(
                                                          val
                                                        ) as TspanScale
                                                      );
                                                    }
                                                  }}
                                                  options={scaleOptions}
                                                  size="sm"
                                                />}
                                                {upscaleEngineId === "upscale-flashvsr-plus" ? (
                                                  <FlashOptions value={flash} onChange={manualChange(setFlash)} />
                                                ) : upscaleEngineId === "upscale-tspan" ? (
                                                  <VStack gap={2}>
                                                    <NumberInput
                                                      label="Tile size"
                                                      labelTooltip={t("tileHint")}
                                                      value={tspanTileSize}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setTspanTileSize(val);
                                                      }}
                                                      min={64}
                                                      max={2048}
                                                      step={64}
                                                      units={t("pixels")}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <NumberInput
                                                      label="Tile overlap"
                                                      labelTooltip={t("overlapHint")}
                                                      value={tspanTileOverlap}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setTspanTileOverlap(
                                                          val
                                                        );
                                                      }}
                                                      min={0}
                                                      max={1023}
                                                      step={8}
                                                      units={t("pixels")}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <TextInput
                                                      label="Model weights path (optional)"
                                                      value={tspanModelPath}
                                                      onChange={manualChange(setTspanModelPath)}
                                                      placeholder="Default app data cache"
                                                      size="sm"
                                                    />
                                                  </VStack>
                                                ) : (
                                                  <VStack gap={2}>
                                                    <Banner
                                                      status="info"
                                                      title="SeedVR2 runtime & 16 GB VRAM note"
                                                      description="Keep VAE decode tile <= 512 on 16 GB VRAM. Real inference requires the NumZ SeedVR2 runtime package and local model weights."
                                                    />
                                                    <Selector
                                                      label="Precision"
                                                      labelTooltip={t("precisionHint")}
                                                      value={seedPrecision}
                                                      onChange={(val) => {
                                                        if (
                                                          val === "fp8" ||
                                                          val === "bf16" ||
                                                          val === "fp16"
                                                        ) {
                                                          markManualEdit();
                                                          setSeedPrecision(val);
                                                        }
                                                      }}
                                                      options={
                                                        SEEDVR2_PRECISION_OPTIONS
                                                      }
                                                      size="sm"
                                                    />
                                                    <Selector
                                                      label="Color correction"
                                                      labelTooltip={t("colorHint")}
                                                      value={
                                                        seedColorCorrection
                                                      }
                                                      onChange={(val) => {
                                                        if (
                                                          val === "lab" ||
                                                          val === "none"
                                                        ) {
                                                          markManualEdit();
                                                          setSeedColorCorrection(
                                                            val
                                                          );
                                                        }
                                                      }}
                                                      options={
                                                        SEEDVR2_COLOR_CORRECTION_OPTIONS
                                                      }
                                                      size="sm"
                                                    />
                                                    <NumberInput
                                                      label="VAE encode tile size"
                                                      labelTooltip={t("tileHint")}
                                                      value={seedEncodeTile}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setSeedEncodeTile(val);
                                                      }}
                                                      min={128}
                                                      max={2048}
                                                      step={64}
                                                      units={t("pixels")}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <NumberInput
                                                      label="VAE decode tile size"
                                                      labelTooltip={t("tileHint")}
                                                      value={seedDecodeTile}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setSeedDecodeTile(val);
                                                      }}
                                                      min={128}
                                                      max={512}
                                                      step={64}
                                                      units={t("pixels")}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <NumberInput
                                                      label="VAE overlap"
                                                      labelTooltip={t("overlapHint")}
                                                      value={seedVaeOverlap}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setSeedVaeOverlap(val);
                                                      }}
                                                      min={0}
                                                      max={511}
                                                      step={16}
                                                      units={t("pixels")}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <Selector
                                                      label="Batch size (4n+1)"
                                                      labelTooltip={t("batchHint")}
                                                      value={String(
                                                        seedBatchSize
                                                      )}
                                                      onChange={(val) => {
                                                        const parsed =
                                                          Number(val);
                                                        if (
                                                          isValidFourNPlusOne(
                                                            parsed
                                                          )
                                                        ) {
                                                          markManualEdit();
                                                          setSeedBatchSize(
                                                            parsed
                                                          );
                                                        }
                                                      }}
                                                      options={
                                                        SEEDVR2_BATCH_SIZE_OPTIONS
                                                      }
                                                      size="sm"
                                                    />
                                                    <NumberInput
                                                      label="Blocks to swap"
                                                      value={seedBlocksToSwap}
                                                      onChange={(val) => {
                                                        markManualEdit();
                                                        setSeedBlocksToSwap(
                                                          val
                                                        );
                                                      }}
                                                      min={0}
                                                      max={32}
                                                      step={1}
                                                      size="sm"
                                                      isIntegerOnly
                                                    />
                                                    <TextInput
                                                      label="Model weights path (optional)"
                                                      value={seedModelPath}
                                                      onChange={manualChange(setSeedModelPath)}
                                                      placeholder="Default app data cache"
                                                      size="sm"
                                                    />
                                                  </VStack>
                                                )}
                                                {showDeveloperOptions && (
                                                  <Switch
                                                    label={t("dryUpscale")}
                                                    labelTooltip={t("dryHint")}
                                                    value={dryRunUpscale}
                                                    onChange={manualChange(setDryRunUpscale)}
                                                    labelPosition="start"
                                                    labelSpacing="spread"
                                                    size="sm"
                                                  />
                                                )}
                                              </VStack>
                                            )}
                                          </VStack>
                                        )}
                                        <Divider />
                                      </VStack>
                                    );
                                  })}

                                  <List density="compact">
                                    <ListItem
                                      label={t("encode")}
                                      description={`${isAmf ? "AMD VCE" : "NVENC"} ${codec.toUpperCase()} + ${t("finalEncodeDesc")}`}
                                      startContent={
                                        <Icon icon={FilmIcon} size="sm" />
                                      }
                                    />
                                  </List>

                                  {missingActiveEngines.length > 0 && (
                                    <Button
                                      label={t("installMissing")}
                                      size="sm"
                                      variant="secondary"
                                      icon={
                                        <Icon icon={CpuChipIcon} size="xsm" />
                                      }
                                      onClick={onOpenEngineSettings}
                                    />
                                  )}

                                  <Divider />

                                  <VStack gap={2}>
                                    <Button
                                      label={t("advancedOptions")}
                                      size="sm"
                                      variant="ghost"
                                      onClick={() =>
                                        setShowAdvancedPanel((prev) => !prev)
                                      }
                                    />
                                    {(showAdvancedPanel || showDeveloperOptions) && (
                                      <Switch
                                        label={t("developerOptions")}
                                        labelTooltip={t("dryHint")}
                                        value={showDeveloperOptions}
                                        onChange={toggleDeveloperOptions}
                                        size="sm"
                                      />
                                    )}
                                  </VStack>
                                </VStack>
                              ) : null}

                              {activeInspectorTab === "subtitles" && (
                                <VStack gap={3}>
                                  <Heading level={3} accessibilityLevel={2}>
                                    {t("subtitleSectionTitle")}
                                  </Heading>
                                  <Switch
                                    label={t("enableSubtitles")} labelTooltip={t("speechHint")}
                                    description={t("subtitleSectionDesc")}
                                    value={subtitleEnabled}
                                    onChange={manualChange(setSubtitleEnabled)}
                                    labelPosition="start"
                                    labelSpacing="spread"
                                    size="sm"
                                  />
                                  {subtitleEnabled && (
                                    <VStack gap={3}>
                                      <Selector
                                        label={t("sttEngine")}
                                        labelTooltip={t("speechHint")}
                                        value={sttEngineId}
                                        onChange={(val) => {
                                          if (
                                            val === "stt-kotoba-whisper" ||
                                            val === "stt-whisperx"
                                          ) {
                                            markManualEdit();
                                            setSttEngineId(val);
                                          }
                                        }}
                                        options={STT_ENGINE_OPTIONS}
                                        size="sm"
                                      />
                                      <HStack gap={2}>
                                        <StackItem size="fill">
                                          <TextInput
                                            label={t("sourceLang")}
                                            value={sourceLanguage}
                                            onChange={manualChange(setSourceLanguage)}
                                            placeholder="ja"
                                            size="sm"
                                          />
                                        </StackItem>
                                        <StackItem size="fill">
                                          <TextInput
                                            label={t("targetLang")}
                                            value={targetLanguage}
                                            onChange={manualChange(setTargetLanguage)}
                                            placeholder="ko"
                                            size="sm"
                                          />
                                        </StackItem>
                                      </HStack>
                                      {showDeveloperOptions && (
                                        <Switch
                                          label={t("dryStt")}
                                          labelTooltip={t("dryHint")}
                                          value={dryRunStt}
                                          onChange={manualChange(setDryRunStt)}
                                          labelPosition="start"
                                          labelSpacing="spread"
                                          size="sm"
                                        />
                                      )}
                                      <Divider />
                                      <Selector
                                        label={t("remoteProfile")}
                                        labelTooltip={t("translationHint")}
                                        value={remoteProfileId}
                                        onChange={(val) => {
                                          markManualEdit();
                                          setRemoteProfileId(val ?? "");
                                          setRemoteApproval(null);
                                        }}
                                        options={remoteProfileOptions}
                                        size="sm"
                                      />
                                      <Selector
                                        label={t("localProfile")}
                                        labelTooltip={t("translationHint")}
                                        value={localProfileId}
                                        onChange={(val) => {
                                          markManualEdit();
                                          setLocalProfileId(val ?? "");
                                        }}
                                        options={localProfileOptions}
                                        size="sm"
                                      />
                                      <Switch
                                        label={t("localOnly")}
                                        description={t("localOnlyDesc")}
                                        value={localOnly}
                                        onChange={(checked) => {
                                          markManualEdit();
                                          setLocalOnly(checked);
                                          setRemoteApproval(null);
                                        }}
                                        labelPosition="start"
                                        labelSpacing="spread"
                                        size="sm"
                                      />
                                      <Selector
                                        label={t("termDict")}
                                        value={dictionaryName}
                                        onChange={manualChange(value => setDictionaryName(value ?? ""))}
                                        options={dictionaryOptions}
                                        size="sm"
                                      />
                                      <Button
                                        label={t("manageProfiles")}
                                        size="sm"
                                        variant="secondary"
                                        onClick={onOpenEngineSettings}
                                      />
                                      {privateMode && remoteProfileId && !localOnly && (
                                        <VStack gap={2}>
                                          <Banner
                                            status="warning"
                                            title="Remote translation blocked in Private Mode"
                                            description={batch.length > 1 ? t("privateBatch") : "Allow this destination for one job only: " + (remoteOrigin ?? "Invalid HTTPS origin")}
                                          />
                                          <Switch
                                            label="Allow Remote Translation for This Job Only (Not Saved)"
                                            value={!!approval}
                                            isDisabled={!remoteOrigin || batch.length > 1 || !sourcePath.trim() || isSubmittingJob}
                                            onChange={enabled => setRemoteApproval(enabled && remoteOrigin ? {
                                              profileId: remoteProfileId, origin: remoteOrigin, source: sourcePath.trim(), id: crypto.randomUUID(),
                                            } : null)}
                                            labelPosition="start"
                                            labelSpacing="spread"
                                            size="sm"
                                          />
                                        </VStack>
                                      )}
                                      <Divider />
                                      <Heading level={4} accessibilityLevel={3}>
                                        {t("subtitleOutputs")}
                                      </Heading>
                                      <Switch
                                        label={t("writeSrt")}
                                        value={writeSrt}
                                        onChange={manualChange(setWriteSrt)}
                                        labelPosition="start"
                                        labelSpacing="spread"
                                        size="sm"
                                      />
                                      <Switch
                                        label={t("dualSubtitles")}
                                        value={dualSubtitles}
                                        onChange={manualChange(setDualSubtitles)}
                                        labelPosition="start"
                                        labelSpacing="spread"
                                        size="sm"
                                      />
                                      <Switch
                                        label={t("softMux")}
                                        description={
                                          activeStageOrder.length === 0
                                            ? t("softMuxDisabledDesc")
                                            : t("softMuxEnabledDesc")
                                        }
                                        value={softMux}
                                        isDisabled={activeStageOrder.length === 0}
                                        onChange={manualChange(setSoftMux)}
                                        labelPosition="start"
                                        labelSpacing="spread"
                                        size="sm"
                                      />
                                    </VStack>
                                  )}
                                </VStack>
                              )}
                              </Stack>

                              <Divider />

                              <Stack
                                direction="vertical"
                                gap={2}
                                style={styles.propertyActions}
                              >
                                <Button
                                  label={t("run")}
                                  variant="primary"
                                  icon={<Icon icon={PlayIcon} size="sm" />}
                                  isLoading={isSubmittingJob}
                                  isDisabled={isProbing || isSubmittingJob}
                                  onClick={handleSubmitJob}
                                />
                                <Button
                                  label={t("preview")}
                                  variant="secondary"
                                  icon={<Icon icon={EyeIcon} size="sm" />}
                                  isLoading={isRunningPreview}
                                  isDisabled={
                                    isRunningPreview || hasRunningJob
                                  }
                                  tooltip={
                                    hasRunningJob
                                      ? t("busy")
                                      : undefined
                                  }
                                  onClick={handleRunPreviewSample}
                                />
                              </Stack>
                            </Stack>
                          </LayoutPanel>
                        )}
                      </>
                    )
                  }
                />
              </LayoutContent>
            }
          />
        </LayoutContent>
      }
    />
  );
}
