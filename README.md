<p align="center">
  <img src="docs/assets/icon.svg" width="112" alt="Hinomo Studio">
</p>

<h1 align="center">Hinomo Studio</h1>

<p align="center">Restore, upscale and subtitle video on your own GPU.</p>

<p align="center"><a href="README.md">English</a> · <a href="README.ko.md">한국어</a></p>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/Version-v1.3.0-2563eb">
  <img alt="License" src="https://img.shields.io/badge/License-Apache--2.0-16804b">
  <img alt="Platform" src="https://img.shields.io/badge/Platform-Windows%2011%20x64-0078d4">
  <img alt="GPU" src="https://img.shields.io/badge/GPU-NVIDIA%20CUDA-76b900">
  <img alt="AMD ROCm" src="https://img.shields.io/badge/GPU-AMD%20ROCm-b52126">
  <img alt="UI" src="https://img.shields.io/badge/UI-EN%20%7C%20KO%20%7C%20ZH-7654c4">
</p>

The portable ZIP includes both guides and the license files. Screenshots and source links are available in the GitHub repository.

## Screenshots

These screenshots show the actual frontend with simulated desktop responses. The displayed output frame was processed on an RTX 5070 Ti using `watermark-lama` and `upscale-tspan` (2x) to go from 640×360 to 1280×720.

![Workbench](docs/assets/screenshot-workbench.png)

**Workbench** · The watermark mask and media details for the 640×360 input video, with pipeline settings for LaMa watermark removal and TSPAN 2x upscaling.

![Split Compare](docs/assets/screenshot-split-compare.png)

**Split Compare** · The divider is at 50%. The left side shows the 1280×720 GPU output after LaMa watermark removal and TSPAN 2x upscaling. The right side shows the original 640×360 frame with its watermark.

![Engine Settings](docs/assets/screenshot-engines.png)

**Engine Settings** · Check FFmpeg readiness, minimum VRAM per engine, one-click setup or additional requirements, licenses and the non-commercial use restriction for ProPainterX.

## Key Features

| Feature | What you can do |
|---|---|
| Mosaic restoration | Choose a kukkiri model and adjust sensitivity. |
| Watermark removal | Draw a mask or use ProPainterX detection and keep zones. |
| Upscaling | Choose 1.5×, 2×, 3×, 4× or an exact output resolution. Adjust tile size or batch settings. |
| Subtitles and translation | Transcribe speech, translate subtitle tracks and apply a glossary. A configured local profile can retry failed remote chunks. |
| Media pipeline | Reorder stages, select a clip and compare a 1–5 second sample. Resume from lossless FFV1 checkpoints and export with NVENC or AMF and original audio passthrough. |
| Engine settings | One-click setup suggests default paths. Choose custom locations, link existing folders and check upstream update alerts. |
| Private mode | Keep source paths out of persistent history, require per-job approval for remote translation and recover valid sessions anonymously after a crash. |
| Power control | Optionally sleep or shut down after the queue finishes. The default 60-second countdown is cancellable. |
| Interface and presets | Switch between English, Korean and Chinese. Use help, tooltips and presets based on VRAM and system RAM. |

## Quick Start (Portable ZIP)

Radeon support on Windows is experimental. The official v1.3.0 ZIP predates this feature. Follow the build instructions below to use ROCm and AMF. Hardware testing covers the RX 6800 XT (gfx1030). Other Radeon architectures still need testing.

Use Windows 11 x64 with Microsoft Edge WebView2 Runtime, a GPU compatible with NVIDIA CUDA or AMD ROCm, and a compatible graphics driver. Video export requires both the GPU and FFmpeg to support the matching encoder (NVIDIA NVENC or AMD AMF).

If `ffmpeg` and `ffprobe` are not on PATH yet, click **Install FFmpeg** in the top banner or Engine Settings after launching the app to download and verify them automatically. Automatic installation saves both tools to `<data_dir>/tools/ffmpeg/bin` in the app data folder. For manual setup, put both `ffmpeg.exe` and `ffprobe.exe` there or add their folder to `PATH`.

