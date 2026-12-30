import { installCandidates, isTrialStage } from "../../lib/engineSettings";
import { estimatedWeights } from "../../components/OperationProgress";
import { stageNames } from "../../lib/language";
import { clipTime } from "../../lib/timecode";
import { fitsUpscale } from "../../lib/upscaleOutput";
import { sourceDirectory } from "../../lib/preferences";
import { useState } from "react";
import { formatDurationMs, isTauriRuntime, probeMedia, runPreviewSample, submitJob } from "../../lib/tauriBridge";
import type { WorkbenchPageProps } from "./types";
import { isValidFourNPlusOne } from "./selectors";

import type { WorkbenchDraft } from "./useWorkbenchDraft";
import type { WorkbenchJobs } from "./useWorkbenchJobs";

export function useWorkbenchActions({
  enginesLoaded = false, privateMode, onJobSubmitted, onAppendActivity, media, preview, submission, queue,
}: Pick<WorkbenchPageProps,
  "enginesLoaded" | "privateMode" | "onJobSubmitted" | "onAppendActivity"
> & {
  media: WorkbenchDraft["media"];
  preview: WorkbenchDraft["previewActions"];
  submission: WorkbenchDraft["submission"];
  queue: WorkbenchJobs["submission"];
}) {
  const {
    t, showToast, sourcePath, mediaInfo, useClipRange, clipStartMs, clipEndMs, durationMs,
    frameTimestampMs, probeGeneration, isProbing, activeEngines, enginesById, stageOptions,
    buildStages, getPipelineError, dryRunInpaint,
  } = media;
  const {
    previewDurationSec, previewDownloads, setPreviewDownloads, isRunningPreview,
    startPreview, finishPreview, showPreview,
  } = preview;
  const {
    batch, endText, sameAsSource, outputDirectory, checkpointMode, codec, supportedCodecs, activeStageOrder,
    subtitleEnabled, sttEngineId, sourceLanguage, targetLanguage, buildSubtitle,
    privateRemote, setRemoteApproval, enabledStages, watermarkEngineId, diffuChunkFrames,
    diffuMaxImgSize, diffuInferenceSteps, mosaicEngineId, ltxStagedPasses, upscaleEngineId,
    tspanTileSize, tspanTileOverlap, seedEncodeTile, seedDecodeTile, seedVaeOverlap, seedBatchSize,
  } = submission;
  const {
    isSubmittingJob, setIsSubmittingJob, setActiveDrawerTab, hasRunningJob, trackSubmittedJobs,
  } = queue;

  const validatePipeline = () => {
    const error = getPipelineError();
    if (error) showToast({ body: t(error), type: "error", uniqueID: "pipeline-invalid" });
    return !error;
  };

  const missingActiveEngines = installCandidates(activeEngines, "job", enginesLoaded, isTauriRuntime());
  const [installPrompt, setInstallPrompt] = useState<"job" | "preview" | null>(null);
  const missingFor = (action: "job" | "preview") => action === "job"
    ? missingActiveEngines : installCandidates(activeEngines, action, enginesLoaded, isTauriRuntime());
  const requestedEngines = installPrompt ? missingFor(installPrompt) : [];
  const promptForInstall = (action: "job" | "preview") => {
    if (!missingFor(action).length) return false;
    setPreviewDownloads([]);
    setInstallPrompt(action);
    return true;
  };
  const handleRunPreviewSample = async (confirmed = false) => {
    if (isRunningPreview || promptForInstall("preview")) return;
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
    const stages = buildStages();
    const downloads = stages.flatMap(stage => {
      if (isTrialStage(stage)) return [];
      const engine = enginesById.get(stage.engine_id);
      return engine && engine.weights_status !== "ready" && (estimatedWeights(engine) ?? 0) >= 1
        ? [engine] : [];
    });
    if (downloads.length && (!confirmed || downloads.some(engine => !previewDownloads.includes(engine)))) {
      setPreviewDownloads(downloads);
      return;
    }
    setPreviewDownloads([]);
    const generation = probeGeneration.current;
    startPreview();
    try {
      const result = await runPreviewSample({
        source_path: sourcePath.trim(),
        start_ms: clampedStart,
        end_ms: endMs,
        stages,
        ...stageOptions,
        dry_run_inpaint: dryRunInpaint,
        private_mode: privateMode,
        frame_samples: 3,
      });
      if (generation !== probeGeneration.current) return;
      showPreview(result);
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
      finishPreview();
    }
  };

  const handleSubmitJob = async () => {
    if (isSubmittingJob || isProbing || promptForInstall("job") || !validatePipeline()) return;
    const needsHevc = activeStageOrder.length > 1 && checkpointMode === "near_lossless_nvenc";
    if (activeStageOrder.length && supportedCodecs &&
        (!supportedCodecs.includes(codec) || (needsHevc && !supportedCodecs.includes("hevc")))) {
      showToast({ body: t("codecUnavailable"), type: "error", uniqueID: "encoder-unavailable" });
      return;
    }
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
    const target = stages.find(stage => stage.stage === "upscaling")?.output_size;
    if ((useClipRange || target) && (!mediaInfo || paths.length > 1)) {
      const generation = probeGeneration.current;
      const rejectBatch = (body: string) => {
        showToast({ body, type: "error", uniqueID: "batch-validation" });
        setIsSubmittingJob(false);
      };
      try {
        for (let i = mediaInfo ? 1 : 0; i < paths.length; i++) {
          const { media_info } = await probeMedia(paths[i]);
          if (generation !== probeGeneration.current) {
            setIsSubmittingJob(false);
            return;
          }
          if (target && !fitsUpscale(target, media_info, 4)) {
            return rejectBatch(`#${i + 1} · ${media_info.width} × ${media_info.height} · ${t("outputTooLarge")}`);
          }
          if (useClipRange && clipTime(endText, Math.round(media_info.duration_seconds * 1000)) === null) {
            return rejectBatch(t("invalidRange"));
          }
        }
      } catch {
        return rejectBatch(t("sourceRequired"));
      }
    }
    const ids: string[] = [];
    let failed = false;
    for (const path of paths) {
      try {
        const summary = await submitJob({
          source_path: path,
          output_directory: sameAsSource ? sourceDirectory(path) : outputDirectory.trim(),
          checkpoint_mode: checkpointMode,
          clip_range: useClipRange
            ? { start_ms: clipStartMs!, end_ms: clipEndMs! }
            : null,
          stages,
          ...stageOptions,
          codec,
          private_mode: privateMode,
          dry_run_inpaint: dryRunInpaint,
          subtitle: buildSubtitle(),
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
    trackSubmittedJobs(ids, failed);
    setIsSubmittingJob(false);
  };

  return {
    missingActiveEngines, setInstallPrompt, requestedEngines, handleRunPreviewSample,
    handleSubmitJob,
  };
}

export type WorkbenchActions = ReturnType<typeof useWorkbenchActions>;
