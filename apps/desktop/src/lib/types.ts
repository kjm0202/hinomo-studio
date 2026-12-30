export type Stage =
  | "watermark_removal"
  | "mosaic_restoration"
  | "upscaling"
  | "speech_recognition"
  | "subtitle_translation";

export type VideoStage =
  | "watermark_removal"
  | "mosaic_restoration"
  | "upscaling";

export type StageOrder = VideoStage[];

export interface CheckpointFile {
  job_id: string;
  source_name: string;
  stage: VideoStage;
  path: string;
  bytes: number;
  modified_ms: number;
}

export interface JobStorage {
  files: CheckpointFile[];
  retention_days: number;
}

export type HardwareTier =
  | "below8_gb"
  | "gb8"
  | "gb12"
  | "gb16"
  | "gb24_plus";

export interface HardwareTierInfo {
  compute_backend?: "cuda" | "apple_mps";
  detected: boolean;
  tier: HardwareTier;
  tier_key: string;
  tier_label: string;
  total_vram_mb: number;
  available_vram_mb: number;
  recommended_params: Record<string, Record<string, unknown>>;
}

export type MosaicSensitivity = "low" | "medium" | "high";

export type UpscaleFactor = 1.5 | 2 | 3 | 4;
export type OutputSize = { width: number; height: number };

export type WatermarkEngineId = "watermark-lama" | "watermark-propainterx" | "watermark-diffueraser";

export type MosaicEngineId =
  | "mosaic-lada-basicvsrpp"
  | "mosaic-kukkiri-kiyo-v4"
  | "mosaic-kukkiri-kiyo-ltx-v12";

export type UpscaleEngineId =
  | "upscale-tspan"
  | "upscale-flashvsr-plus"
  | "upscale-seedvr2-3b"
  | "upscale-seedvr2-7b";

export type LtxStagedMode = "auto" | "single" | "staged";

export type SeedVr2Precision = "fp8" | "bf16" | "fp16";

export type SeedVr2Attention = "sdpa" | "flash_attn";

export type SeedVr2ColorCorrection = "lab" | "none";

export interface WatermarkAutoDetectInput {
  enabled: boolean;
  backend?: "auto" | "florence2" | "ocr" | "dry_run";
  prompts?: string[];
  target_texts?: string[];
  preserve_texts?: string[];
  sample_interval_frames?: number;
  keep_zone_overlap_threshold?: number;
}

export type VideoStageInput =
  | {
      stage: "watermark_removal";
      engine_id: WatermarkEngineId;
      mask_regions: NormalizedMaskRegion[];
      keep_zones?: NormalizedMaskRegion[];
      auto_detect?: WatermarkAutoDetectInput | null;
      neighbor_length?: number;
      ref_stride?: number;
      subvideo_length?: number;
      raft_iter?: number;
      mask_dilation?: number;
      fp16?: boolean;
      crop_padding?: number;
      chunk_frames?: number;
      max_img_size?: number;
      num_inference_steps?: number;
      model_path?: string | null;
      allow_download?: boolean;
      dry_run_inpaint: boolean;
    }
  | {
      stage: "mosaic_restoration";
      engine_id: MosaicEngineId;
      model?: "kiyo-v4" | "kiyo-ltx-v1.2" | "basicvsrpp-v1.2";
      sensitivity?: MosaicSensitivity;
      staged_mode?: LtxStagedMode;
      staged_passes?: number;
      min_free_vram_mb?: number;
      skip_check?: boolean;
      allow_download?: boolean;
      dry_run_restore: boolean;
    }
  | {
      stage: "upscaling";
      engine_id: UpscaleEngineId;
      mode?: "tiny" | "tiny-long" | "full";
      sparse_ratio?: number;
      local_range?: number;
      color_fix?: boolean;
      scale?: UpscaleFactor;
      output_size?: OutputSize;
      tile_size?: number;
      tile_overlap?: number;
      precision?: SeedVr2Precision;
      attention?: SeedVr2Attention;
      color_correction?: SeedVr2ColorCorrection;
      vae_encode_tile_size?: number;
      vae_decode_tile_size?: number;
      vae_overlap?: number;
      batch_size?: number;
      blocks_to_swap?: number;
      model_path?: string | null;
      dry_run_upscale: boolean;
    };

export type ResourceKind = "gpu" | "io";

export type VideoCodec = "hevc" | "av1" | "h264";
export type NvencCodec = VideoCodec;

export type NormalizedMaskRegion = [number, number, number, number];

export interface FrameRate {
  numerator: number;
  denominator: number;
}

export interface MediaInfo {
  width: number;
  height: number;
  frame_rate: FrameRate;
  duration_seconds: number;
  video_codec: string;
  audio_codecs: string[];
}