**Upgrading from v1.2.3 or earlier?** Close Hinomo and install v1.3.0 manually once. Extract it into a new folder and keep your existing data. Starting with v1.3.0, the portable app can install later signed releases from the update banner.

1. Download the ZIP and its `.sha256` file into the same folder. Run the following in PowerShell and continue only if it prints `True`.

```powershell
$zip = 'HinomoStudio-v1.3.0-windows-x64-portable.zip'
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
(Get-Content -LiteralPath "$zip.sha256" -Raw).TrimEnd() -ceq "$hash  $zip"
```

2. Extract the entire ZIP to a writable directory. Keep `engines/` beside `hinomo-desktop.exe`. For portable storage, create an empty file named `portable.txt` beside the executable before starting it.
3. Run `hinomo-desktop.exe`. If FFmpeg is missing, click **Install FFmpeg** in the banner. Then open Engine Settings, select an engine, review its terms and consent to installation. The installer uses `uv` from PATH or downloads and checks it automatically. Engine setup requires internet access and disk space.

### Data location

The application uses the first matching rule at startup. Changing the location does not move existing data.

| Priority | Condition | Location |
|---|---|---|
| 1 | Non-empty `HINOMO_DATA_DIR` | Specified path |
| 2 | Regular file `portable.txt` next to the executable | `data/` next to the executable |
| 3 | Windows default | `%LOCALAPPDATA%\HinomoStudio` |

This directory holds SQLite data, engine environments, working files and private sessions. For regular jobs, choose an output folder or the source directory. The app uses `<data_dir>/outputs` as a fallback when recovering a private session without a destination.

The app passes the absolute data directory to engine processes as `HINOMO_DATA_DIR`, but external Python libraries such as Hugging Face and Torch may use their own default cache directories.

### Inspecting and clearing intermediate files

After a regular job fails or is interrupted, select **Preview** on a saved stage in **Job Queue** or **Intermediate files**. Play the video or move the slider to inspect a specific point without resuming the job.

Playback is silent and limited to 1,024 pixels on the longer side. Pause to load the frame at the saved resolution. Preview leaves the intermediate file unchanged. To keep a copy, use **Open folder** and copy the file outside the workspace.

- **Delete file** permanently removes the confirmed intermediate file. The source, final outputs and job history remain. Resuming starts from the first missing stage.
- **Intermediate files** shows individual sizes and the total, with a bulk delete option for the listed files. Active jobs and private sessions are excluded.
- **Auto-delete on startup** defaults to **Keep indefinitely**. Choose 7 or 30 days to clear eligible files on subsequent launches based on their last modification time. This also applies to existing files.

### Job history and outputs

- In **Job Queue**, click **×** at the top right of a finished job to remove its history. **Don’t show this again** only skips prompts for individual jobs without intermediate files. Shift-click **×** to show the prompt again.
- The **trash** button next to Refresh clears completed, failed, interrupted and cancelled jobs after confirmation. Running and queued jobs stay in the queue. Clearing all history always requires confirmation.
- For both individual and bulk removal, the dialog shows the count and size of linked intermediate files, if any. It keeps them by default. **Also delete intermediate files** permanently deletes only files linked to the selected jobs. Files kept from previous history removals remain available in **Intermediate files**.
- Removing history disables resume and removes the corresponding entries from **Output Artifacts**. Source and output files stay on disk.
- Use **Open File** to open a completed video or subtitle in the default app, or **Open Folder** to see its location. Both actions are available in **Job Queue** and **Output Artifacts**.

## Architecture

The frontend submits jobs through asynchronous Tauri commands. The scheduler controls GPU access and supervises isolated engine processes. The media layer handles decoding and export.

```mermaid
flowchart LR
    UI["React + Astryx"] -->|"Async IPC"| Tauri["Tauri commands"]
    Tauri --> Scheduler
    subgraph Runtime["Rust runtime"]
        Scheduler["Scheduler"] --> Gate["GpuGate"]
        Scheduler --> Privacy["Privacy and recovery"]
        Scheduler --> Core["Core job rules"]
    end
    Gate -->|"IPC v1"| Engines["Isolated Python engine subprocesses"]
    Scheduler --> Media["Media pipeline"]
    Media --> FFmpeg["FFprobe / FFmpeg / NVENC / AMF"]
    Engines -->|"Progress and results"| Scheduler
    Scheduler -->|"Events"| Tauri
    Tauri --> UI
```

