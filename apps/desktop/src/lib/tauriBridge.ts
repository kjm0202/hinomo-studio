import { localAppVersion } from "./appUpdate.ts";
import { recoveryDestination } from "./privateRecovery.ts";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type {
  FfmpegInstallProgressEvent,
  FfmpegStatus,
  SystemResourcesInfo,
  PowerCountdownEvent,
  PowerActionStatusResponse,
  SchedulePowerActionInput,
  EngineCatalogItem,
  EnginePaths,
  AppUpdate,
  PortableStatus,
  UpdateReport,
  EngineInstallProgressEvent,
  OperationSnapshot,
  PreviewProgressEvent,
  EngineInstallStatus,
  FrameRate,
  FrameResponse,
  HardwareTierInfo,
  JobProgressEvent,
  JobSummary,
  JobStorage,
  CheckpointFile,
  RecoverablePrivateSession,
  PreviewSampleInput,
  PreviewSampleResponse,
  ProbeMediaResponse,
  SaveTermDictionaryInput,
  SaveTranslationProfileInput,
  Stage,
  SubmitJobInput,
  TermDictionary,
  TranslationProfileView,
} from "./types";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

const FALLBACK_ENGINES = ([
  {
    id: "watermark-lama",
    stage: "watermark_removal",
    display_name: "LaMa",
    license: "Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 4096,
    entrypoint: "engines/watermark-lama/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "watermark-propainterx",
    stage: "watermark_removal",
    display_name: "ProPainterX",
    license: "S-Lab License 1.0",
    non_commercial: true,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 8192,
    entrypoint: "engines/watermark-propainterx/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "watermark-diffueraser",
    stage: "watermark_removal",
    display_name: "DiffuEraser",
    license: "Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 12288,
    entrypoint: "engines/watermark-diffueraser/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "mosaic-kukkiri-kiyo-v4",
    stage: "mosaic_restoration",
    display_name: "kukkiri kiyo-v4",
    license: "GPL-3.0-only AND Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 6000,
    entrypoint: "engines/mosaic-kukkiri-kiyo-v4/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "mosaic-kukkiri-kiyo-ltx-v12",
    stage: "mosaic_restoration",
    display_name: "kukkiri kiyo-ltx-v1.2 (LTX-2.5)",
    license: "GPL-3.0-only AND Apache-2.0; weights: LTX-2.x Community License",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 7680,
    entrypoint: "engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "mosaic-lada-basicvsrpp",
    stage: "mosaic_restoration",
    display_name: "lada BasicVSR++",
    license: "AGPL-3.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 6144,
    entrypoint: null,
    installable: false,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "upscale-tspan",
    stage: "upscaling",
    display_name: "TSPAN",
    license: "MIT (spandrel); default weights: Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 4096,
    entrypoint: "engines/upscale-tspan/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "upscale-flashvsr-plus",
    stage: "upscaling",
    display_name: "FlashVSR+",
    license: "Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 8192,
    entrypoint: "engines/upscale-flashvsr-plus/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "upscale-seedvr2-3b",
    stage: "upscaling",
    display_name: "SeedVR2 3B FP8",
    license: "Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 8192,
    entrypoint: "engines/upscale-seedvr2-3b/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "upscale-seedvr2-7b",
    stage: "upscaling",
    display_name: "SeedVR2 7B",
    license: "Apache-2.0",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 16384,
    entrypoint: "engines/upscale-seedvr2-7b/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "upscale-rtx-byob",
    stage: "upscaling",
    display_name: "NVIDIA RTX Video SDK (BYOB)",
    license: "NVIDIA proprietary SDK license",
    non_commercial: false,
    byob: true,
    resource_kind: "gpu",
    min_vram_mb: 4096,
    entrypoint: null,
    installable: false,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "stt-kotoba-whisper",
    stage: "speech_recognition",
    display_name: "Kotoba-Whisper (faster-whisper)",
    license: "MIT (faster-whisper); model terms apply",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 4096,
    entrypoint: "engines/stt-kotoba-whisper/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
  {
    id: "stt-whisperx",
    stage: "speech_recognition",
    display_name: "WhisperX",
    license: "BSD-2-Clause; model terms apply",
    non_commercial: false,
    byob: false,
    resource_kind: "gpu",
    min_vram_mb: 6144,
    entrypoint: "engines/stt-whisperx/entrypoint.py",
    installable: true,
    installed: false,
    disk_bytes: 0,
    venv_path: null,
    byob_path: null,
  },
] satisfies Omit<EngineCatalogItem, "weights_ready" | "weights_bytes" | "weights_path" | "weights_note">[]).map(engine => ({
  ...engine,
  weights_ready: false,
  weights_bytes: 0,
  weights_path: null,
  weights_note: "",
}));

function requireTauri(action: string): never {
  throw new Error(
    `${action} requires the Hinomo Studio desktop runtime (Tauri). Launch via the desktop app to execute local media and Engine pipelines.`
  );
}

export async function pickVideoFile(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await openDialog({
    multiple: false,
    directory: false,
    filters: [
      {
        name: "Video",
        extensions: ["mp4", "mkv", "mov", "webm", "avi", "ts", "m2ts"],
      },
    ],
  });
  return typeof selected === "string" ? selected : null;
}

export async function pickDirectory(title?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await openDialog({
    multiple: false,
    directory: true,
    title,
  });
  return typeof selected === "string" ? selected : null;
}

export const getJobStorage = (): Promise<JobStorage> => isTauriRuntime()
  ? invoke<JobStorage>("job_storage")
  : Promise.resolve({ files: [], retention_days: 0 });

export const openCheckpointFolder = (file: CheckpointFile) =>
  invoke<void>("open_checkpoint_folder", { file });

export const deleteCheckpoint = (file: CheckpointFile) =>
  invoke<void>("delete_checkpoint", { file });

export const removeJobHistory = (jobs: JobSummary[], files: CheckpointFile[]) =>
  invoke<number>("remove_job_history", {
    entries: jobs.map(({ id, run_generation }) => ({ id, run_generation })),
    files,
  });

export const openJobOutput = (jobId: string, index: number, folder: boolean) =>
  invoke<void>("open_job_output", { jobId, index, folder });

export const setCheckpointRetention = (days: number) =>
  invoke<void>("set_checkpoint_retention", { days });

export const startCheckpointPlayback = (file: CheckpointFile, startMs: number) =>
  invoke<string>("start_checkpoint_playback", { file, startMs });

export const readCheckpointPlayback = (session: string) =>
  invoke<ArrayBuffer>("read_checkpoint_playback", { session });

export const stopCheckpointPlayback = (session: string) =>
  invoke<void>("stop_checkpoint_playback", { session });

export async function probeMedia(path: string, fromStart = false): Promise<ProbeMediaResponse> {
  if (!isTauriRuntime()) {
    requireTauri("Media probing");
  }
  return invoke<ProbeMediaResponse>("probe_media", { path, fromStart });
}

export async function extractPreviewFrame(
  path: string,
  timestampMs: number
): Promise<FrameResponse> {
  if (!isTauriRuntime()) {
    requireTauri("Frame extraction");
  }
  return invoke<FrameResponse>("extract_preview_frame", {
    path,
    timestampMs,
  });
}

export async function listEngines(): Promise<EngineCatalogItem[]> {
  if (!isTauriRuntime()) {
    return FALLBACK_ENGINES;
  }
  return invoke<EngineCatalogItem[]>("list_engines");
}

export const saveEnginePaths = (engineId: string, paths: EnginePaths) =>
  invoke<void>("save_engine_paths", { engineId, paths });

export const syncPrivateMode = (privateMode: boolean) =>
  isTauriRuntime() ? invoke<void>("set_private_mode", { privateMode }) : Promise.resolve();

export const checkAppUpdate = (privateMode: boolean, forceManual: boolean) =>
  isTauriRuntime()
    ? invoke<AppUpdate>("check_app_update", { privateMode, forceManual })
    : Promise.resolve<AppUpdate>({
        status: "unavailable", current_version: localAppVersion, latest_version: "", latest_tag: "",
        summary: "", release_url: "", auto_check_updates: false,
      });

export const dismissAppUpdate = (latestTag: string) =>
  isTauriRuntime()
    ? invoke<AppUpdate>("dismiss_app_update", { latestTag })
    : checkAppUpdate(false, false);

export const openAppRelease = (latestTag: string) =>
  isTauriRuntime() ? invoke<void>("open_app_release", { latestTag }) : Promise.resolve();

export const checkEngineUpdates = (privateMode: boolean, forceManual: boolean) =>
  invoke<UpdateReport>("check_engine_updates", { privateMode, forceManual });

export const setAutoCheckUpdates = (enabled: boolean) =>
  invoke<UpdateReport>("set_auto_check_updates", { enabled });

export const dismissEngineUpdate = (engineId: string, latestRev: string) =>
  invoke<UpdateReport>("dismiss_engine_update", { engineId, latestRev });

export const openEngineChanges = (engineId: string, latestRev: string) =>
  invoke<void>("open_engine_changes", { engineId, latestRev });

export async function installEngine(
  engineId: string,
  acceptedLicense: boolean
): Promise<EngineInstallStatus> {
  if (!isTauriRuntime()) {
    requireTauri("Engine installation");
  }
  return invoke<EngineInstallStatus>("install_engine", {
    engineId,
    acceptedLicense,
  });
}

export async function uninstallEngine(engineId: string): Promise<void> {
  if (!isTauriRuntime()) {
    requireTauri("Engine removal");
  }
  await invoke<void>("uninstall_engine", { engineId });
}

export async function registerByobEngine(
  engineId: string,
  sdkPath: string,
  acceptedLicense: boolean
): Promise<EngineInstallStatus> {
  if (!isTauriRuntime()) {
    requireTauri("BYOB SDK registration");
  }
  return invoke<EngineInstallStatus>("register_byob_engine", {
    engineId,
    sdkPath,
    acceptedLicense,
  });
}

const FALLBACK_HARDWARE_TIER: HardwareTierInfo = {
  detected: false,
  tier: "gb16",
  tier_key: "tier_16gb",
  tier_label: "16 GB",
  total_vram_mb: 16384,
  available_vram_mb: 14336,
  recommended_params: {
    "watermark-lama": { crop_padding: 64 },
    "watermark-diffueraser": {
      crop_padding: 64,
      chunk_frames: 16,
      max_img_size: 960,
      num_inference_steps: 2,
    },
    "mosaic-kukkiri-kiyo-v4": { model: "kiyo-v4", sensitivity: "high" },
    "mosaic-kukkiri-kiyo-ltx-v12": {
      model: "kiyo-ltx-v1.2",
      sensitivity: "high",
      staged_passes: 3,
      staged_mode: "auto",
    },
    "upscale-tspan": { scale: 2, tile_size: 512, tile_overlap: 32 },
    "upscale-seedvr2-3b": {
      precision: "fp8",
      attention: "sdpa",
      color_correction: "lab",
      scale: 2,
      vae_encode_tile_size: 512,
      vae_decode_tile_size: 512,
      vae_overlap: 64,
      batch_size: 5,
      blocks_to_swap: 0,
      batch_constraint: "4n+1",
    },
    "upscale-seedvr2-7b": {
      precision: "fp8",
      attention: "sdpa",
      color_correction: "lab",
      scale: 2,
      vae_encode_tile_size: 512,
      vae_decode_tile_size: 512,
      vae_overlap: 64,
      batch_size: 1,
      blocks_to_swap: 16,
      batch_constraint: "4n+1",
    },
  },
};

export async function detectHardwareTier(): Promise<HardwareTierInfo> {
  if (!isTauriRuntime()) {
    return FALLBACK_HARDWARE_TIER;
  }
  return invoke<HardwareTierInfo>("detect_hardware_tier");
}

export async function runPreviewSample(
  request: PreviewSampleInput
): Promise<PreviewSampleResponse> {
  if (!isTauriRuntime()) {
    requireTauri("Preview Sample execution");
  }
  return invoke<PreviewSampleResponse>("run_preview_sample", { request });
}

export async function submitJob(request: SubmitJobInput): Promise<JobSummary> {
  if (!isTauriRuntime()) {
    requireTauri("Job submission");
  }
  const subtitle = request.subtitle;
  if (request.private_mode && subtitle?.approve_private_remote &&
      (!subtitle.approved_private_remote_origin || !subtitle.private_remote_approval_id)) {
    throw new Error("Private remote translation requires an approved origin and a single-use ID.");
  }
  return invoke<JobSummary>("submit_job", { request });
}

export async function listRecoverablePrivateSessions(): Promise<RecoverablePrivateSession[]> {
  if (!isTauriRuntime()) return [];
  return invoke<RecoverablePrivateSession[]>("list_recoverable_private_sessions");
}

export async function resumePrivateRecoverySession(
  sessionId: string,
  outputDirectory?: string | null,
  sameAsSource = false,
): Promise<JobSummary> {
  if (!isTauriRuntime()) {
    return {
      id: sessionId, source_media: "", output_directory: "", private_mode: true,
      state: "completed", phase: "completed", completed: 0, total: 0,
      message: null, failure: null, outputs: [], untranslated_count: 0,
      codec: null, stage_order: [], completed_stages: [], resumable: false, run_generation: 0,
    };
  }
  const destination = recoveryDestination(outputDirectory, sameAsSource);
  return invoke<JobSummary>("resume_private_recovery_session", {
    sessionId, outputDirectory: destination.outputDirectory, sameAsSource,
  });
}

export async function discardPrivateRecoverySession(sessionId: string): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return invoke<boolean>("discard_private_recovery_session", { sessionId });
}

