import { useTranslation } from "../../lib/language";
import { defaultEnabled, macEnabled, exportCodecs, macMemoryWarning, macVideoError, needsMacH264 } from "../../lib/platform";
import { clampTimecode, clipTime, parseTimecode, formatTimecode } from "../../lib/timecode";
import { painterPreset, recommendPreset, type PresetGoal } from "../../lib/hardwarePresets";
import { readPreferences, outputDirectoryBinding, updatePreferences, saveMaskPreset, deleteMaskPreset } from "../../lib/preferences";
import { approvedFor, httpsOrigin, type RemoteApproval } from "../../lib/remoteApproval";
import { detectionDefaults, detectionInput } from "../../lib/watermarkDetection";
import { editSize, resolveUpscaleOutput, type UpscaleOutput } from "../../lib/upscaleOutput";
import { flashDefaults, painterDefaults } from "../../components/StageOptions";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useToast } from "@astryxdesign/core/Toast";
import {
  detectHardwareTier, extractPreviewFrame, formatFps, getSystemResources, isTauriRuntime,
  onVideoDrop, pickDirectory, pickVideoFile, probeMedia,
} from "../../lib/tauriBridge";
import type {
  EngineCatalogItem, HardwareTierInfo, LtxStagedMode, MediaInfo, MosaicEngineId, MosaicSensitivity,
  NormalizedMaskRegion, NvencCodec, OperationSnapshot, PreviewSampleResponse, SeedVr2ColorCorrection,
  SeedVr2Precision, SttEngineId, SubtitleJobInput, SystemResourcesInfo, UpscaleEngineId,
  VideoStage, VideoStageInput, WatermarkEngineId,
} from "../../lib/types";
import { DEFAULT_STAGE_ORDER, ENGINE_LABELS, UPSCALE_ENGINE_OPTIONS, type WorkbenchPageProps } from "./types";
import { isValidFourNPlusOne, pipelineError } from "./selectors";

function macEngineOptions<T extends WatermarkEngineId | MosaicEngineId | UpscaleEngineId | SttEngineId>(
  catalog: ReadonlyMap<string, EngineCatalogItem>, stage: EngineCatalogItem["stage"], ids: T[],
) {
  return ids.flatMap(id => {
    const engine = catalog.get(id);
    return engine?.stage === stage && engine.compute_backend === "apple_mps"
      ? [{ label: engine.display_name, value: id }] : [];
  });
}

const macDiffuSettings = {
  crop_padding: 0, chunk_frames: 22, max_img_size: 512, num_inference_steps: 2,
  model_path: null, dry_run_inpaint: false,
} as const;

const macLtxSettings = {
  staged_mode: "single", staged_passes: 1, skip_check: false, dry_run_restore: false,
} as const;

const macSeedSettings = {
  precision: "fp16", attention: "sdpa", color_correction: "none",
  vae_encode_tile_size: 128, vae_decode_tile_size: 128, vae_overlap: 32,
  batch_size: 1, blocks_to_swap: 0, model_path: null, dry_run_upscale: false,
} as const;

const macFlashSettings = {
  mode: "tiny", tile_size: 128, tile_overlap: 8, attention: "sdpa",
  sparse_ratio: 2, local_range: 11, color_fix: true, model_path: null, dry_run_upscale: false,
} as const;