[Architecture guide](docs/ARCHITECTURE.md) · [Engine IPC](docs/IPC.md) · [Privacy](docs/adr/0008-privacy-keyring-and-ephemeral-previews.md)

## Project Directory Structure

Repository layout, with repeated engine files and test cases grouped by directory.

```text
Hinomo Studio/
|-- apps/
|   `-- desktop/
|       |-- src/
|       |   |-- components/
|       |   |-- lib/
|       |   |   `-- __tests__/
|       |   |-- pages/
|       |   |   |-- WorkbenchPage.tsx
|       |   |   `-- workbench/
|       |   |-- App.tsx
|       |   `-- main.tsx
|       |-- src-tauri/
|       |   |-- capabilities/
|       |   |-- src/
|       |   |   |-- lib.rs
|       |   |   |-- main.rs
|       |   |   `-- runtime/
|       |   |-- tests/
|       |   |-- build.rs
|       |   |-- Cargo.toml
|       |   `-- tauri.conf.json
|       |-- tests/
|       |-- astryx-themes.ts
|       |-- index.html
|       |-- package.json
|       |-- package-lock.json
|       |-- tsconfig.json
|       `-- vite.config.ts
|-- catalog/
|   `-- engines.toml
|-- contracts/
|   `-- ipc-v1.schema.json
|-- crates/
|   |-- core/
|   |   |-- Cargo.toml
|   |   `-- src/                 (domain, ipc, job, translation)
|   |-- media/
|   |   |-- Cargo.toml
|   |   |-- src/
|   |   `-- tests/
|   `-- runtime/
|       |-- Cargo.toml
|       |-- build.rs
|       |-- src/                 (catalog, installer, keyring, persistence,
|       |                         pipeline, portable, power, privacy, scheduler,
|       |                         supervisor, translate, updates)
|       `-- tests/
|-- docs/
|   |-- adr/
|   |-- assets/
|   |-- ARCHITECTURE.md
|   |-- IPC.md
|   |-- LINUX-CUDA-COMPAT.md
|   |-- M0-RISK-MATRIX.md
|   |-- M6-RELEASE-CHECKLIST.md
|   |-- RELEASE-NOTES-v1.0.0.md
|   |-- RELEASE-NOTES-v1.1.0.md
|   `-- RELEASE-NOTES-v1.3.0.md
|-- engines/
|   |-- mosaic-kukkiri-kiyo-ltx-v12/
|   |-- mosaic-kukkiri-kiyo-v4/
|   |-- sdk/
|   |   |-- cli_progress.py
|   |   |-- hinomo_ipc.py
|   |   |-- seedvr2_runner.py
|   |   |-- test_cli_progress.py
|   |   |-- test_watermark_detect.py
|   |   |-- upscale_output.py
|   |   |-- upscale_weights.json
|   |   `-- watermark_detect.py
|   |-- stt-kotoba-whisper/
|   |-- stt-whisperx/
|   |-- upscale-flashvsr-plus/
|   |-- upscale-seedvr2-3b/
|   |-- upscale-seedvr2-7b/
|   |-- upscale-tspan/
|   |-- watermark-diffueraser/
|   |-- watermark-lama/
|   `-- watermark-propainterx/
|-- scripts/
|   |-- check-runtime-notices.py
|   |-- package-portable-zip.ps1
|   |-- portable-files.txt
|   |-- sign-update.mjs
|   `-- update-keys.json
|-- tests/
|   `-- fixtures/
|       |-- lama_video_tool.py
|       `-- mock_engine.py
|-- .gitignore
|-- Cargo.lock
|-- Cargo.toml
|-- GLOSSARY.md
|-- LICENSE
|-- NOTICE
|-- README.md
|-- README.ko.md
`-- THIRD-PARTY-NOTICES.md
```

