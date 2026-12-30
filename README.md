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
  <img alt="UI" src="https://img.shields.io/badge/UI-EN%20%7C%20KO%20%7C%20ZH-7654c4">
</p>

The portable ZIP includes both guides and the license files. Screenshots and source links are available in the GitHub repository.

## Apple Silicon preview

The arm64 preview for macOS 15 or later lists 12 engines. On an M4 Pro with 24 GiB of unified memory, we installed [nine engines](docs/MACOS-MODELS.md) in the app and exported video or Japanese subtitles using pre-verified weights. These were kukkiri kiyo-v4, Lada BasicVSR++, LaMa, ProPainterX, TSPAN, SeedVR2 3B, FlashVSR+ Turbo, Kotoba-Whisper v2.0 and WhisperX large-v3. One-second tests covered up to five frames with SeedVR2 and 20 with FlashVSR+. ProPainterX requires a separate non-commercial opt-in.

For subtitles, choose Kotoba-Whisper for Japanese or WhisperX large-v3 for multilingual speech. WhisperX accepts a language code or `auto`. [Subtitle settings](docs/MACOS.md#자막-생성-및-번역) support local and remote translation profiles, a term dictionary, translated SRT, bilingual `.dual.srt` and a selectable MP4 track. Private jobs require one-time approval for remote translation.

Three more engines are experimental. Review their [terms](THIRD-PARTY-NOTICES-macOS.md) before installing.

- **[SeedVR2 7B FP16](docs/MACOS-SEEDVR2.md)** is available on Macs with at least 32 GiB of unified memory. It uses about 17 GB of model files and upscales one frame at a time at 2×. The 32 GiB threshold is experimental. Inference with 7B weights remains unverified.
- **kukkiri kiyo-ltx-v1.2** requires at least 36 GiB of unified memory and about 16.5 GB for model files. It runs in a single pass. The 24 GiB Mac blocked installation before download. Inference on eligible hardware remains unverified.
- **[DiffuEraser](docs/MACOS-DIFFUERASER.md)** uses the official video models to fill manually marked areas using nearby frames. Four short synthetic clips passed MPS inference and separate VideoToolbox export checks. In-app installation and queue export remain unverified. Model files take about 11.2 GB. The included ProPainter step requires acceptance of personal, non-commercial use terms.

Video inference uses Apple MPS. MP4 export uses H.264 (default) or HEVC. The app shows each codec only after a successful VideoToolbox hardware encode test. Both codecs passed on the M4 Pro.

For a local, ad hoc signed build, install the Xcode command line tools, stable Rust, Node.js with npm and Homebrew FFmpeg. Run `python3 scripts/build-macos.py` from the repository root. Open `target/release/bundle/macos/Hinomo Studio.app`, install kiyo-v4 in Engine Settings and preview 1–5 seconds before exporting. The first run downloads about 320 MB of model files. The DMG in `target/release/bundle/dmg` is for local use and has no Apple notarization. See the [Mac guide and test results](docs/MACOS.md). The screenshots and full feature list below describe the Windows version.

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
| Media pipeline | Reorder stages, select a clip and compare a 1–5 second sample. Resume from lossless FFV1 checkpoints and export with NVENC and original audio passthrough. |
| Engine settings | One-click setup suggests default paths. Choose custom locations, link existing folders and check upstream update alerts. |
| Private mode | Keep source paths out of persistent history, require per-job approval for remote translation and recover valid sessions anonymously after a crash. |
| Power control | Optionally sleep or shut down after the queue finishes. The default 60-second countdown is cancellable. |
| Interface and presets | Switch between English, Korean and Chinese. Use help, tooltips and presets based on VRAM and system RAM. |

## Quick Start (Portable ZIP)

Use Windows 11 x64 with an NVIDIA CUDA GPU and driver and Microsoft Edge WebView2 Runtime. Video export requires NVENC support in both the GPU and FFmpeg, and GPU detection uses `nvidia-smi`. If `ffmpeg` and `ffprobe` are not on PATH yet, click **Install FFmpeg** in the top banner or Engine Settings after launching the app to download and verify them automatically. Automatic installation saves both tools to `<data_dir>/tools/ffmpeg/bin` in the app data folder. For manual setup, put both `ffmpeg.exe` and `ffprobe.exe` there or add their folder to `PATH`.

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
    Media --> FFmpeg["FFprobe / FFmpeg / NVENC"]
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
| `crates/media/` | FFprobe metadata, frame timing, FFV1 intermediates, NVENC encoding and audio stream copying. |
| `crates/runtime/` | Queues and GPU admission, subprocess supervision, isolated installs, SQLite persistence, keyring access, private sessions and power actions. |
| `engines/` | Each of the 11 adapters has an entrypoint.py and a pyproject.toml. LaMa also ships uv.lock. The installer builds a separate environment per engine. |
| `engines/sdk/` | Shared Python message handling, watermark detection, SeedVR2 execution and the weight checksum manifest. |
| `catalog/` | Engine IDs, minimum VRAM, licenses, entry points, package indexes and defaults. The runtime embeds the catalog. |
| `contracts/` | Versioned JSON schema for communication between Rust and engine subprocesses. |
| `docs/` | Architecture, IPC, platform notes, release checks and screenshots. |
| `docs/adr/` | Architecture decision records explain design choices and their trade-offs. |
| `scripts/` | Windows packaging, path and account checks, file allowlist and archive verification. |
| `tests/` | Shared synthetic fixtures and a mock engine. Crate-specific integration tests live beside their crates. |

## Windows Engines & Hardware Presets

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

### Additional engine setup

- **SeedVR2 3B and 7B** — One-click setup installs the pinned source (Apache-2.0) under `<data_dir>/sources/seedvr2/<commit>/` and verifies the SHA-256 of the weights before saving them to `<data_dir>/models/upscale-seedvr2-3b/` or `<data_dir>/models/upscale-seedvr2-7b/`.
- **ProPainterX** — After you accept the non-commercial terms (S-Lab License 1.0), setup installs the pinned source under `<data_dir>/sources/propainterx/<commit>/` and verifies the SHA-256 of each of the three weight files before saving them to `<data_dir>/models/watermark-propainterx/`.
- **Installation paths** — For both engines, use the setup dialog or Engine Settings to change the suggested paths or link existing folders. The source overrides `HINOMO_SEEDVR2_DIR` and `HINOMO_PROPAINTERX_DIR` take precedence over saved UI paths.
- **DiffuEraser (experimental)** — The Windows adapter processes individual frames. Supply a compatible Diffusers model folder with `model_index.json` and safetensors weights. Place it at `<data_dir>/models/watermark-diffueraser/` or select it in the GUI.
- **NVIDIA RTX Video SDK (BYOB, advanced option)** — Register your SDK only if you want to re-encode files with it. Real-time upscaling in players such as MPC-BE requires no SDK setup here.
- **Hinomo Studio updates** — In Engine Settings, check for releases manually or enable automatic checks. When no jobs, previews, installs or power actions are active, select **Update now** to verify the Ed25519 signature and the SHA-256 hashes of the ZIP and its files. The helper backs up managed files, replaces them and checks that the new app starts. If startup fails, it rolls back after confirming the new process has exited. Private mode disables automatic checks and in-app replacement. Manual check results stay in memory. Do not install a release that fails verification.
- **Upstream update alerts** — Engine Settings checks for new commits in kukkiri, SeedVR2, ProPainterX and FlashVSR+. Open the changelog link or keep the current verified version. Private mode blocks automatic checks and allows manual checks only.

### Reliability in v1.3.0

- The desktop runtime, scheduler and Workbench are split into smaller modules for job management, resource checks and editing controls.
- The scheduler checks process-tree termination before reusing the GPU or deleting temporary files. It checks each distinct work and output volume for at least 16 MiB for subtitles or 256 MiB for video.
- If an update stops midway, the installation marker travels with the folder. Keep the marker and backups intact. If the app cannot verify a safe recovery, it blocks jobs and displays recovery instructions.

### Hardware tiers and recommendations

The [hardware tier](crates/core/src/domain.rs) uses total VRAM in MiB. The five ranges are below 8,000, 8,000–11,999, 12,000–15,999, 16,000–23,999 and 24,000 or more. Actual execution also checks available VRAM.

The [preset matrix](apps/desktop/src/lib/hardwarePresets.ts) uses total VRAM and system RAM. When detection succeeds, use the first matching row.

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

The script remaps build paths, scans for local paths and account names, checks the 35-file allowlist, extracts the archive and verifies SHA-256. Release maintainers can pass `-SigningKeyPath` to generate and verify `update-manifest.json` and `update-manifest.json.sig` alongside the ZIP and checksum. Keep the private key outside the repository and release directory.

## Verification Scope & Platform Support

The automated suite covers the frontend (`npm test`), Python SDK (`test_*.py`) and Rust workspace. In [GitHub Actions](.github/workflows/ci.yml), `verify-core` checks Windows and `verify-macos` checks the arm64 build and packaging. Both defer hardware-dependent jobs. The optional `verify-portable-zip` job checks the release archive. The optional `verify-real-gpu` job runs 22 NVENC tests and one LaMa CUDA end-to-end test. [Mac hardware tests](docs/MACOS.md) exercise MPS and VideoToolbox on a physical device.

The runtime notice check compares 215 external Windows crates and [216 macOS crates](THIRD-PARTY-NOTICES-macOS.md) with their respective inventories.

[Release notes](docs/RELEASE-NOTES-v1.3.0.md) · [Verification checklist](docs/M6-RELEASE-CHECKLIST.md) · [Linux CUDA guide](docs/LINUX-CUDA-COMPAT.md)

## License & Third-Party Notices

The Hinomo core and its adapters use Apache-2.0. Optional engines run in separate Python environments and retain their own code and model terms. The NVIDIA RTX Video SDK is user-provided. The third-party notices cover the MPL-2.0 dependency, fonts and native Windows components.

[LICENSE](LICENSE) · [NOTICE](NOTICE) · [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)