export interface ProbeMediaResponse {
  path: string;
  media_info: MediaInfo;
  preview_frame_data_url: string;
  preview_timestamp_ms: number;
}

export interface FrameResponse {
  timestamp_ms: number;
  data_url: string;
}

export interface EnginePaths {
  custom_root: string | null;
  external_source_dir: string | null;
  custom_model_dir: string | null;
}

export interface EnginePathView {
  settings: EnginePaths;
  source_dir: string | null;
  default_source_dir: string | null;
  model_dir: string;
  default_model_dir: string;
  source_origin: "managed" | "custom_root" | "external" | "env";
  env_override: string | null;
  source_missing: boolean;
  error: string | null;
}

export type PortableStatus = "ready" | "manual" | "private" | "security" | "permission" | "busy"
  | "conflict" | "network" | "failed" | "rollback" | "recovery" | "downloading" | "verifying" | "preparing";

export interface AppUpdate {
  status: "unavailable" | "up_to_date" | "dismissed" | "update_available";
  current_version: string;
  latest_version: string;
  latest_tag: string;
  summary: string;
  release_url: string;
  auto_check_updates: boolean;
}

export interface EngineUpdate {
  status: "unavailable" | "up_to_date" | "dismissed" | "update_available_unverified";
  pinned_rev: string;
  latest_rev: string;
  latest_label: string;
  summary: string;
  release_url: string;
}

export interface UpdateReport {
  auto_check_updates: boolean;
  engines: Record<string, EngineUpdate>;
}

export type WeightsState = "unknown" | "missing" | "partial" | "ready";

export interface EngineCatalogItem {
  compute_backend?: "cuda" | "apple_mps";
  unavailable_reason?: "not_installed" | "missing_resources" | "metal_unavailable" | "missing_videotoolbox" | "insufficient_unified_memory" | null;
  weights_status?: WeightsState;
  weights_managed?: boolean;
  estimated_weights_gb?: number | null;
  estimated_runtime_gb?: number | null;
  paths?: EnginePathView | null;
  id: string;
  stage: Stage;
  display_name: string;
  license: string;
  non_commercial: boolean;
  byob: boolean;
  resource_kind: ResourceKind;
  min_vram_mb: number;
  entrypoint: string | null;
  installable: boolean;
  installed: boolean;
  weights_ready: boolean;
  weights_bytes: number;
  weights_path: string | null;
  weights_note: string;
  disk_bytes: number;
  venv_path: string | null;
  byob_path: string | null;
}

export interface EngineInstallStatus {
  engine_id: string;
  installed: boolean;
  venv_path: string | null;
  disk_bytes: number;
  license: string;
  non_commercial: boolean;
  byob: boolean;
  byob_path: string | null;
}

export type InstallPhase =
  | "preparing_uv"
  | "creating_environment"
  | "installing_packages"
  | "finalizing";

export type ProgressScope = "overall" | "current_file" | "indeterminate";
export type OperationState = "running" | "cancelling" | "completed" | "cancelled" | "failed";
export type OperationKind = "install" | "preview" | "uninstall";

interface ProgressMetrics {
  percent?: number | null;
  progress_scope?: ProgressScope;
  downloaded_bytes?: number | null;
  total_bytes?: number | null;
  speed_bytes_per_sec?: number | null;
  eta_seconds?: number | null;
  current_item?: string | null;
  target_path?: string | null;
  started_at_unix_ms?: number | null;
  last_activity_unix_ms?: number | null;
  cancellable?: boolean;
}

export interface PreviewProgressEvent extends ProgressMetrics {
  operation_id: string;
  revision: number;
  engine_id?: string | null;
  stage?: string | null;
  state: OperationState;
  phase: string;
  message: string;
}

export interface OperationSnapshot extends Omit<PreviewProgressEvent, "stage"> {
  kind: OperationKind;
  step_index?: number;
  step_total?: number;
}

export interface EngineInstallProgressEvent extends Partial<OperationSnapshot> {
  engine_id: string;
  phase: string;
  message: string;
}

export interface ClipRangeInput {
  start_ms: number;
  end_ms: number;
}

export interface PreviewSampleInput {
  stages?: VideoStageInput[];
  hardware_tier?: HardwareTier | null;
  source_path: string;
  start_ms: number;
  end_ms: number;
  mask_regions: NormalizedMaskRegion[];
  crop_padding: number;
  dry_run_inpaint: boolean;
  private_mode: boolean;
  frame_samples: number;
}

export interface PreviewFramePair {
  timestamp_ms: number;
  before_data_url: string;
  after_data_url: string;
}