| Directory | Responsibility and boundary |
|---|---|
| `apps/desktop/` | React and Astryx views, translations, preferences and preset selection. The TypeScript bridge sends commands and subscribes to events. |
| `apps/desktop/src-tauri/` | Tauri entry point and asynchronous commands. AppRuntime resolves paths, initializes shared state and connects the frontend to the Rust crates. |
| `crates/core/` | Pure rules for jobs, time ranges, stage order, hardware tiers, IPC messages and translation fallback. Independent of Tauri, databases and GPU drivers. |
| `crates/media/` | FFprobe metadata, frame timing, FFV1 intermediates, NVENC or AMF encoding and audio stream copying. |
| `crates/runtime/` | Queues and GPU admission, subprocess supervision, isolated installs, SQLite persistence, keyring access, private sessions and power actions. |
| `engines/` | Each of the 11 adapters has an entrypoint.py and a pyproject.toml. LaMa also ships uv.lock. The installer builds a separate environment per engine. |
| `engines/sdk/` | Shared Python message handling, watermark detection, SeedVR2 execution and the weight checksum manifest. |
| `catalog/` | Engine IDs, minimum VRAM, licenses, entry points, package indexes and defaults. The runtime embeds the catalog. |
| `contracts/` | Versioned JSON schema for communication between Rust and engine subprocesses. |
| `docs/` | Architecture, IPC, platform notes, release checks and screenshots. |
| `docs/adr/` | Architecture decision records explain design choices and their trade-offs. |
| `scripts/` | Windows packaging, path and account checks, file allowlist and archive verification. |
| `tests/` | Shared synthetic fixtures and a mock engine. Crate-specific integration tests live beside their crates. |

## Supported Engines & Hardware Presets

The [catalog](catalog/engines.toml) covers 11 executable adapters, a user-provided NVIDIA RTX Video SDK (BYOB) and one planned engine. Engine Settings hides the planned entry by default.

| Task | Engine | Minimum VRAM (MiB) | Availability |
|---|---|---:|---|
| Watermark | LaMa | 4,096 | Adapter |
| Watermark | ProPainterX | 8,192 | Non-commercial adapter |
| Watermark | DiffuEraser | 12,288 | Adapter |
| Mosaic | kukkiri kiyo-v4 | 6,000 | Adapter |
| Mosaic | kukkiri kiyo-ltx-v1.2 (LTX-2.5) | 7,680 | Adapter |
| Mosaic | lada BasicVSR++ | 6,144 | Planned |
| Upscale | TSPAN | 4,096 | Adapter |
| Upscale | FlashVSR+ | 8,192 | Adapter |
| Upscale | SeedVR2 3B FP8 | 8,192 | Adapter |
| Upscale | SeedVR2 7B | 16,384 | Adapter |
| Upscale | NVIDIA RTX Video SDK (BYOB) | 4,096 | BYOB, Windows only |
| Speech | Kotoba-Whisper (faster-whisper) | 4,096 | Adapter |
| Speech | WhisperX | 6,144 | Adapter |

### Upscaling output resolution

Open **Pipeline → Upscaling → Output resolution** for TSPAN, FlashVSR+ or SeedVR2 (3B or 7B). For 1280×720 → 1920×1080 choose **1.5×**. The engine runs at 2×, then reduces the complete frame with Lanczos. **3×** uses a 4× pass the same way. Native 2× and 4× skip resampling. Plan for the memory cost of the AI pass.

**Custom resolution** accepts positive even dimensions up to 4× each input dimension. The engine picks the smallest model scale that covers both. Load a video to link width and height or turn off **Keep source aspect ratio** to stretch the frame. In a batch, scale factors apply per file and round to the nearest even pixel. A custom size is fixed across the batch.

### Radeon detection and VRAM checks on Windows

Install a compatible AMD graphics driver first. A system-wide ROCm SDK is optional. When you install a PyTorch engine in Engine Settings, Hinomo installs ROCm PyTorch and the required libraries in that engine's `.venv`. Connect to the internet for the first installation.

After installing or refreshing FFmpeg, the workbench checks the available codecs again. If you switch between CUDA and ROCm, install the engines for the current GPU before resuming unfinished stages. Completed stages can reuse valid checkpoints.