export async function resumeJob(jobId: string): Promise<JobSummary> {
  if (!isTauriRuntime()) {
    requireTauri("Job resume");
  }
  return invoke<JobSummary>("resume_job", { jobId });
}

export async function cancelJob(jobId: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    return false;
  }
  return invoke<boolean>("cancel_job", { jobId });
}

export async function listJobs(): Promise<JobSummary[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<JobSummary[]>("list_jobs");
}

let fallbackProfiles: TranslationProfileView[] = [
  {
    id: "preview-deepseek",
    name: "DeepSeek (Preview)",
    base_url: "https://api.deepseek.com/v1/chat/completions",
    model: "deepseek-chat",
    is_local: false,
    has_credential: false,
  },
  {
    id: "preview-local",
    name: "Basalt Local (Preview)",
    base_url: "http://127.0.0.1:11434/v1/chat/completions",
    model: "qwen2.5:14b",
    is_local: true,
    has_credential: false,
  },
];

let fallbackDictionaries: TermDictionary[] = [
  {
    name: "default-preview",
    entries: [{ source: "星の名前", target: "별의 이름" }],
  },
];

export async function listTranslationProfiles(): Promise<
  TranslationProfileView[]
> {
  if (!isTauriRuntime()) {
    return [...fallbackProfiles];
  }
  return invoke<TranslationProfileView[]>("list_translation_profiles");
}