export interface PreviewSampleResponse {
  start_ms: number;
  end_ms: number;
  width: number;
  height: number;
  frames: PreviewFramePair[];
}

export type SttEngineId = "stt-kotoba-whisper" | "stt-whisperx";

export interface TranslationProfileView {
  id: string;
  name: string;
  base_url: string;
  model: string;
  is_local: boolean;
  has_credential: boolean;
}

export interface SaveTranslationProfileInput {
  id?: string | null;
  name: string;
  base_url: string;
  model: string;
  is_local: boolean;
  api_key?: string | null;
  clear_api_key?: boolean;
}

export interface TermEntry {
  source: string;
  target: string;
}

export interface TermDictionary {
  name: string;
  entries: TermEntry[];
}

export interface SaveTermDictionaryInput {
  name: string;
  entries: TermEntry[];
}

export interface SubtitleJobInput {
  stt_engine_id: SttEngineId;
  source_language: string;
  target_language: string;
  dry_run_stt: boolean;
  remote_profile_id: string | null;
  local_profile_id: string | null;
  local_only: boolean;
  local_required_vram_mb: number;
  dictionary_name: string | null;
  write_srt: boolean;
  dual_subtitles: boolean;
  soft_mux: boolean;
  approve_private_remote: boolean;
  approved_private_remote_origin: string | null;
  private_remote_approval_id: string | null;
  chunk_lines?: number | null;
}

export interface OutputArtifact {
  kind: "video" | "subtitle_track";
  path: string;
}

export type CheckpointMode = "lossless_ffv1" | "near_lossless_nvenc";

export interface SubmitJobInput {
  checkpoint_mode?: CheckpointMode;
  source_path: string;
  output_directory: string;
  clip_range: ClipRangeInput | null;
  stages: VideoStageInput[];
  hardware_tier: HardwareTier | null;
  mask_regions: NormalizedMaskRegion[];
  crop_padding: number;
  codec: NvencCodec;
  private_mode: boolean;
  dry_run_inpaint: boolean;
  subtitle?: SubtitleJobInput | null;
}

export interface RecoverablePrivateSession {
  session_id: string;
  kind: "kukkiri_parts" | "kukkiri_restored" | string;
  completed_parts: number;
  total_parts: number;
  total_bytes: number;
  updated_epoch_s: number;
  can_resume: boolean;
  model_label: string | null;
}

export interface JobSummary {
  id: string;
  source_media: string;
  output_directory: string;
  state: string;
  phase: string;
  completed: number;
  total: number;
  message: string | null;
  outputs: OutputArtifact[];
  untranslated_count: number;
  private_mode: boolean;
  codec: NvencCodec | null;
  failure: string | null;
  stage_order: Stage[];
  completed_stages: Stage[];
  resumable: boolean;
  run_generation: number;
}

export interface JobProgressEvent {
  job_id: string;
  stage_id: string;
  state: string;
  phase: string;
  completed: number;
  total: number;
  message: string | null;
  outputs: OutputArtifact[];
  untranslated_count: number;
  failure: string | null;
  private_mode: boolean;
  stage_order: Stage[];
  completed_stages: Stage[];
  resumable: boolean;
  run_generation: number;
}

export interface SystemResourcesInfo {
  compute_backend?: "cuda" | "apple_mps";
  mac_hardware?: {
    device_name: string | null;
    chip_name: string | null;
    cpu_cores: number | null;
    gpu_cores: number | null;
  };
  unified_memory_ready?: boolean | null;
  detected: boolean;
  tier: HardwareTier;
  total_vram_mb: number;
  available_vram_mb: number;
  total_ram_gb: number;
}

export type PowerAction = "none" | "sleep" | "shutdown";

export interface SchedulePowerActionInput {
  action: PowerAction;
  grace_seconds?: number;
  only_if_all_succeeded?: boolean;
  tracked_job_ids: string[];
}

export interface PowerActionStatusResponse {
  scheduled: boolean;
  action: PowerAction;
  status: string;
}

export type FfmpegSource = "system_path" | "bundled" | "managed" | "missing";

export interface FfmpegStatus {
  video_backend?: "nvenc" | "video_toolbox";
  supported_codecs?: VideoCodec[];
  available: boolean;
  source: FfmpegSource;
  ffmpeg_path: string | null;
  ffprobe_path: string | null;
  version: string | null;
  auto_install_supported: boolean;
}

export interface FfmpegInstallProgressEvent {
  phase: "downloading" | "verifying" | "extracting" | "finalizing";
  message: string;
  percent: number | null;
}

export interface PowerCountdownEvent {
  action: PowerAction;
  remaining_seconds: number;
  status: "countdown" | "executed" | "cancelled" | "failed" | "skipped";
  message: string | null;
}