Speech adapters accept `auto`, `cuda`, `rocm` and `cpu`. The desktop app selects `rocm` on the ROCm backend. Kotoba-Whisper and WhisperX use CPU int8 by default for CTranslate2 speech recognition on Radeon. WhisperX uses the ROCm GPU for PyTorch alignment.

Hinomo prefers a discrete Radeon reported by `hipInfo`. When the system tool is missing or fails, it enumerates adapters with Windows DXGI. Recognized RX 6000, 7000 and 9000 models use architecture-specific ROCm packages. Unrecognized architectures use `device-all`. Windows and HIP can number GPUs differently, so the engine's own `hipInfo` can provide the launch index. An existing `HIP_VISIBLE_DEVICES` setting is preserved.

The table lists nominal VRAM capacity. When Windows and HIP both report free memory for the same discrete GPU, Hinomo uses the lower value. When a Radeon reports a total at or up to 256 MiB below a matching whole-GiB minimum, the free-memory check allows up to 1/16 of that capacity for system reservations, capped at 1 GiB. For a 16 GiB Radeon the usual SeedVR2 7B threshold is 15,360 MiB. Explicitly higher requests stay strict. If no free memory reading is available, GPU work waits for a valid reading within the preflight timeout.

**SeedVR2 7B automatic offloading** applies to real FP8 jobs and previews on NVIDIA or AMD cards in the 12 GiB class or larger, with batch size 1 and up to 3,686,400 model output pixels per frame before the final resize. For example, a 1.5× job on 1280 × 720 uses the 2× model at 2560 × 1440. Hinomo checks the actual input to the stage, including a resumed checkpoint. Unknown dimensions and larger outputs keep the usual threshold.

| Free VRAM below the usual threshold | Minimum blocks swapped to system RAM | Maximum VAE tile side |
| --- | ---: | ---: |
| 13,824 MiB or more | 24 | 512 px |
| 12,288–13,823 MiB | 32 | 512 px |
| 11,264–12,287 MiB | 32 | 256 px |

These are launch budgets. Actual peaks vary by GPU and driver. Below 11,264 MiB the stage waits for memory and reports the last reading if it times out. Hinomo keeps more conservative manual settings. On an out-of-memory error it retries the current stage with batch size 1, progressively swapping up to 32 blocks before shrinking the VAE tiles to 256 pixels. Moving weights between RAM and VRAM can slow processing. The saved plan, output scale and completed stages stay intact.

### Additional engine setup