export async function saveTranslationProfile(
  input: SaveTranslationProfileInput
): Promise<TranslationProfileView> {
  if (!isTauriRuntime()) {
    const id = input.id?.trim() || `profile-${Date.now()}`;
    const existing = fallbackProfiles.find((item) => item.id === id);
    const hasCredential = input.clear_api_key
      ? false
      : Boolean(input.api_key?.trim()) || Boolean(existing?.has_credential);
    const saved: TranslationProfileView = {
      id,
      name: input.name.trim(),
      base_url: input.base_url.trim(),
      model: input.model.trim(),
      is_local: input.is_local,
      has_credential: hasCredential,
    };
    fallbackProfiles = [
      ...fallbackProfiles.filter((item) => item.id !== id),
      saved,
    ].sort((a, b) => a.id.localeCompare(b.id));
    return saved;
  }
  return invoke<TranslationProfileView>("save_translation_profile", { input });
}

export async function deleteTranslationProfile(id: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    const before = fallbackProfiles.length;
    fallbackProfiles = fallbackProfiles.filter((item) => item.id !== id);
    return fallbackProfiles.length < before;
  }
  return invoke<boolean>("delete_translation_profile", { id });
}

export async function listTermDictionaries(): Promise<TermDictionary[]> {
  if (!isTauriRuntime()) {
    return fallbackDictionaries.map((dict) => ({
      name: dict.name,
      entries: dict.entries.map((entry) => ({ ...entry })),
    }));
  }
  return invoke<TermDictionary[]>("list_term_dictionaries");
}

