import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { LayerProvider } from "@astryxdesign/core/Layer";
import { createServer } from "vite";

test("Mac pages use the installed catalog and ignore saved Windows-only options", async () => {
  const server = await createServer({
    appType: "custom", logLevel: "error",
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  const saved = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  try {
    const { default: Workbench } = await server.ssrLoadModule("/src/pages/WorkbenchPage.tsx");
    const { default: Settings } = await server.ssrLoadModule("/src/pages/EngineSettingsPage.tsx");
    const { default: Help } = await server.ssrLoadModule("/src/pages/HelpPage.tsx");
    const { SubtitleSettings } = await server.ssrLoadModule("/src/pages/workbench/SubtitleSettings.tsx");
    const { PipelineSettings } = await server.ssrLoadModule("/src/pages/workbench/PipelineSettings.tsx");
    const { ExportSettings } = await server.ssrLoadModule("/src/pages/workbench/ExportSettings.tsx");
    const { InstallEstimates } = await server.ssrLoadModule("/src/components/OperationProgress.tsx");
    const { installCandidates } = await server.ssrLoadModule("/src/lib/engineSettings.ts");
    const { useWorkbenchDraft } = await server.ssrLoadModule("/src/pages/workbench/useWorkbenchDraft.ts");
    const { previewButtonState } = await server.ssrLoadModule("/src/pages/workbench/selectors.ts");
    const { LanguageContext } = await server.ssrLoadModule("/src/lib/language");
    const { translate } = await server.ssrLoadModule("/src/lib/i18n");
    const props = {
      mac: true, isVisible: true, enginesLoaded: true, engines: [
        ["watermark-lama", "LaMa", "watermark_removal"],
        ["watermark-propainterx", "ProPainterX", "watermark_removal"],
        ["mosaic-kukkiri-kiyo-v4", "kukkiri kiyo-v4", "mosaic_restoration"],
        ["mosaic-lada-basicvsrpp", "lada BasicVSR++", "mosaic_restoration"],
        ["upscale-tspan", "TSPAN", "upscaling"],
        ["upscale-seedvr2-3b", "SeedVR2 3B FP16", "upscaling"],
        ["upscale-seedvr2-7b", "SeedVR2 7B FP16", "upscaling", 16.98],
        ["upscale-flashvsr-plus", "FlashVSR+ Turbo", "upscaling"],
        ["stt-kotoba-whisper", "Kotoba-Whisper v2.0", "speech_recognition", 1.52],
        ["stt-whisperx", "WhisperX large-v3", "speech_recognition", 4.37],
      ].map(([id, display_name, stage, estimated_weights_gb]) => ({
        id, display_name, stage, estimated_weights_gb, entrypoint: "entrypoint.py",
        compute_backend: "apple_mps", resource_kind: "gpu",
        min_vram_mb: 0, license: "test", installable: true, installed: false,
        weights_ready: false, weights_bytes: 0, weights_note: "", disk_bytes: 0,
        unavailable_reason: "not_installed",
      })),
      ffmpegStatus: {
        available: true, video_backend: "video_toolbox", supported_codecs: ["h264", "hevc"],
        source: "system_path", version: "9.1", auto_install_supported: false,
      },
      jobs: [], operations: [], cancelling: new Set(), pathLocks: new Set(), activityLog: [],
      translationProfiles: [], termDictionaries: [], privateMode: false, powerEventsReady: false,
      activeCategory: "all", portable: { running: false }, appUpdate: null,
    };
    globalThis.window = { __TAURI_INTERNALS__: {} };
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: { getItem: () => JSON.stringify({ checkpointMode: "near_lossless_nvenc", powerAction: "shutdown" }) },
    });
    const seed = "upscale-seedvr2-3b";
    const seed7 = "upscale-seedvr2-7b";
    const flash = "upscale-flashvsr-plus";
    const ltx = {
      ...props.engines.find(e => e.id === "mosaic-kukkiri-kiyo-v4"),
      id: "mosaic-kukkiri-kiyo-ltx-v12", display_name: "kukkiri kiyo-ltx-v1.2 (LTX-2.5)",
      estimated_weights_gb: 16.5, license: "LTX-2.x Community License",
    };
    const diffu = {
      ...props.engines.find(e => e.id === "watermark-lama"),
      id: "watermark-diffueraser", display_name: "DiffuEraser (Video)",
      non_commercial: true, license: "S-Lab 1.0", estimated_weights_gb: 11.2,
      paths: {
        settings: { custom_root: null, external_source_dir: null, custom_model_dir: null },
        source_origin: "managed", source_dir: "/sources/diffu", default_source_dir: "/sources/diffu",
        model_dir: "/models/diffu", default_model_dir: "/models/diffu",
      },
    };
    const experimental = [...props.engines, ltx, diffu];
    const mask = [0.2, 0.2, 0.6, 0.6];
    const windowsFlash = { mode: "full", sparse_ratio: 1.5, local_range: 7, color_fix: false };
    const cudaTier = { compute_backend: "cuda", recommended_params: {
      [seed]: { scale: 4, precision: "fp8", color_correction: "lab", batch_size: 9,
        blocks_to_swap: 8, vae_encode_tile_size: 512, vae_decode_tile_size: 256, vae_overlap: 64 },
    } };
    // Simulate a selection in the real draft without mounting a browser or starting any jobs.
    function renderPanel(render, component, configure, overrides) {
      let draft;
      function Panel(values) {
        const [configured, setConfigured] = useState(false);
        draft = useWorkbenchDraft(values);
        if (!configured) {
          setConfigured(true);
          draft.pipeline.toggleDeveloperOptions(true);
          configure(draft);
          return null;
        }
        return createElement(component, {
          ...draft, privateMode: values.privateMode, missingActiveEngines: [], installButton: engine => engine?.id,
        });
      }
      const panel = render(Panel, { ...props, ...overrides });
      const summary = render(ExportSettings, { output: draft.output, missingActiveEngines: [] });
      return { panel, summary, draft };
    }
    function renderPainter(render, mac, fp16) {
      const { panel, draft } = renderPanel(render, PipelineSettings, ({ pipeline, watermark }) => {
        pipeline.handleToggleStage("watermark_removal", true);
        watermark.setWatermarkEngineId("watermark-propainterx");
        if (fp16 !== undefined) {
          watermark.setPainterEdits({ ...watermark.painter, neighbor_length: 8, fp16 });
        }
      }, { mac });
      const stage = draft.media.buildStages().find(s => s.engine_id === "watermark-propainterx");
      return { panel, stage };
    }
    function renderExperiments(render, overrides = {}, addMask = true) {
      return renderPanel(render, PipelineSettings, ({ pipeline, watermark, mosaic, source }) => {
        pipeline.handleToggleStage("watermark_removal", true);
        watermark.setWatermarkEngineId(diffu.id);
        if (addMask) source.setMaskRegions([mask]);
        mosaic.setMosaicEngineId(ltx.id);
        // Mac stages ignore developer toggles and Windows-only tuning.
        watermark.setCropPadding(128);
        watermark.setDiffuChunkFrames(8);
        watermark.setDiffuMaxImgSize(768);
        watermark.setDiffuInferenceSteps(4);
        watermark.setDiffuModelPath("custom");
        watermark.setDryRunInpaint(true);
        mosaic.setMosaicSensitivity("medium");
        mosaic.setLtxStagedMode("staged");
        mosaic.setLtxStagedPasses(5);
        mosaic.setMosaicSkipCheck(true);
        mosaic.setDryRunRestore(true);
        pipeline.handleToggleStage("mosaic_restoration", true);
      }, { engines: experimental, ...overrides });
    }
    function renderUpscale(render, id, overrides = {}, output) {
      const { panel, summary, draft } = renderPanel(render, PipelineSettings, ({ pipeline, upscale }) => {
        pipeline.handleToggleStage("upscaling", true);
        if (id) upscale.setUpscaleEngineId(id);
        if (output !== undefined) upscale.setUpscaleOutput(output);
        upscale.applySeedVr2Preset(cudaTier, seed);
        if (id === seed || id === seed7) {
          upscale.setSeedModelPath("custom.safetensors");
          upscale.setDryRunUpscale(true);
        }
        if (id === flash) {
          upscale.setFlash(windowsFlash);
          upscale.setDryRunUpscale(true);
        }
      }, overrides);
      const stage = draft.media.buildStages().find(s => s.stage === "upscaling");
      return { panel, summary, stage, options: draft.upscale.upscaleOptions, preview: draft.preview,
        submission: draft.submission, error: draft.media.getPipelineError() };
    }
    function renderSubtitles(render, id, { video = false, mux, translate = false, localOnly = false,
      noOutput = false, dual = translate, source, target, ...overrides } = {}) {
      return renderPanel(render, SubtitleSettings, ({ pipeline, subtitles }) => {
        pipeline.handleToggleStage("mosaic_restoration", video);
        subtitles.setSubtitleEnabled(true);
        if (id) subtitles.setSttEngineId(id);
        if (mux !== undefined) subtitles.setSoftMux(mux);
        if (translate) {
          subtitles.setSourceLanguage("en");
          subtitles.setTargetLanguage("ko");
          subtitles.setRemoteProfileId("previous-profile");
          subtitles.setLocalProfileId("local");
          subtitles.setDictionaryName("glossary");
          subtitles.setLocalOnly(localOnly);
        }
        if (source !== undefined) subtitles.setSourceLanguage(source);
        if (target !== undefined) subtitles.setTargetLanguage(target);
        subtitles.setDualSubtitles(dual);
        subtitles.setWriteSrt(!noOutput);
        subtitles.setDryRunStt(true);
      }, { privateMode: true, ...overrides });
    }
    const defaultSpeech = {
      stt_engine_id: "stt-kotoba-whisper", source_language: "ja", target_language: "ko",
      dry_run_stt: false, remote_profile_id: null, local_profile_id: null, local_only: false,
      local_required_vram_mb: 2048, dictionary_name: null, write_srt: true, dual_subtitles: false,
      soft_mux: false, approve_private_remote: false, approved_private_remote_origin: null,
      private_remote_approval_id: null,
    };
    const multilingual = { ...defaultSpeech, stt_engine_id: "stt-whisperx", source_language: "auto" };
    for (const language of ["en", "ko", "zh-CN"]) {
      const t = key => translate(language, key);
      const markup = (component, values = props) => renderToStaticMarkup(
        createElement(LayerProvider, null, createElement(LanguageContext.Provider, { value: t },
          createElement(component, values))),
      );
      const render = (component, values) => markup(component, values).replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");
      const muxInput = ({ draft }) => {
        const html = markup(SubtitleSettings, { subtitles: draft.subtitles, installButton: () => null });
        const switches = html.match(/<input\b[^>]*role="switch"[^>]*>/g);
        assert.ok(switches.length >= 5);
        return switches.at(-1);
      };
      const workbench = render(Workbench);
      const settings = render(Settings);
      assert.ok(workbench.includes(t("tier")));
      assert.ok(!workbench.includes(t("macTitle")));
      const { draft: { output } } = renderPanel(render, ExportSettings, () => {});
      const hardware = (resources, overrides = {}) => render(ExportSettings, {
        output: { ...output, resources, ...overrides }, missingActiveEngines: [],
      });
      const macInfo = {
        device_name: "MacBook Pro", chip_name: "Apple M4 Pro", cpu_cores: 14, gpu_cores: 20,
      };
      const summary = hardware({ mac_hardware: macInfo, total_ram_gb: 24, unified_memory_ready: true });
      const coreLabels = {
        en: "14-core CPU · 20-core GPU",
        ko: "14코어 CPU · 20코어 GPU",
        "zh-CN": "14 核 CPU · 20 核 GPU",
      };
      assert.ok(summary.includes("MacBook Pro · Apple M4 Pro"));
      assert.ok(summary.includes(coreLabels[language]));
      assert.ok(summary.includes(`24 GB ${t("macMemory")}`));
      assert.doesNotMatch(summary, /VRAM|Apple MPS|undefined|null/);
      const partial = hardware({
        mac_hardware: { ...macInfo, gpu_cores: null, device_name: null },
        total_ram_gb: 24, unified_memory_ready: false,
      });
      assert.match(partial, /Apple M4 Pro/);
      assert.ok(partial.includes(coreLabels[language].split(" · ")[0]));
      assert.ok(partial.includes(t("macPressure")));
      assert.doesNotMatch(partial, /GPU|undefined|null|· ·/);
      assert.ok(hardware(undefined).includes(t("detecting")));
      assert.ok(hardware(null).includes(t("unknown")));
      assert.ok(!hardware({ total_ram_gb: 0 }).includes("0 GB"));
      const windows = hardware({ total_ram_gb: 32 }, {
        mac: false, hardwareTierInfo: {
          tier_label: "16 GB", detected: true, total_vram_mb: 16384, available_vram_mb: 12288,
        },
      });
      assert.ok(windows.includes(t("tier")));
      assert.match(windows, /GPU VRAM: 16384 MiB total · 12288 MiB free/);
      assert.ok(!windows.includes(t("macMemory")));
      const pending = renderPanel(render, PipelineSettings, () => {}, { engines: [], enginesLoaded: false });
      assert.ok(pending.summary.includes(t("macCheckingEngines")));
      assert.ok(!pending.summary.includes(t("macResources")));
      assert.equal(pending.draft.media.getPipelineError(), "macCheckingEngines");
      assert.deepEqual(previewButtonState(false, false, false, pending.draft.preview.blockReason),
        { disabled: true, reason: "macCheckingEngines" });
      const failed = renderPanel(render, PipelineSettings, () => {}, {
        engines: [], enginesLoaded: false, engineLoadFailed: true,
      });
      assert.ok(failed.summary.includes(t("macEngineCheckFailed")));
      assert.ok(!failed.summary.includes(t("macResources")));
      const emptyCatalog = renderPanel(render, PipelineSettings, () => {}, { engines: [], enginesLoaded: true });
      assert.ok(emptyCatalog.summary.includes(t("macResources")));
      const cachedDiffu = render(InstallEstimates, { engine: { ...diffu, weights_ready: true, weights_bytes: 11176210825 } });
      assert.ok(cachedDiffu.includes(t("ready")));
      assert.ok(!cachedDiffu.includes(t("opFirstRun").split("{size}")[0]));
      assert.match(workbench, /H\.264 \/ AVC/);
      assert.match(settings, /kukkiri kiyo-v4/);
      assert.match(settings, /lada BasicVSR\+\+/);
      assert.match(settings, /LaMa/);
      assert.match(settings, /ProPainterX/);
      assert.ok(settings.includes(t("license")));
      assert.match(settings, /TSPAN/);
      assert.match(settings, /SeedVR2 3B FP16/);
      assert.match(settings, /FlashVSR\+ Turbo/);
      assert.match(settings, /Kotoba-Whisper v2\.0/);
      assert.match(settings, /WhisperX large-v3/);
      assert.ok(settings.includes(t("profile")));
      assert.ok(settings.includes(t("dictionary")));
      const kotoba = renderSubtitles(render);
      assert.match(kotoba.panel, /stt-kotoba-whisper/);
      assert.match(kotoba.panel, /1\.5\s*GB/);
      assert.match(kotoba.summary, /Kotoba-Whisper v2\.0/);
      assert.ok(kotoba.summary.includes(t("macSrtOnly")));
      assert.deepEqual(kotoba.draft.submission.buildSubtitle(), defaultSpeech);
      const speech = renderSubtitles(render, "stt-whisperx", { mux: true });
      assert.equal(speech.draft.previewActions.needsVideoStage, true);
      assert.deepEqual(previewButtonState(false, false, speech.draft.preview.needsVideoStage),
        { disabled: true, reason: "noPreviewVideo" });
      assert.ok(t("noPreviewVideo").length > 20);
      assert.ok(speech.panel.includes(t("macSpeech")));
      assert.match(speech.panel, /stt-whisperx/);
      assert.match(speech.panel, /4\.4\s*GB/);
      assert.match(speech.summary, /WhisperX large-v3/);
      assert.ok(speech.summary.includes(t("macSrtOnly")));
      assert.ok(!speech.summary.includes(t("passthrough")));
      assert.doesNotMatch(speech.panel + speech.summary, /1\.5\s*GB|stt-kotoba-whisper|CPU|faster-whisper|CUDA|NVENC|silero-vad/);
      for (const label of ["sourceLang", "targetLang", "remoteProfile", "localProfile", "termDict", "dualSubtitles", "writeSrt"]) {
        assert.ok(speech.panel.includes(t(label)), label);
      }
      assert.deepEqual(speech.draft.subtitles.macSpeechOptions, [
        { value: "stt-kotoba-whisper", label: "Kotoba-Whisper v2.0" },
        { value: "stt-whisperx", label: "WhisperX large-v3" },
      ]);
      assert.deepEqual(speech.draft.media.activeEngines.map(e => e.id), ["stt-whisperx"]);
      assert.equal(speech.draft.media.getPipelineError(), null);
      assert.equal(speech.draft.submission.privateRemote, false);
      assert.deepEqual(speech.draft.submission.buildSubtitle(), multilingual);
      const translated = renderSubtitles(render, "stt-whisperx", { translate: true });
      assert.ok(translated.panel.includes(t("approveRemoteOnce")));
      assert.equal(translated.draft.submission.privateRemote, true);
      const translationJob = {
        ...multilingual, source_language: "en", remote_profile_id: "previous-profile",
        local_profile_id: "local", dictionary_name: "glossary", dual_subtitles: true,
      };
      assert.deepEqual(translated.draft.submission.buildSubtitle(), translationJob);
      const local = renderSubtitles(render, "stt-whisperx", { translate: true, localOnly: true, noOutput: true });
      assert.deepEqual(local.draft.submission.buildSubtitle(), {
        ...translationJob, local_only: true, remote_profile_id: null, write_srt: false,
      });
      assert.equal(local.draft.media.getPipelineError(), null);
      assert.equal(local.draft.submission.privateRemote, false);
      assert.ok(!local.panel.includes(t("approveRemoteOnce")));
      assert.equal(renderSubtitles(render, undefined, { translate: true }).draft.submission.buildSubtitle().source_language, "ja");
      assert.equal(renderSubtitles(render, undefined, { noOutput: true }).draft.media.getPipelineError(), "chooseSubtitleOutput");
      assert.equal(renderSubtitles(render, undefined, { dual: true }).draft.media.getPipelineError(), "dualNeedsTranslation");
      const invalid = renderSubtitles(render, "stt-whisperx", { video: true, source: "en-us" });
      assert.equal(invalid.draft.media.getPipelineError(), "chooseSpeechLanguage");
      assert.equal(invalid.draft.media.getPipelineError("preview"), null);
      assert.equal(renderSubtitles(render, "stt-whisperx", { target: "" }).draft.media.getPipelineError(), null);
      assert.equal(renderSubtitles(render, "stt-whisperx", { target: "", translate: true }).draft.media.getPipelineError(), "chooseTranslationLanguage");
      assert.ok(speech.panel.includes(t("macSoftMux")));
      assert.ok(speech.panel.includes(t("softMuxDisabledDesc")));
      assert.match(muxInput(speech), /aria-disabled="true"/);
      assert.doesNotMatch(muxInput(speech), /\schecked\b/);
      const videoDefault = renderSubtitles(render, undefined, { video: true });
      assert.ok(videoDefault.summary.includes(t("passthrough")));
      assert.ok(!videoDefault.summary.includes(t("macSrtOnly")));
      assert.equal(videoDefault.draft.previewActions.needsVideoStage, false);
      assert.deepEqual(previewButtonState(false, false, videoDefault.draft.preview.needsVideoStage),
        { disabled: false, reason: undefined });
      assert.doesNotMatch(muxInput(videoDefault), /aria-disabled="true"|\schecked\b/);
      assert.deepEqual(videoDefault.draft.submission.buildSubtitle(), defaultSpeech);
      const muxed = renderSubtitles(render, "stt-whisperx", { video: true, mux: true });
      assert.ok(muxed.panel.includes(t("macSoftMuxDesc")));
      assert.match(muxInput(muxed), /\schecked\b/);
      assert.deepEqual(muxed.draft.submission.buildSubtitle(), { ...multilingual, soft_mux: true });
      assert.match(settings, /Apple MPS/);
      assert.ok(settings.includes(t("engineEnvironment")));
      const help = render(Help);
      assert.ok(help.includes(t("pipeline")));
      assert.ok(help.includes(t("macSpeech")));
      assert.ok(help.includes(t("macUpscale")));
      assert.ok(help.includes(t("guideStorage")));
      assert.ok(help.includes(t("guideHistory")));
      assert.ok(workbench.includes(t("intermediates")));
      assert.doesNotMatch(workbench + settings + help, /NVENC|CUDA|FP8/);
      assert.match(settings, /SeedVR2 7B FP16/);
      assert.ok(settings.includes(t("macSeed7Requirements")));
      assert.doesNotMatch(workbench + settings, /DiffuEraser|kiyo-ltx/);
      const catalog = render(Settings, { ...props, engines: experimental });
      const both = renderExperiments(render);
      for (const key of ["macDiffuWarning", "macDiffuLicense", "macLtxRequirements"]) {
        for (const page of [help, catalog, both.panel]) assert.ok(page.includes(t(key)), key);
      }
      assert.ok(catalog.includes(t("macExperimental")));
      assert.ok(catalog.includes(t("chooseModel")));
      assert.ok(!catalog.includes(t("linkSource")));
      assert.ok(!catalog.includes(t("manageRoot")));
      assert.ok(both.panel.includes(t("macExperimental")));
      assert.match(both.panel, /11\.2 GB/);
      assert.ok(both.summary.includes(diffu.display_name));
      assert.ok(both.summary.includes(ltx.display_name));
      const estimates = render(InstallEstimates, { engine: ltx });
      assert.match(estimates, /16\.5 GB/);
      assert.match(estimates, /36 GiB/);
      assert.doesNotMatch(estimates + both.panel + catalog,
        /32 GB|model_index\.json|Chunk frames|Inference steps|Model weights path|Staged passes|Staged mode|VRAM/);
      for (const key of ["dryWatermark", "dryMosaic", "skipCheck", "crop"]) {
        assert.ok(!both.panel.includes(t(key)), key);
      }
      assert.equal(both.draft.media.getPipelineError(), null);
      assert.equal(both.draft.media.dryRunInpaint, false);
      assert.equal(both.draft.media.stageOptions.crop_padding, 0);
      assert.deepEqual(both.draft.media.buildStages(), [
        { stage: "watermark_removal", engine_id: diffu.id, mask_regions: [mask], crop_padding: 0,
          chunk_frames: 22, max_img_size: 512, num_inference_steps: 2, model_path: null, dry_run_inpaint: false },
        { stage: "mosaic_restoration", engine_id: ltx.id, model: "kiyo-ltx-v1.2",
          sensitivity: "medium", staged_mode: "single", staged_passes: 1, skip_check: false, dry_run_restore: false },
      ]);
      const blocked = { ...ltx, unavailable_reason: "insufficient_unified_memory", installable: false };
      const lowMemory = { engines: [...props.engines, blocked, diffu] };
      const lowSettings = render(Settings, { ...props, ...lowMemory, initialEngineId: blocked.id });
      assert.ok(lowSettings.includes(t("macLtxBlocked")));
      assert.ok(!lowSettings.includes(t("macLtxRequirements")));
      const stale = renderExperiments(render, lowMemory);
      const disabled = stale.draft.mosaic.macMosaicOptions.find(option => option.value === ltx.id);
      assert.equal(disabled.disabled, true);
      assert.equal(disabled.description, t("macLtxBlocked"));
      assert.ok(stale.summary.includes(t("macLtxBlocked")));
      assert.equal(stale.draft.media.getPipelineError(), "macLtxBlocked");
      assert.deepEqual(previewButtonState(false, false, false, stale.draft.preview.blockReason),
        { disabled: true, reason: "macLtxBlocked" });
      for (const action of ["preview", "job"]) {
        assert.deepEqual(installCandidates(stale.draft.media.activeEngines, action, true, true), [diffu]);
      }
      const unaffected = renderPanel(render, PipelineSettings, () => {}, lowMemory);
      assert.equal(unaffected.draft.media.getPipelineError(), null);
      assert.equal(unaffected.draft.media.buildStages()[0].engine_id, "mosaic-kukkiri-kiyo-v4");
      const painter = renderPainter(render, true);
      assert.ok(painter.panel.includes(t("neighbor")));
      assert.ok(!painter.panel.includes(t("fp16")));
      assert.equal(painter.stage.fp16, false);
      const edited = renderPainter(render, true, true);
      assert.equal(edited.stage.fp16, false);
      assert.equal(edited.stage.neighbor_length, 8);
      const windowsPainter = renderPainter(render, false);
      assert.ok(windowsPainter.panel.includes(t("fp16")));
      assert.equal(windowsPainter.stage.fp16, true);
      assert.equal(renderPainter(render, false, false).stage.fp16, false);
      const apple = renderUpscale(render, seed);
      assert.match(apple.panel, /SeedVR2 3B FP16/);
      assert.match(apple.summary, /SeedVR2 3B FP16/);
      assert.ok(apple.panel.includes(t("macSeedTitle")));
      assert.ok(apple.panel.includes(t("macSeedMemory")));
      assert.match(apple.panel, /7\.3\s*GB/);
      assert.doesNotMatch(apple.panel + apple.summary, /FP8|CUDA|SeedVR2 7B|Precision|Color correction|VAE|Batch size|Blocks to swap|Model weights path/);
      assert.doesNotMatch(apple.summary, /FlashVSR/);
      assert.ok(!apple.panel.includes(t("macFlashMemory")));
      for (const label of ["upscaleOutputHint", "dryUpscale", "tileSize", "weightsFile"]) {
        assert.ok(!apple.panel.includes(t(label)));
      }
      assert.deepEqual(apple.stage, {
        stage: "upscaling", engine_id: seed, scale: 2, precision: "fp16", attention: "sdpa",
        color_correction: "none", batch_size: 1, blocks_to_swap: 0,
        vae_encode_tile_size: 128, vae_decode_tile_size: 128, vae_overlap: 32,
        model_path: null, dry_run_upscale: false,
      });
      const { seedEncodeTile, seedDecodeTile, seedVaeOverlap, seedBatchSize } = apple.submission;
      assert.deepEqual([seedEncodeTile, seedDecodeTile, seedVaeOverlap, seedBatchSize], [128, 128, 32, 1]);
      const large = renderUpscale(render, seed7, {}, 4);
      assert.deepEqual(large.stage, { ...apple.stage, engine_id: seed7 });
      assert.equal(large.error, null);
      assert.match(large.summary, /SeedVR2 7B FP16/);
      assert.ok(large.panel.includes(t("macSeed7Requirements")));
      assert.ok(!large.panel.includes(t("macSeedMemory")));
      assert.doesNotMatch(large.panel + large.summary, /FP8|CUDA|VAE|Blocks to swap/);
      const seven = props.engines.find(e => e.id === seed7);
      const estimate = render(InstallEstimates, { engine: seven });
      assert.match(estimate, /17 GB/);
      assert.match(estimate, /32 GiB/);
      const limited = { ...seven, installable: false, unavailable_reason: "insufficient_unified_memory" };
      const smallMac = { engines: props.engines.map(e => e.id === seed7 ? limited : e) };
      const limitedSettings = render(Settings, { ...props, ...smallMac });
      assert.ok(limitedSettings.includes(t("macSeed7Blocked")));
      assert.ok(!limitedSettings.includes(t("macLtxBlocked")));
      const staleSeven = renderUpscale(render, seed7, smallMac);
      const disabledSeven = staleSeven.options.find(o => o.value === seed7);
      assert.equal(disabledSeven.disabled, true);
      assert.equal(disabledSeven.description, t("macSeed7Blocked"));
      assert.equal(staleSeven.error, "macSeed7Blocked");
      assert.ok(staleSeven.summary.includes(t("macSeed7Blocked")));
      assert.deepEqual(previewButtonState(false, false, false, staleSeven.preview.blockReason),
        { disabled: true, reason: "macSeed7Blocked" });
      for (const action of ["preview", "job"]) {
        assert.deepEqual(installCandidates([limited], action, true, true), []);
      }
      assert.equal(renderUpscale(render, seed, smallMac).error, null);
      const turbo = renderUpscale(render, flash, {}, 4);
      assert.match(turbo.panel, /upscale-flashvsr-plus/);
      assert.match(turbo.summary, /FlashVSR\+ Turbo/);
      assert.ok(turbo.panel.includes(t("macFlashTitle")));
      assert.ok(turbo.panel.includes(t("macFlashMemory")));
      assert.match(turbo.panel, /7\s*GB/);
      assert.doesNotMatch(turbo.panel + turbo.summary, /CUDA|tiny-long|VAE/);
      assert.doesNotMatch(turbo.summary, /SeedVR2/);
      assert.ok(!turbo.panel.includes(t("macSeedMemory")));
      for (const label of ["upscaleOutputHint", "dryUpscale", "tileSize", "tileOverlap", "weightsFile", "sparse", "local", "color"]) {
        assert.ok(!turbo.panel.includes(t(label)));
      }
      assert.deepEqual(turbo.stage, {
        stage: "upscaling", engine_id: flash, scale: 2, mode: "tiny",
        tile_size: 128, tile_overlap: 8, attention: "sdpa", sparse_ratio: 2, local_range: 11,
        color_fix: true, model_path: null, dry_run_upscale: false,
      });
      if (language === "en") {
        assert.equal(renderExperiments(render, {}, false).draft.media.getPipelineError(), "noMask");
        const hevcOnly = { ffmpegStatus: { ...props.ffmpegStatus, supported_codecs: ["hevc"] } };
        assert.equal(renderExperiments(render, hevcOnly).draft.media.getPipelineError(), "macVideoMissing");
        const unavailable = renderExperiments(render, { engines: props.engines });
        assert.doesNotMatch(unavailable.panel + unavailable.summary, /kiyo-ltx|DiffuEraser/);
        const legacy = renderExperiments(render, { mac: false });
        assert.match(legacy.panel, /Staged mode/);
        assert.match(legacy.panel, /Model weights path/);
        assert.deepEqual(legacy.draft.media.buildStages(), [
          { stage: "watermark_removal", engine_id: diffu.id, mask_regions: [mask], crop_padding: 128,
            chunk_frames: 8, max_img_size: 768, num_inference_steps: 4, model_path: "custom", dry_run_inpaint: true },
          { stage: "mosaic_restoration", engine_id: ltx.id, model: "kiyo-ltx-v1.2",
            sensitivity: "medium", staged_mode: "staged", staged_passes: 5, min_free_vram_mb: 7680,
            skip_check: true, dry_run_restore: true },
        ]);
        const noWhisperX = renderSubtitles(render, "stt-whisperx", {
          engines: props.engines.filter(engine => engine.id !== "stt-whisperx"),
        });
        assert.doesNotMatch(noWhisperX.panel + noWhisperX.summary, /stt-whisperx|4\.4\s*GB/);
        assert.deepEqual(noWhisperX.draft.submission.buildSubtitle(), defaultSpeech);
        const noMpsSpeech = renderSubtitles(render, "stt-whisperx", {
          engines: props.engines.map(e => e.stage === "speech_recognition" ? { ...e, compute_backend: "cuda" } : e),
        });
        assert.deepEqual(noMpsSpeech.draft.subtitles.macSpeechOptions, []);
        assert.equal(noMpsSpeech.draft.media.getPipelineError(), "macResources");
        const windowsSpeech = renderSubtitles(render, "stt-whisperx", { mac: false, video: true, privateMode: false, mux: true, translate: true });
        assert.equal(windowsSpeech.draft.preview.needsVideoStage, false);
        assert.ok(windowsSpeech.panel.includes(t("sourceLang")));
        assert.ok(windowsSpeech.panel.includes(t("targetLang")));
        assert.equal(windowsSpeech.draft.submission.buildSubtitle().target_language, "ko");
        assert.equal(windowsSpeech.draft.submission.buildSubtitle().remote_profile_id, "previous-profile");
        assert.ok(windowsSpeech.panel.includes(t("softMuxEnabledDesc")));
        assert.equal(windowsSpeech.draft.submission.buildSubtitle().soft_mux, true);
        const extra = ["upscale-unknown"].map(id => ({
          ...props.engines.find(e => e.id === seed), id, display_name: id,
        }));
        const defaults = renderUpscale(render, undefined, { engines: [...props.engines, ...extra] });
        assert.deepEqual(defaults.options, [
          { value: "upscale-tspan", label: "TSPAN" },
          { value: seed, label: "SeedVR2 3B FP16" },
          { value: seed7, label: "SeedVR2 7B FP16", disabled: false, description: t("macExperimental") },
          { value: flash, label: "FlashVSR+ Turbo" },
        ]);
        assert.equal(defaults.stage.engine_id, "upscale-tspan");
        assert.equal(defaults.stage.scale, 2);
        assert.ok(defaults.panel.includes(t("upscaleOutputHint")));
        assert.ok(defaults.panel.includes(t("tileSize")));
        const size = { width: "1920", height: "1080", lockAspect: false };
        const custom = renderUpscale(render, "upscale-tspan", {}, size);
        assert.deepEqual(custom.stage.output_size, { width: 1920, height: 1080 });
        assert.ok(!("scale" in custom.stage));
        assert.match(custom.summary, /1920 × 1080/);
        const odd = { ...size, width: "1919" };
        assert.equal(renderUpscale(render, "upscale-tspan", {}, odd).error, "invalidOutputSize");
        assert.equal(renderUpscale(render, "upscale-tspan", {}, 1.5).stage.scale, 1.5);
        for (const id of [seed, seed7, flash]) {
          const fixed = renderUpscale(render, id, {}, odd);
          assert.equal(fixed.error, null);
          assert.equal(fixed.stage.scale, 2);
          assert.ok(!("output_size" in fixed.stage));
          const customWindows = renderUpscale(render, id, { mac: false }, size);
          assert.deepEqual(customWindows.stage.output_size, custom.stage.output_size);
          assert.ok(!("scale" in customWindows.stage));
          const missingEngine = renderUpscale(render, id, { engines: props.engines.filter(e => e.id !== id) });
          assert.deepEqual(missingEngine.options, defaults.options.filter(option => option.value !== id));
          assert.equal(missingEngine.stage.engine_id, "upscale-tspan");
        }
        const cudaOnly = renderUpscale(render, seed, {
          engines: props.engines.map(e => e.stage === "upscaling" ? { ...e, compute_backend: "cuda" } : e),
        });
        assert.deepEqual(cudaOnly.options, []);
        assert.equal(cudaOnly.error, "macResources");
        const windows = renderUpscale(render, seed, { mac: false });
        assert.match(windows.panel, /SeedVR2 3B FP8/);
        assert.match(windows.summary, /SeedVR2 3B FP8/);
        assert.match(windows.panel, /VAE encode tile size/);
        assert.deepEqual(windows.stage, {
          stage: "upscaling", engine_id: seed, ...cudaTier.recommended_params[seed], scale: 2,
          attention: "sdpa", model_path: "custom.safetensors", dry_run_upscale: true,
        });
        const legacyFlash = renderUpscale(render, flash, { mac: false }, 3);
        assert.doesNotMatch(legacyFlash.panel + legacyFlash.summary, /FlashVSR\+ Turbo/);
        for (const label of ["mode", "sparse", "local", "color", "dryUpscale"]) {
          assert.ok(legacyFlash.panel.includes(t(label)));
        }
        assert.deepEqual(legacyFlash.stage, {
          stage: "upscaling", engine_id: flash, scale: 3, ...windowsFlash, dry_run_upscale: true,
        });
      }
      const missing = render(Workbench, { ...props, ffmpegStatus: { ...props.ffmpegStatus, available: false } });
      assert.match(missing, /brew install ffmpeg/);
      assert.doesNotMatch(missing, /H\.264 \/ AVC/);
    }
  } finally {
    delete globalThis.window;
    if (saved) Object.defineProperty(globalThis, "localStorage", saved);
    else delete globalThis.localStorage;
    await server.close();
  }
});