- **Kiyo V4 and LTX v1.2** — CUDA keeps [upstream Kukkiri revision 8de1e03](https://github.com/treehog2/kukkiri/commit/8de1e03af4b005162c5c0f008a30e6b18962df8f). ROCm installs [Radeon fork revision ba1dfca](https://github.com/kjm0202/kukkiri/commit/ba1dfca1bdecede0164137481d6ae911d6c5d633) in a separate environment. If you have an older ROCm revision, reinstall the affected engine in Engine Settings. On gfx1030, LTX v1.2 checks rocBLAS INT8 before using torchops by default. It can switch to direct rocBLAS or FP32 as needed.
- **SeedVR2 3B and 7B** — One-click setup installs the pinned source (Apache-2.0) under `<data_dir>/sources/seedvr2/<commit>/` and verifies the SHA-256 of the weights before saving them to `<data_dir>/models/upscale-seedvr2-3b/` or `<data_dir>/models/upscale-seedvr2-7b/`.
- **SeedVR2 ROCm tuning** — On first inference a separate process compares native Conv3d with a mathematically equivalent Conv2d that folds time into channels. If both pass the synthetic check, Conv2d wins when its median latency is more than 10% lower. Windows gfx1030 skips the MIOpen candidate associated with GPU timeouts. Other ROCm devices retry once without that candidate if the 3D probe fails. If native inference hits a GPU error or the worker crashes during inference, a fresh worker retries the stage once in 2D from its original input. After a successful retry, subsequent jobs reuse 2D for the same GPU, runtime and compute dtype. Cancellation and input errors do not trigger this retry. To measure again, delete the relevant `<data_dir>/state/seedvr2-conv-*.json` file between jobs. Private mode does not save new results.
- **ProPainterX** — After you accept the non-commercial terms (S-Lab License 1.0), setup installs the pinned source under `<data_dir>/sources/propainterx/<commit>/` and verifies the SHA-256 of each of the three weight files before saving them to `<data_dir>/models/watermark-propainterx/`.
  With the managed installation, a single worker keeps RAFT, flow completion and ProPainter in memory for one video. It replaces inputs and outputs every 80 frames by default and exits on completion or cancellation. Custom source overrides keep a separate process per chunk for compatibility.
  On Windows ROCm gfx1030 devices, RAFT upsamples flow only at the final iteration and attention gathers only the neighbors and frames each window uses. The iteration count and reference range stay unchanged.
- **Installation paths** — For both engines, use the setup dialog or Engine Settings to change the suggested paths or link existing folders. The source overrides `HINOMO_SEEDVR2_DIR` and `HINOMO_PROPAINTERX_DIR` take precedence over saved UI paths.
- **DiffuEraser (experimental)** — If you used the older Diffusers 0.29 environment on CUDA or ROCm, reinstall DiffuEraser in Engine Settings. Supply a compatible Diffusers model folder with `model_index.json` and safetensors weights. Place it at `<data_dir>/models/watermark-diffueraser/` or select it in the GUI.
  We verified per-frame inpainting with [SD 1.5 Inpainting](https://huggingface.co/stable-diffusion-v1-5/stable-diffusion-inpainting), Transformers 5.27.1 and Diffusers 0.44.0. Preserve the directory structure, JSON configs, tokenizer files and all four `*.fp16.safetensors` files including the safety checker. The adapter selects the FP16 variant when the default weights are absent.
  Leave the model path empty for the default location. For SD 1.5, try 20 `Inference steps` on a short clip first. The adapter starts each frame with the same noise to reduce flicker. When the safety checker flags a result, it keeps the original pixels in the affected regions and warns once per job.
  The [official DiffuEraser](https://github.com/lixiaowen-xw/DiffuEraser) checkpoint folder containing only `brushnet` and `unet_main` lacks `model_index.json`. Video inpainting with those weights requires the upstream pipeline and additional models.
- **NVIDIA RTX Video SDK (BYOB, advanced option)** — Register your SDK only if you want to re-encode files with it. Real-time upscaling in players such as MPC-BE requires no SDK setup here.
- **Hinomo Studio updates** — In Engine Settings, check for releases manually or enable automatic checks. When no jobs, previews, installs or power actions are active, select **Update now** to verify the Ed25519 signature and the SHA-256 hashes of the ZIP and its files. The helper backs up managed files, replaces them and checks that the new app starts. If startup fails, it rolls back after confirming the new process has exited. Private mode disables automatic checks and in-app replacement. Manual check results stay in memory. Do not install a release that fails verification.
- **Upstream update alerts** — Engine Settings checks for new commits in kukkiri, SeedVR2, ProPainterX and FlashVSR+. Open the changelog link or keep the current verified version. Private mode blocks automatic checks and allows manual checks only.

### Reliability in v1.3.0

- The desktop runtime, scheduler and Workbench are split into smaller modules for job management, resource checks and editing controls.
- The scheduler checks process-tree termination before reusing the GPU or deleting temporary files. It checks each distinct work and output volume for at least 16 MiB for subtitles or 256 MiB for video.
- If an update stops midway, the installation marker travels with the folder. Keep the marker and backups intact. If the app cannot verify a safe recovery, it blocks jobs and displays recovery instructions.

### Hardware tiers and recommendations

The [hardware tier](crates/core/src/domain.rs) uses total VRAM in MiB. The five ranges are below 8,000, 8,000–11,999, 12,000–15,999, 16,000–23,999 and 24,000 or more. Actual execution also checks available VRAM.

The [preset matrix](apps/desktop/src/lib/hardwarePresets.ts) uses the same total VRAM, system RAM and quality criteria for every GPU, including gfx1030. When detection succeeds, use the first matching row.

| Condition | Fast | Balanced | Max quality |
|---|---|---|---|
| VRAM < 8,192 MiB or RAM < 16 GB | TSPAN 256 | TSPAN 256 | TSPAN 256 |
| VRAM < 12,288 MiB or RAM < 24 GB | TSPAN 512 | FlashVSR+ | SeedVR2 3B, batch 1 |
| VRAM < 15,360 MiB | FlashVSR+ | SeedVR2 3B | SeedVR2 3B + DiffuEraser |
| VRAM ≥ 20,480 MiB and RAM ≥ 30 GB | FlashVSR+ | SeedVR2 3B | SeedVR2 7B + DiffuEraser + LTX |
| Otherwise | FlashVSR+ | SeedVR2 3B | SeedVR2 3B + DiffuEraser + LTX |
| Detection failed | TSPAN 256 | TSPAN 512 | FlashVSR+ |

Each preset starts with kukkiri kiyo-v4 and LaMa. LTX replaces kiyo-v4 and DiffuEraser replaces LaMa where shown. Mosaic sensitivity is low, medium or high for Fast, Balanced or Max quality.

The TSPAN number is the tile size. FlashVSR+ defaults to 256 for Below8Gb and Gb8, 384 for Gb12, and 512 for Gb16 and above. The recommended SeedVR2 presets use 512. SeedVR2 presets use batch 5 except where the table specifies batch 1. The 3B and 7B presets swap 16 and 8 blocks respectively. These recommendations can differ from engine defaults.

## Build, Test & Packaging

Use Git, Rust/Cargo with the MSVC toolchain, Node.js and npm on Windows. Activate a Python 3.12 environment with `av`, `cv2` and `numpy`. Keep `apps/desktop/astryx-themes.ts` in LF format.

```powershell
Push-Location apps/desktop
npm.cmd ci
npm.cmd test
npm.cmd run build
npx.cmd astryx doctor --built dist
Pop-Location
$env:HINOMO_PYTHON = (Get-Command python).Source
python -B -m unittest discover -s engines/sdk -p "test_*.py" -v
python -B scripts/check-runtime-notices.py
$env:HINOMO_STRICT_TESTS = "1"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p hinomo-desktop --release --locked --features custom-protocol
```

Run the [packaging script](scripts/package-portable-zip.ps1) from the repository root. It uses the workspace version and writes to `dist/release/` by default. Use `-OutputDir` to change the destination. `-SkipFrontendBuild` reuses `apps/desktop/dist/` and still runs Astryx doctor. Only unsigned builds accept `-Version`.

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-portable-zip.ps1
```

The script remaps build paths, scans for local paths and account names, checks the executable and every file in the [managed list](scripts/portable-files.txt), extracts the archive and verifies SHA-256. Release maintainers can pass `-SigningKeyPath` to generate and verify `update-manifest.json` and `update-manifest.json.sig` alongside the ZIP and checksum. Keep the private key outside the repository and release directory.

## Verification Scope & Platform Support

The suite contains 53 Node tests, 46 Python SDK tests and 345 Windows Rust tests. In [GitHub Actions](.github/workflows/ci.yml), `verify-core` runs 318 Rust tests without a GPU. Three Python tests require additional PyTorch or ROCm resources. The optional `verify-portable-zip` job checks the release archive. Select CUDA or ROCm for [hardware verification](docs/GPU-VERIFICATION.md) to run 22 NVENC or 23 AMF tests followed by the corresponding LaMa end-to-end test.

The runtime notice check compares all 215 external Windows Rust crates with the license inventory. See the release notes for measured results and the limits of the verification.

[Release notes](docs/RELEASE-NOTES-v1.3.0.md) · [Verification checklist](docs/M6-RELEASE-CHECKLIST.md) · [Linux CUDA guide](docs/LINUX-CUDA-COMPAT.md)

## License & Third-Party Notices

The Hinomo core and its adapters use Apache-2.0. Optional engines run in separate Python environments and retain their own code and model terms. The NVIDIA RTX Video SDK is user-provided. The third-party notices cover the MPL-2.0 dependency, fonts and native Windows components.

[LICENSE](LICENSE) · [NOTICE](NOTICE) · [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)