export async function saveTermDictionary(
  dictionary: SaveTermDictionaryInput
): Promise<TermDictionary> {
  if (!isTauriRuntime()) {
    const saved: TermDictionary = {
      name: dictionary.name.trim(),
      entries: dictionary.entries.map((entry) => ({
        source: entry.source.trim(),
        target: entry.target.trim(),
      })),
    };
    fallbackDictionaries = [
      ...fallbackDictionaries.filter((item) => item.name !== saved.name),
      saved,
    ].sort((a, b) => a.name.localeCompare(b.name));
    return saved;
  }
  return invoke<TermDictionary>("save_term_dictionary", { dictionary });
}

export async function deleteTermDictionary(name: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    const before = fallbackDictionaries.length;
    fallbackDictionaries = fallbackDictionaries.filter(
      (item) => item.name !== name
    );
    return fallbackDictionaries.length < before;
  }
  return invoke<boolean>("delete_term_dictionary", { name });
}

export async function listActiveOperations(): Promise<OperationSnapshot[]> {
  return isTauriRuntime() ? invoke("list_active_operations") : [];
}

export async function cancelEngineInstall(engineId: string): Promise<void> {
  if (isTauriRuntime()) await invoke("cancel_engine_install", { engineId });
}

export async function cancelPreviewSample(): Promise<void> {
  if (isTauriRuntime()) await invoke("cancel_preview_sample");
}

