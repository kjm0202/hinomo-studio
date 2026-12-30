import { useTranslation } from "../../lib/language";
import { clampTimecode, clipTime, parseTimecode, formatTimecode } from "../../lib/timecode";
import { painterPreset, recommendPreset, seedOffloadMinimum, type PresetGoal } from "../../lib/hardwarePresets";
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
import { DEFAULT_STAGE_ORDER, ENGINE_LABELS, type WorkbenchPageProps } from "./types";
import { isValidFourNPlusOne, pipelineError } from "./selectors";

export function useWorkbenchDraft({
  isVisible, ffmpegStatus, operations, engines, translationProfiles, termDictionaries, privateMode,
  onAppendActivity,
}: Pick<WorkbenchPageProps,
  "isVisible" | "ffmpegStatus" | "operations" | "engines" | "translationProfiles" | "termDictionaries" |
  "privateMode" | "onAppendActivity"
>) {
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
  const [upscaleOutput, setUpscaleOutput] = useState<UpscaleOutput>(2);
  const output = resolveUpscaleOutput(upscaleOutput, mediaInfo);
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

  const [codec, setCodec] = useState<NvencCodec>("hevc");
  const [centerMode, setCenterMode] = useState("mask");
  const [showDeveloperOptions, setShowDeveloperOptions] = useState(false);
  const [showAdvancedPanel, setShowAdvancedPanel] = useState(false);
  const hasManualPresetEditsRef = useRef(false);

  const encoder = hardwareTierInfo?.encoder_backend;
  const supportedCodecs = hardwareTierInfo?.supported_codecs;
  const codecOptions = useMemo(() => {
    const option = (value: NvencCodec, name: string, nvenc: string, amf: string) => {
      const label = encoder === "amf" ? amf : encoder === "nvenc" ? nvenc : name;
      const disabled = supportedCodecs != null && !supportedCodecs.includes(value);
      return { value, label: disabled ? label + " " + t("codecUnsupported") : label, disabled };
    };
    return [
      option("hevc", "H.265 / HEVC", t("codecHevc"), t("codecHevcAmf")),
      option("av1", "AV1", t("codecAv1"), t("codecAv1Amf")),
      option("h264", "H.264 / AVC", t("codecH264"), t("codecH264Amf")),
    ];
  }, [t, encoder, supportedCodecs]);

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

  // A new status object also covers a reinstall at the same path. Refresh the
  // encoder without overwriting the user's engine choices or tuning.
  const appliedInitialTier = useRef(false);
  useEffect(() => {
    if (ffmpegStatus === undefined) return;
    let active = true;
    setHardwareTierInfo(prev => prev && { ...prev, encoder_backend: null, supported_codecs: null });
    void getSystemResources().then(info => {
      if (active) setResources(current => info.detected || !current?.detected ? info : current);
    }).catch(() => {
      // Keep the previous reading or use the normal undetected preset row.
    });
    void detectHardwareTier()
      .then((info) => {
        if (!active) return;
        const supported = ffmpegStatus?.available ? info.supported_codecs : null;
        setHardwareTierInfo(ffmpegStatus?.available ? info : {
          ...info, encoder_backend: null, supported_codecs: null,
        });
        if (supported?.length) {
          setCodec(current => supported.includes(current) ? current : supported[0]);
        }
        if (!appliedInitialTier.current && !hasManualPresetEditsRef.current) {
          appliedInitialTier.current = info.detected;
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
  }, [applyTierPresetsWithEngines, ffmpegStatus]);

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
        case "upscaling": {
          const common = { stage, engine_id: upscaleEngineId, ...output.params, dry_run_upscale: dryRunUpscale } as const;
          if (upscaleEngineId === "upscale-flashvsr-plus") {
            return { ...common, ...flash };
          }
          if (
            upscaleEngineId === "upscale-seedvr2-3b" ||
            upscaleEngineId === "upscale-seedvr2-7b"
          ) {
            return {
              ...common,
              precision: seedPrecision,
              attention: "sdpa",
              color_correction: seedColorCorrection,
              vae_encode_tile_size: seedEncodeTile,
              vae_decode_tile_size: seedDecodeTile,
              vae_overlap: seedVaeOverlap,
              batch_size: seedBatchSize,
              blocks_to_swap: seedBlocksToSwap,
              model_path: seedModelPath.trim() ? seedModelPath.trim() : null,
            };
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

  const buildSubtitle = (): SubtitleJobInput | null => subtitleEnabled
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

  const getPipelineError = () => pipelineError({
    useClipRange, durationMs, activeStageOrder, subtitleEnabled, isPainter, detection,
    autoDetect, keepZones, maskRegions, clipStartMs, clipEndMs,
    watermarkEnabled: enabledStages.watermark_removal,
  }) ?? (enabledStages.upscaling ? output.error : null);

  const stageOptions = {
    hardware_tier: hardwareTierInfo?.tier ?? null,
    mask_regions: enabledStages.watermark_removal ? maskRegions : [],
    crop_padding: cropPadding,
  };

  // A mixed batch can require a different model pass for each input.
  const offloadMinimum = output.error || batch.length > 1 ? undefined : seedOffloadMinimum(
    enginesById.get(upscaleEngineId)?.seedvr2_offload, mediaInfo, {
      scale: output.nativeScale, precision: seedPrecision, batch_size: seedBatchSize, dry_run_upscale: dryRunUpscale,
    },
  );
  const lowVram = resources?.detected && activeStageOrder.some(stage => {
    const engine = enginesById.get(selectedEngineIdForStage(stage));
    const minimum = (stage === "upscaling" ? offloadMinimum : undefined) ??
      engine?.preflight_vram_mb ?? engine?.min_vram_mb ?? 0;
    return minimum > resources.available_vram_mb;
  });

  return {
    t, privateOutputDirectory, sameAsSource, isProbing, isRunningPreview, hasAnyInstalledEngine,
    watermark: {
      changeMode, watermarkEngineId, setWatermarkEngineId, detection, setDetection, setPainterEdits,
      maskRegions, autoDetect, isPainter, keepMode,
      painter, cropPadding, setCropPadding, diffuChunkFrames, setDiffuChunkFrames, diffuMaxImgSize,
      setDiffuMaxImgSize, diffuInferenceSteps, setDiffuInferenceSteps, diffuModelPath,
      setDiffuModelPath, dryRunInpaint, setDryRunInpaint,
    },
    mosaic: {
      sensitivityOptions, mosaicEngineId, setMosaicEngineId, mosaicSensitivity,
      setMosaicSensitivity, ltxStagedMode,
      setLtxStagedMode, ltxStagedPasses, setLtxStagedPasses, mosaicSkipCheck, setMosaicSkipCheck,
      dryRunRestore, setDryRunRestore,
    },
    upscale: {
      offloadMinimum,
      flash, setFlash, upscaleEngineId, setUpscaleEngineId, upscaleOutput, setUpscaleOutput, mediaInfo, tspanTileSize,
      setTspanTileSize, tspanTileOverlap, setTspanTileOverlap, tspanModelPath, setTspanModelPath,
      seedPrecision, setSeedPrecision, seedColorCorrection, setSeedColorCorrection, seedEncodeTile,
      setSeedEncodeTile, seedDecodeTile, setSeedDecodeTile, seedVaeOverlap, setSeedVaeOverlap,
      seedBatchSize, setSeedBatchSize, seedBlocksToSwap, setSeedBlocksToSwap, seedModelPath,
      setSeedModelPath, dryRunUpscale, setDryRunUpscale, applySeedVr2Preset,
    },
    pipeline: {
      t, hardwareTierInfo, stageOrder, enabledStages,
      codec, showDeveloperOptions, showAdvancedPanel,
      setShowAdvancedPanel, markManualEdit, manualChange,
      toggleDeveloperOptions, selectedEngineIdForStage, enginesById, handleApplyTierPresets,
      handleToggleStage, handleMoveStage, handleRestoreDefaultOrder,
    },
    subtitles: {
      t, batch, sourcePath, subtitleEnabled, setSubtitleEnabled, sttEngineId, setSttEngineId,
      sourceLanguage, setSourceLanguage, targetLanguage, setTargetLanguage, dryRunStt, setDryRunStt,
      remoteProfileId, setRemoteProfileId, localProfileId, setLocalProfileId, localOnly,
      setLocalOnly, dictionaryName, setDictionaryName, writeSrt, setWriteSrt, dualSubtitles,
      setDualSubtitles, softMux, setSoftMux, setRemoteApproval, remoteOrigin, approval,
      showDeveloperOptions, markManualEdit, manualChange, enginesById, activeStageOrder,
      remoteProfileOptions, localProfileOptions, dictionaryOptions,
    },
    source: {
      t, maskPresets, presetName, setPresetName, keepZones, setKeepZones, batch, startText,
      setStartText, endText, setEndText, changePreset, changeMode, sourcePath, mediaInfo,
      frameTimestampMs, isProbing, useClipRange, setUseClipRange, maskRegions, setMaskRegions,
      isPainter, keepMode, regions, setRegions, selectedRegionIndex, setSelectedRegionIndex,
      durationMs, clipStartMs, clipEndMs, changeSource, handleBrowseSource, handleProbe,
      handleRemoveMaskRegion,
    },
    preview: {
      t, keepZones, setFrameRequest, mediaInfo, frameDataUrl, frameTimestampMs, setFrameTimestampMs,
      isExtractingFrame, maskRegions, keepMode, selectedRegionIndex, setSelectedRegionIndex,
      previewDurationSec, setPreviewDurationSec, previewResult, previewFrameIndex,
      setPreviewFrameIndex, splitPercent, setSplitPercent, previewDownloads, setPreviewDownloads,
      isRunningPreview, previewProgress, centerMode, setCenterMode, enginesById, durationMs,
      handleAddMaskRegion,
    },
    output: {
      t, activePresetGoal, sameAsSource, checkpointMode, powerAction, onlyIfAllSucceeded, resources,
      persist, outputDirectory, setOutputDirectory, sourcePath, hardwareTierInfo, subtitleEnabled,
      sttEngineId, codec, setCodec, codecOptions, encoder, supportedCodecs, markManualEdit, manualChange,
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
      batch, endText, sameAsSource, outputDirectory, checkpointMode, codec, supportedCodecs, activeStageOrder,
      subtitleEnabled, sttEngineId, sourceLanguage, targetLanguage, buildSubtitle,
      privateRemote, setRemoteApproval, enabledStages, watermarkEngineId, diffuChunkFrames,
      diffuMaxImgSize, diffuInferenceSteps, mosaicEngineId, ltxStagedPasses, upscaleEngineId,
      tspanTileSize, tspanTileOverlap, seedEncodeTile, seedDecodeTile, seedVaeOverlap, seedBatchSize,
    },
  };
}

export type WorkbenchDraft = ReturnType<typeof useWorkbenchDraft>;