export function useWorkbenchDraft({
  mac, ffmpegStatus, isVisible, operations, engines, enginesLoaded, engineLoadFailed, translationProfiles, termDictionaries, privateMode,
  onAppendActivity,
}: Pick<WorkbenchPageProps,
  "isVisible" | "operations" | "engines" | "enginesLoaded" | "engineLoadFailed" | "translationProfiles" | "termDictionaries" |
  "privateMode" | "onAppendActivity" | "mac" | "ffmpegStatus"
>) {
  const showToast = useToast();
  const toastRef = useRef(showToast);
  toastRef.current = showToast;
  const t = useTranslation();
  const [activePresetGoal, setActivePresetGoal] = useState<PresetGoal | null>(null);
  const [preferences, setPreferences] = useState(readPreferences);
  const [privateOutputDirectory, setPrivateOutputDirectory] = useState("");
  const pickerGeneration = useRef(0);
  const { sameAsSource, onlyIfAllSucceeded, maskPresets } = preferences;
  const checkpointMode = mac ? "lossless_ffv1" as const : preferences.checkpointMode;
  const powerAction = mac ? "none" as const : preferences.powerAction;
  const [presetName, setPresetName] = useState("");
  const [editingKeepZones, setKeepMode] = useState(false);
  const [keepZones, setKeepZones] = useState<NormalizedMaskRegion[]>([]);
  const [userDetection, setDetection] = useState(detectionDefaults);
  const detection = mac ? detectionDefaults : userDetection;
  const [painterEdits, setPainterEdits] = useState<typeof painterDefaults | null>(null);
  const [painterCrop, setPainterCrop] = useState<number | null>(null);
  const [flash, setFlash] = useState(flashDefaults);
  const [resources, setResources] = useState<SystemResourcesInfo | null>();
  const [batch, setBatch] = useState<string[]>([]);
  const [startText, setStartText] = useState("00:00");
  const [endText, setEndText] = useState("00:03");
  const probeGeneration = useRef(0);
  const currentFrame = useRef<number | null>(null);
  const [frameRequest, setFrameRequest] = useState(0);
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
  const [userEnabled, setEnabledStages] = useState<
    Record<VideoStage, boolean> | null
  >(null);
  const platformDefaults = mac ? macEnabled : defaultEnabled;
  const enabledStages = userEnabled ?? platformDefaults;
  const maskReadOnly = mac && !enabledStages.watermark_removal;

  const enginesById = useMemo(() => new Map(engines.map(engine => [engine.id, engine])), [engines]);
  const macWatermarkOptions = useMemo(() =>
    macEngineOptions(enginesById, "watermark_removal", ["watermark-propainterx", "watermark-lama", "watermark-diffueraser"]),
  [enginesById]);
  const [chosenWatermark, setWatermarkEngineId] =
    useState<WatermarkEngineId>("watermark-lama");
  const watermarkEngineId = mac && !macWatermarkOptions.some(option => option.value === chosenWatermark)
    ? "watermark-lama" : chosenWatermark;
  const macDiffu = mac && watermarkEngineId === "watermark-diffueraser";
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
  const painterSettings = painterEdits ?? { ...painterDefaults, ...recommendedPainter };
  // ProPainterX can render the entire mask black with FP16 on MPS.
  const painter = mac ? { ...painterSettings, fp16: false } : painterSettings;
  const [otherCrop, setOtherCrop] = useState(64);
  const cropPadding = macDiffu ? macDiffuSettings.crop_padding : isPainter ? painterCrop ?? recommendedCrop : otherCrop;
  const setCropPadding = isPainter ? setPainterCrop : setOtherCrop;
  const [diffuChunkFrames, setDiffuChunkFrames] = useState(16);
  const [diffuMaxImgSize, setDiffuMaxImgSize] = useState(960);
  const [diffuInferenceSteps, setDiffuInferenceSteps] = useState(2);
  const [diffuModelPath, setDiffuModelPath] = useState("");
  const [userDryRunInpaint, setDryRunInpaint] = useState(false);
  const dryRunInpaint = !macDiffu && userDryRunInpaint;

  const macMosaicOptions = useMemo(() =>
    macEngineOptions(enginesById, "mosaic_restoration", [
      "mosaic-kukkiri-kiyo-v4", "mosaic-lada-basicvsrpp", "mosaic-kukkiri-kiyo-ltx-v12",
    ]).map(option => {
      const blocked = macMemoryWarning(enginesById.get(option.value));
      return { ...option, disabled: !!blocked, description: blocked ? t(blocked)
        : option.value === "mosaic-kukkiri-kiyo-ltx-v12" ? t("macExperimental") : undefined };
    }), [enginesById, t]);
  const [chosenMosaic, setMosaicEngineId] = useState<MosaicEngineId>(
    "mosaic-kukkiri-kiyo-v4"
  );
  const mosaicEngineId = (mac && !macMosaicOptions.some(option => option.value === chosenMosaic)) ||
    (!mac && chosenMosaic === "mosaic-lada-basicvsrpp") ? "mosaic-kukkiri-kiyo-v4" : chosenMosaic;
  const macLtx = mac && mosaicEngineId === "mosaic-kukkiri-kiyo-ltx-v12";
  const [mosaicSensitivity, setMosaicSensitivity] =
    useState<MosaicSensitivity>("high");
  const [ltxStagedMode, setLtxStagedMode] = useState<LtxStagedMode>("auto");
  const [ltxStagedPasses, setLtxStagedPasses] = useState(3);
  const [mosaicSkipCheck, setMosaicSkipCheck] = useState(false);
  const [dryRunRestore, setDryRunRestore] = useState(false);

  const engineName = (id: string) => (mac ? enginesById.get(id)?.display_name : ENGINE_LABELS[id]) ?? id;
  const upscaleOptions = useMemo(() => mac
    ? macEngineOptions(enginesById, "upscaling", [
      "upscale-tspan", "upscale-seedvr2-3b", "upscale-seedvr2-7b", "upscale-flashvsr-plus",
    ]).map(option => {
      if (option.value !== "upscale-seedvr2-7b") return option;
      const blocked = macMemoryWarning(enginesById.get(option.value));
      return { ...option, disabled: !!blocked, description: t(blocked ?? "macExperimental") };
    })
    : UPSCALE_ENGINE_OPTIONS, [mac, enginesById, t]);
  const [chosenUpscale, setUpscaleEngineId] =
    useState<UpscaleEngineId>("upscale-tspan");
  const upscaleEngineId = mac && !upscaleOptions.some(option => option.value === chosenUpscale)
    ? "upscale-tspan" : chosenUpscale;
  const macSeed = mac && (upscaleEngineId === "upscale-seedvr2-3b" || upscaleEngineId === "upscale-seedvr2-7b");
  const [upscaleOutput, setUpscaleOutput] = useState<UpscaleOutput>(2);
  const macFlash = mac && upscaleEngineId === "upscale-flashvsr-plus";
  const output = resolveUpscaleOutput(macSeed || macFlash ? 2 : upscaleOutput, mediaInfo);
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
  const seedSettings = macSeed ? macSeedSettings : {
    precision: seedPrecision, attention: "sdpa" as const,
    color_correction: seedColorCorrection, vae_encode_tile_size: seedEncodeTile,
    vae_decode_tile_size: seedDecodeTile, vae_overlap: seedVaeOverlap,
    batch_size: seedBatchSize, blocks_to_swap: seedBlocksToSwap,
    model_path: seedModelPath.trim() || null, dry_run_upscale: dryRunUpscale,
  };

  const [subtitleEnabled, setSubtitleEnabled] = useState(false);
  const macSpeechOptions = useMemo(() =>
    macEngineOptions(enginesById, "speech_recognition", ["stt-kotoba-whisper", "stt-whisperx"]),
  [enginesById]);
  const [chosenStt, setSttEngineId] = useState<SttEngineId>("stt-kotoba-whisper");
  const sttEngineId = mac && !macSpeechOptions.some(option => option.value === chosenStt)
    ? macSpeechOptions[0]?.value ?? "stt-kotoba-whisper" : chosenStt;
  const sttLabel = mac ? engineName(sttEngineId) : sttEngineId;
  const [userSourceLanguage, setSourceLanguage] = useState<string | null>(null);
  const [targetLanguage, setTargetLanguage] = useState("ko");
  const sourceLanguage = mac && sttEngineId === "stt-kotoba-whisper"
    ? "ja" : userSourceLanguage ?? (mac ? "auto" : "ja");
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
  const [previewStart, setPreviewStart] = useState<number | null>(null);
  const [previewDownloads, setPreviewDownloads] = useState<EngineCatalogItem[]>([]);
  const previewOperation = operations.find(op => op.kind === "preview");
  const isRunningPreview = previewStart !== null || Boolean(previewOperation);
  const [previewReceived, setPreviewReceived] = useState(false);
  useEffect(() => {
    if (previewOperation) setPreviewReceived(true);
  }, [previewOperation]);
  const previewProgress: OperationSnapshot | undefined = previewOperation ?? (previewStart !== null && !previewReceived ? {
    operation_id: "pending-preview", revision: 0, kind: "preview", state: "running",
    phase: "", message: "", started_at_unix_ms: previewStart,
  } : undefined);

  const [chosenCodec, setCodec] = useState<NvencCodec | null>(null);
  const codecs = useMemo(() => exportCodecs(mac, ffmpegStatus), [mac, ffmpegStatus]);
  const codec = chosenCodec && codecs.includes(chosenCodec) ? chosenCodec : codecs[0] ?? "h264";
  const [centerMode, setCenterMode] = useState("mask");
  const [showDeveloperOptions, setShowDeveloperOptions] = useState(false);
  const [showAdvancedPanel, setShowAdvancedPanel] = useState(false);
  const hasManualPresetEditsRef = useRef(false);

  const codecOptions = useMemo(
    () => codecs.map(value => ({
      value,
      label: mac
        ? (value === "hevc" ? "H.265 / HEVC" : "H.264 / AVC")
        : { h264: t("codecH264"), hevc: t("codecHevc"), av1: t("codecAv1") }[value],
    })),
    [t, codecs, mac]
  );

  const sensitivityOptions = useMemo(
    () => [
      { label: t("highRecommended"), value: "high" },
      { label: t("medium"), value: "medium" },
      { label: t("low"), value: "low" },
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
      engineId: "upscale-seedvr2-3b" | "upscale-seedvr2-7b"
    ) => {
      if (mac) return;
      const preset = info.recommended_params[engineId];
      if (!preset) return;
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
    [mac]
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

      if (mac) return;
      const tspanPreset = info.recommended_params["upscale-tspan"];
      if (tspanPreset) {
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
        applySeedVr2Preset(info, enginesSelection.upscale);
      } else {
        applySeedVr2Preset(info, "upscale-seedvr2-3b");
      }
    },
    [applySeedVr2Preset, mac]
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
        if (info.compute_backend !== "apple_mps" && !hasManualPresetEditsRef.current) {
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

  const activeEngines = useMemo(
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
          Boolean(engine)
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
    setEnabledStages((prev) => ({ ...(prev ?? platformDefaults), [stage]: enabled }));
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

  const changeSource = (value: string) => {
    probeGeneration.current++;
    setSourcePath(value);
    setBatch([]);
    setIsProbing(false);
    setMediaInfo(null);
    setFrameDataUrl(null);
    setPreviewResult(null);
  };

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
      setUpscaleOutput(current => typeof current === "number" || !current.lockAspect
        ? current : editSize(current, probed.media_info, "width", current.width));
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

  const applyPreset = (goal: PresetGoal) => {
    if (mac) return;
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
    setFlash({ ...flashDefaults, mode: goal === "fast" ? "tiny" : "tiny-long" });
    setMosaicEngineId(preset.mosaic);
    setMosaicSensitivity(preset.mosaicSensitivity);

    const ids = [preset.watermark, preset.mosaic, preset.upscale];
    const names = ids.map(id => ENGINE_LABELS[id]).join(" · ");
    const upscaleSettings = preset.upscale === "upscale-flashvsr-plus"
      ? (goal === "fast" ? "tiny" : "tiny-long")
      : preset.upscale === "upscale-tspan"
        ? `${t("tile")} ${preset.tile}`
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

  const buildStages = (): VideoStageInput[] => activeStageOrder.map((stage) => {
      switch (stage) {
        case "watermark_removal":
          const options = isPainter ? { keep_zones: keepZones, auto_detect: autoDetect } : {};
          if (watermarkEngineId === "watermark-diffueraser") {
            if (mac) return { stage, engine_id: watermarkEngineId, mask_regions: maskRegions, ...macDiffuSettings };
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
          if (mosaicEngineId === "mosaic-lada-basicvsrpp") {
            return { stage, engine_id: mosaicEngineId, model: "basicvsrpp-v1.2", dry_run_restore: false };
          }
          if (mosaicEngineId === "mosaic-kukkiri-kiyo-ltx-v12") {
            if (mac) return {
              stage, engine_id: mosaicEngineId, model: "kiyo-ltx-v1.2",
              sensitivity: mosaicSensitivity, ...macLtxSettings,
            };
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
        case "upscaling": {
          const common = { stage, engine_id: upscaleEngineId, ...output.params, dry_run_upscale: dryRunUpscale } as const;
          if (upscaleEngineId === "upscale-flashvsr-plus") {
            return { ...common, ...(mac ? macFlashSettings : flash) };
          }
          if (
            upscaleEngineId === "upscale-seedvr2-3b" ||
            upscaleEngineId === "upscale-seedvr2-7b"
          ) {
            return { ...common, ...seedSettings };
          }
          return {
            ...common,
            tile_size: tspanTileSize,
            tile_overlap: tspanTileOverlap,
            model_path: tspanModelPath.trim() ? tspanModelPath.trim() : null,
          };
        }
      }
    });

  const muxWithVideo = softMux && activeStageOrder.length > 0;
  const needsVideoStage = mac && activeStageOrder.length === 0;
  const buildSubtitle = (): SubtitleJobInput | null => subtitleEnabled
    ? {
        stt_engine_id: sttEngineId,
        source_language: sourceLanguage.trim(),
        target_language: targetLanguage.trim(),
        dry_run_stt: !mac && dryRunStt,
        remote_profile_id: mac && localOnly ? null : remoteProfileId || null,
        local_profile_id: localProfileId || null,
        local_only: localOnly,
        local_required_vram_mb: 2048,
        dictionary_name: dictionaryName || null,
        write_srt: writeSrt,
        dual_subtitles: dualSubtitles,
        soft_mux: muxWithVideo,
        approve_private_remote: !!approval,
        approved_private_remote_origin: approval?.origin ?? null,
        private_remote_approval_id: approval?.id ?? null,
      }
    : null;

  const needsH264 = enabledStages.mosaic_restoration && needsMacH264(mosaicEngineId);
  const missingMacWatermark = mac && enabledStages.watermark_removal &&
    !macWatermarkOptions.some(option => option.value === watermarkEngineId);
  const missingMacMosaic = mac && enabledStages.mosaic_restoration &&
    !macMosaicOptions.some(option => option.value === mosaicEngineId);
  const missingMacUpscaler = mac && enabledStages.upscaling &&
    !upscaleOptions.some(option => option.value === upscaleEngineId);
  const missingMacSpeech = mac && subtitleEnabled && !macSpeechOptions.length;
  // The FFmpeg probe can finish before the first model inventory. An empty
  // array during that interval says nothing about the files in the app.
  const initialCheck = mac && !enginesLoaded && !engines.length
    ? engineLoadFailed ? "macEngineCheckFailed" as const : "macCheckingEngines" as const
    : null;
  const macError = initialCheck ?? (missingMacWatermark || missingMacMosaic || missingMacUpscaler || missingMacSpeech
    ? "macResources" as const
    : mac ? macVideoError(ffmpegStatus, activeEngines, needsH264, activeStageOrder.length > 0) : null);
  const subtitleError = () => {
    if (!subtitleEnabled) return null;
    if (!sourceLanguage.trim() || (mac && !/^(auto|[a-z]{2,3})$/i.test(sourceLanguage.trim()))) {
      return "chooseSpeechLanguage" as const;
    }
    const translating = !!localProfileId || (!localOnly && !!remoteProfileId);
    if ((!mac || translating) && !targetLanguage.trim()) return "chooseTranslationLanguage" as const;
    if (mac && !writeSrt && !dualSubtitles && !muxWithVideo) return "chooseSubtitleOutput" as const;
    if (mac && dualSubtitles && !translating) return "dualNeedsTranslation" as const;
    return null;
  };
  const getPipelineError = (action: "job" | "preview" = "job") =>
    macError ?? (action === "job" ? subtitleError() : null) ?? pipelineError({
      useClipRange, durationMs, activeStageOrder, subtitleEnabled, isPainter, detection,
      autoDetect, keepZones, maskRegions, clipStartMs, clipEndMs,
      watermarkEnabled: enabledStages.watermark_removal,
    }) ?? (enabledStages.upscaling ? output.error : null);

  const stageOptions = {
    hardware_tier: mac ? null : hardwareTierInfo?.tier ?? null,
    mask_regions: enabledStages.watermark_removal ? maskRegions : [],
    crop_padding: cropPadding,
  };

  const lowVram = resources?.detected && activeStageOrder.some(stage => {
    const minimum = enginesById.get(selectedEngineIdForStage(stage))?.min_vram_mb ?? 0;
    return minimum > resources.available_vram_mb;
  });

  return {
    t, privateOutputDirectory, sameAsSource, isProbing, isRunningPreview, hasAnyInstalledEngine,
    watermark: {
      macWatermarkOptions, macDiffu,
      changeMode, watermarkEngineId, setWatermarkEngineId, detection, setDetection, setPainterEdits,
      maskRegions, autoDetect, isPainter, keepMode,
      painter, cropPadding, setCropPadding, diffuChunkFrames, setDiffuChunkFrames, diffuMaxImgSize,
      setDiffuMaxImgSize, diffuInferenceSteps, setDiffuInferenceSteps, diffuModelPath,
      setDiffuModelPath, dryRunInpaint, setDryRunInpaint,
    },
    mosaic: {
      macMosaicOptions, macLtx,
      sensitivityOptions, mosaicEngineId, setMosaicEngineId, mosaicSensitivity,
      setMosaicSensitivity, ltxStagedMode,
      setLtxStagedMode, ltxStagedPasses, setLtxStagedPasses, mosaicSkipCheck, setMosaicSkipCheck,
      dryRunRestore, setDryRunRestore,
    },
    upscale: {
      upscaleOptions, macSeed, macFlash,
      flash, setFlash, upscaleEngineId, setUpscaleEngineId, upscaleOutput, setUpscaleOutput, mediaInfo, tspanTileSize,
      setTspanTileSize, tspanTileOverlap, setTspanTileOverlap, tspanModelPath, setTspanModelPath,
      seedPrecision, setSeedPrecision, seedColorCorrection, setSeedColorCorrection, seedEncodeTile,
      setSeedEncodeTile, seedDecodeTile, setSeedDecodeTile, seedVaeOverlap, setSeedVaeOverlap,
      seedBatchSize, setSeedBatchSize, seedBlocksToSwap, setSeedBlocksToSwap, seedModelPath,
      setSeedModelPath, dryRunUpscale, setDryRunUpscale, applySeedVr2Preset,
    },
    pipeline: {
      mac, engineName,
      t, hardwareTierInfo, stageOrder, enabledStages,
      codec, showDeveloperOptions, showAdvancedPanel,
      setShowAdvancedPanel, markManualEdit, manualChange,
      toggleDeveloperOptions, selectedEngineIdForStage, enginesById, handleApplyTierPresets,
      handleToggleStage, handleMoveStage, handleRestoreDefaultOrder,
    },
    subtitles: {
      mac, macSpeechOptions, t, batch, sourcePath, subtitleEnabled, setSubtitleEnabled, sttEngineId, setSttEngineId,
      sourceLanguage, setSourceLanguage, targetLanguage, setTargetLanguage, dryRunStt, setDryRunStt,
      remoteProfileId, setRemoteProfileId, localProfileId, setLocalProfileId, localOnly,
      setLocalOnly, dictionaryName, setDictionaryName, writeSrt, setWriteSrt, dualSubtitles,
      setDualSubtitles, softMux: mac ? muxWithVideo : softMux, setSoftMux, setRemoteApproval, remoteOrigin, approval,
      showDeveloperOptions, markManualEdit, manualChange, enginesById, activeStageOrder,
      remoteProfileOptions, localProfileOptions, dictionaryOptions,
    },
    source: {
      maskReadOnly,
      t, maskPresets, presetName, setPresetName, keepZones, setKeepZones, batch, startText,
      setStartText, endText, setEndText, changePreset, changeMode, sourcePath, mediaInfo,
      frameTimestampMs, isProbing, useClipRange, setUseClipRange, maskRegions, setMaskRegions,
      isPainter, keepMode, regions, setRegions, selectedRegionIndex, setSelectedRegionIndex,
      durationMs, clipStartMs, clipEndMs, changeSource, handleBrowseSource, handleProbe,
      handleRemoveMaskRegion,
    },
    preview: {
      mac, maskReadOnly, needsVideoStage,
      blockReason: initialCheck ?? (macError === "macLtxBlocked" || macError === "macSeed7Blocked" ? macError : undefined),
      t, keepZones, setFrameRequest, mediaInfo, frameDataUrl, frameTimestampMs, setFrameTimestampMs,
      isExtractingFrame, maskRegions, keepMode, selectedRegionIndex, setSelectedRegionIndex,
      previewDurationSec, setPreviewDurationSec, previewResult, previewFrameIndex,
      setPreviewFrameIndex, splitPercent, setSplitPercent, previewDownloads, setPreviewDownloads,
      isRunningPreview, previewProgress, centerMode, setCenterMode, enginesById, durationMs,
      handleAddMaskRegion,
    },
    output: {
      mac, macError, engineName,
      t, activePresetGoal, sameAsSource, checkpointMode, powerAction, onlyIfAllSucceeded, resources,
      persist, outputDirectory, setOutputDirectory, sourcePath, hardwareTierInfo, subtitleEnabled,
      sttLabel, codec, setCodec, codecOptions, markManualEdit, manualChange,
      selectedEngineIdForStage, activeStageOrder, handleApplyTierPresets, handleBrowseOutputDir,
      applyPreset, lowVram,
      outputSize: enabledStages.upscaling && !output.error ? output.size : null,
    },
    power: {
      showToast, powerAction, onlyIfAllSucceeded,
    },
    media: {
      t, showToast, sourcePath, mediaInfo, useClipRange, clipStartMs, clipEndMs, durationMs,
      frameTimestampMs, probeGeneration, isProbing, activeEngines, enginesById, stageOptions,
      buildStages, getPipelineError, dryRunInpaint,
    },
    previewActions: {
      needsVideoStage,
      previewDurationSec, previewDownloads, setPreviewDownloads, isRunningPreview,
      startPreview: () => {
        setPreviewReceived(false);
        setPreviewStart(Date.now());
      },
      finishPreview: () => setPreviewStart(null),
      showPreview: (result: PreviewSampleResponse) => {
        setPreviewResult(result);
        setPreviewFrameIndex(0);
        setSplitPercent(50);
        setCenterMode("compare");
      },
    },
    submission: {
      batch, endText, sameAsSource, outputDirectory, checkpointMode, codec, activeStageOrder,
      subtitleEnabled, sttLabel, buildSubtitle,
      privateRemote, setRemoteApproval, enabledStages, watermarkEngineId, mosaicEngineId, upscaleEngineId,
      diffuChunkFrames: macDiffu ? macDiffuSettings.chunk_frames : diffuChunkFrames,
      diffuMaxImgSize: macDiffu ? macDiffuSettings.max_img_size : diffuMaxImgSize,
      diffuInferenceSteps: macDiffu ? macDiffuSettings.num_inference_steps : diffuInferenceSteps,
      ltxStagedPasses: macLtx ? macLtxSettings.staged_passes : ltxStagedPasses,
      tspanTileSize, tspanTileOverlap,
      seedEncodeTile: seedSettings.vae_encode_tile_size, seedDecodeTile: seedSettings.vae_decode_tile_size,
      seedVaeOverlap: seedSettings.vae_overlap, seedBatchSize: seedSettings.batch_size,
    },
  };
}

export type WorkbenchDraft = ReturnType<typeof useWorkbenchDraft>;