export async function clearEngineWeights(engineId: string): Promise<number> {
  return isTauriRuntime() ? invoke("clear_engine_weights", { engineId }) : 0;
}

export async function openEngineFolder(engineId: string, target: "runtime" | "weights"): Promise<void> {
  if (isTauriRuntime()) await invoke("open_engine_folder", { engineId, target });
}

export async function listenPreviewProgress(
  handler: (event: PreviewProgressEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen<PreviewProgressEvent>("preview-progress", event => handler(event.payload));
}

export async function subscribeInstallProgress(
  handler: (event: EngineInstallProgressEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<EngineInstallProgressEvent>("engine-install-progress", (e) =>
    handler(e.payload)
  );
}

export async function subscribeJobProgress(
  handler: (event: JobProgressEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<JobProgressEvent>("job-progress", (e) => handler(e.payload));
}

export function formatDurationMs(ms: number): string {
  const safe = Math.max(0, Math.round(ms));
  const totalSeconds = Math.floor(safe / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  const remainder = safe % 1000;
  return `${minutes}:${String(seconds).padStart(2, "0")}.${String(
    Math.floor(remainder / 10)
  ).padStart(2, "0")}`;
}

export function formatFps(rate: FrameRate): string {
  if (rate.denominator === 0) return "0 fps";
  const value = rate.numerator / rate.denominator;
  return `${Number.isInteger(value) ? value.toFixed(0) : value.toFixed(2)} fps`;
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let size = bytes;
  let index = 0;
  while (size >= 1024 && index < units.length - 1) {
    size /= 1024;
    index += 1;
  }
  return `${size >= 10 || index === 0 ? size.toFixed(0) : size.toFixed(1)} ${units[index]}`;
}

export function stageLabel(stage: Stage): string {
  switch (stage) {
    case "watermark_removal":
      return "Watermark Removal";
    case "mosaic_restoration":
      return "Mosaic Restoration";
    case "upscaling":
      return "Upscaling";
    case "speech_recognition":
      return "Speech Recognition";
    case "subtitle_translation":
      return "Subtitle Translation";
  }
}

export async function onVideoDrop(handler: (paths: string[]) => void): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type === "drop" && payload.paths.length) handler(payload.paths);
  });
}

export async function getFfmpegStatus(): Promise<FfmpegStatus> {
  if (isTauriRuntime()) return invoke<FfmpegStatus>("get_ffmpeg_status");
  return {
    available: true,
    source: "system_path",
    ffmpeg_path: "ffmpeg",
    ffprobe_path: "ffprobe",
    version: "ffmpeg (preview)",
    auto_install_supported: true,
  };
}

export async function installFfmpeg(): Promise<FfmpegStatus> {
  if (isTauriRuntime()) return invoke<FfmpegStatus>("install_ffmpeg");
  return {
    available: true,
    source: "managed",
    ffmpeg_path: "data/tools/ffmpeg/bin/ffmpeg.exe",
    ffprobe_path: "data/tools/ffmpeg/bin/ffprobe.exe",
    version: "ffmpeg (preview)",
    auto_install_supported: true,
  };
}

export async function subscribeFfmpegInstallProgress(
  handler: (event: FfmpegInstallProgressEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) return () => {};
  return listen<FfmpegInstallProgressEvent>("ffmpeg-install-progress", (e) =>
    handler(e.payload)
  );
}

export async function getSystemResources(): Promise<SystemResourcesInfo> {
  if (isTauriRuntime()) return invoke("get_system_resources");
  return { detected: true, tier: "gb16", total_vram_mb: 16384, available_vram_mb: 16384, total_ram_gb: 32 };
}

const listeners = new Set<(event: PowerCountdownEvent) => void>();
let mockCountdown: PowerCountdownEvent | null = null;
let mockTimer: ReturnType<typeof setInterval> | undefined;

function emitMock(event: PowerCountdownEvent) {
  for (const handler of listeners) handler(event);
}

export async function onPowerCountdown(handler: (event: PowerCountdownEvent) => void): Promise<UnlistenFn> {
  if (isTauriRuntime()) return listen<PowerCountdownEvent>("power-countdown", event => handler(event.payload));
  listeners.add(handler);
  if (mockCountdown) handler(mockCountdown);
  return () => listeners.delete(handler);
}

export async function schedulePowerAction(input: SchedulePowerActionInput): Promise<PowerActionStatusResponse> {
  if (isTauriRuntime()) return invoke("schedule_power_action", { input });
  if (input.action === "none" || mockCountdown) {
    return { scheduled: false, action: input.action, status: "skipped" };
  }
  const event: PowerCountdownEvent = {
    action: input.action,
    remaining_seconds: input.grace_seconds ?? 60,
    status: "countdown",
    message: null,
  };
  mockCountdown = event;
  emitMock(event);
  mockTimer = setInterval(() => {
    event.remaining_seconds = Math.max(0, event.remaining_seconds - 1);
    if (event.remaining_seconds === 0) {
      clearInterval(mockTimer);
      mockCountdown = null;
      event.status = "executed";
    }
    emitMock({ ...event });
  }, 1000);
  return { scheduled: true, action: input.action, status: "countdown" };
}

export async function cancelPowerAction(): Promise<boolean> {
  if (isTauriRuntime()) return invoke("cancel_power_action");
  if (!mockCountdown) return false;
  clearInterval(mockTimer);
  const action = mockCountdown.action;
  mockCountdown = null;
  emitMock({ action, remaining_seconds: 0, status: "cancelled", message: null });
  return true;
}

export const confirmPortableHealth = () =>
  isTauriRuntime() ? invoke<void>("confirm_portable_health") : Promise.resolve();

export const portableStatus = (latestTag: string) =>
  isTauriRuntime() ? invoke<void>("portable_status", { latestTag }) : Promise.reject("manual");

export async function applyPortableUpdate(latestTag: string, progress: (status: PortableStatus) => void) {
  if (!isTauriRuntime()) throw new Error("Desktop only");
  const stop = await listen<PortableStatus>("portable-progress", event => progress(event.payload));
  try {
    await invoke<void>("apply_portable_update", { latestTag });
  } finally {
    stop();
  }
}
