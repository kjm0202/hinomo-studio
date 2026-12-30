<p align="center">
  <img src="docs/assets/icon.svg" width="112" alt="Hinomo Studio">
</p>

<h1 align="center">Hinomo Studio</h1>

<p align="center">로컬 GPU로 영상을 복원하고 확대하며 자막을 만들 수 있습니다.</p>

<p align="center"><a href="README.md">English</a> · <a href="README.ko.md">한국어</a></p>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/Version-v1.3.0-2563eb">
  <img alt="License" src="https://img.shields.io/badge/License-Apache--2.0-16804b">
  <img alt="Platform" src="https://img.shields.io/badge/Platform-Windows%2011%20x64-0078d4">
  <img alt="GPU" src="https://img.shields.io/badge/GPU-NVIDIA%20CUDA-76b900">
  <img alt="AMD ROCm" src="https://img.shields.io/badge/GPU-AMD%20ROCm-b52126">
  <img alt="UI" src="https://img.shields.io/badge/UI-EN%20%7C%20KO%20%7C%20ZH-7654c4">
</p>

무설치 ZIP에는 영문·한국어 안내서와 라이선스 문서가 포함되어 있습니다. 스크린샷과 소스 코드 링크는 GitHub 저장소에서 확인하실 수 있습니다.

## 스크린샷

실제 프론트엔드에 모의 데스크톱 응답을 연결하고, RTX 5070 Ti에서 `watermark-lama`와 `upscale-tspan`(2x)으로 실제 처리한 640×360 → 1280×720 결과 프레임을 표시했습니다.

![작업대](docs/assets/screenshot-workbench.png)

**작업대** · 640×360 입력 영상의 워터마크 마스크와 미디어 정보, LaMa 워터마크 제거 및 TSPAN 2x 업스케일링 파이프라인 설정을 보여 줍니다.

![분할 비교](docs/assets/screenshot-split-compare.png)

**분할 비교** · 50% 위치를 기준으로 왼쪽에는 LaMa 워터마크 제거와 TSPAN 2x 업스케일링을 거친 1280×720 GPU 출력 결과를, 오른쪽에는 워터마크가 포함된 640×360 원본 프레임을 표시합니다.

![엔진 설정](docs/assets/screenshot-engines.png)

**엔진 설정** · FFmpeg 준비 상태와 엔진별 최소 VRAM, 원클릭 설치 또는 추가 준비 필요 여부, 라이선스 및 ProPainterX의 비상업용 사용 제한을 확인할 수 있습니다.

## 주요 기능

| 기능 | 사용 방법 |
|---|---|
| 모자이크 복원 | kukkiri 모델을 선택한 뒤 감도를 조절해 주세요. |
| 워터마크 제거 | 직접 마스크를 그리거나 ProPainterX의 자동 탐지 기능과 보호 영역을 활용할 수 있습니다. |
| 업스케일링 | 1.5배, 2배, 3배, 4배 중 선택하거나 출력 해상도를 직접 지정하고 타일 크기나 배치 설정을 조절할 수 있습니다. |
| 자막 생성·번역 | 음성을 자막으로 변환하고 자막 트랙을 번역할 수 있습니다. 용어 사전도 적용할 수 있으며, 원격 번역에 실패한 구간은 설정해 둔 로컬 프로필로 다시 시도할 수 있습니다. |
| 영상 처리 | 처리 단계의 순서와 구간을 정하고 1–5초 샘플을 비교해 보세요. 무손실 FFV1 체크포인트에서 작업을 재개할 수 있습니다. 영상은 NVENC 또는 AMF로 인코딩하고 원본 오디오는 그대로 복사합니다. |
| 엔진 설정 | 원클릭 설치 시 기본 경로를 추천합니다. 설치 위치를 바꾸거나 기존 폴더를 연결하고 업스트림 업데이트 알림을 확인할 수 있습니다. |
| 프라이빗 모드 | 작업 이력에 원본 경로를 저장하지 않으며, 원격 번역은 작업마다 승인을 받습니다. 비정상 종료 후에도 유효한 세션을 익명으로 복구할 수 있습니다. |
| 완료 후 전원 제어 | 대기열의 모든 작업이 끝나면 절전 모드로 전환하거나 시스템을 종료하도록 예약할 수 있습니다. 카운트다운은 기본 60초이며 그동안 예약을 취소할 수 있습니다. |
| UI와 프리셋 | 영어·한국어·중국어로 화면 언어를 바꿀 수 있습니다. 도움말과 툴팁을 참고하고 VRAM과 시스템 RAM에 맞는 프리셋을 선택해 주세요. |

## 무설치 ZIP 실행

Windows에서 Radeon 지원은 실험 단계입니다. 공식 v1.3.0 ZIP에는 이 기능이 없으므로 ROCm과 AMF를 사용하려면 아래 빌드 절차를 따라 주세요. RX 6800 XT(gfx1030)에서 검증했으며 다른 Radeon 아키텍처는 추가 확인이 필요합니다.

Windows 11 x64, Microsoft Edge WebView2 Runtime, NVIDIA CUDA 또는 AMD ROCm을 지원하는 GPU와 호환 그래픽 드라이버가 필요합니다. 영상을 출력하려면 GPU와 FFmpeg 모두 해당 인코더(NVIDIA NVENC 또는 AMD AMF)를 지원해야 합니다.

PATH에 `ffmpeg`와 `ffprobe`가 없어도 앱 실행 후 상단 안내 배너나 엔진 설정에서 **FFmpeg 자동 설치** 버튼으로 내려받아 체크섬을 검증한 뒤 바로 사용할 수 있습니다. 자동 설치 시 두 파일은 앱 데이터 폴더의 `<data_dir>/tools/ffmpeg/bin`에 저장됩니다. 수동으로 준비할 때는 `ffmpeg.exe`와 `ffprobe.exe`를 모두 해당 위치에 넣거나 두 파일이 있는 폴더를 `PATH`에 추가해 주세요.

**v1.2.3 이하에서 업그레이드하는 경우** 앱을 종료하고 처음 한 번은 v1.3.0을 수동으로 설치하세요. 새 폴더에 압축을 풀고 기존 데이터는 보존하세요. v1.3.0부터는 이후 서명된 버전을 업데이트 배너에서 설치할 수 있습니다.

1. ZIP과 `.sha256` 파일을 같은 폴더에 내려받아 주세요. 해당 폴더에서 다음 명령을 실행하고 결과가 `True`인지 확인해 주세요.

```powershell
$zip = 'HinomoStudio-v1.3.0-windows-x64-portable.zip'
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
(Get-Content -LiteralPath "$zip.sha256" -Raw).TrimEnd() -ceq "$hash  $zip"
```

2. 쓰기 가능한 폴더에 ZIP 전체를 풀고 `engines/` 폴더를 `hinomo-desktop.exe` 옆에 두세요. 휴대용 모드를 사용하려면 앱을 실행하기 전에 같은 폴더에 `portable.txt`라는 빈 일반 파일을 만들어 주세요.
3. `hinomo-desktop.exe`를 실행한 뒤 FFmpeg가 없으면 상단 배너에서 **FFmpeg 자동 설치**를 눌러 주세요. 이어서 엔진 설정에서 필요한 엔진의 이용 조건을 확인하고 설치에 동의해 주세요. 설치 프로그램은 PATH에 있는 `uv`를 사용하며, 없으면 자동으로 내려받고 체크섬을 확인합니다. 설치에는 인터넷 연결과 충분한 여유 공간이 필요합니다.

### 데이터 저장 위치

앱을 실행하면 아래 표에서 위쪽부터 첫 번째로 일치하는 조건에 따라 저장 위치가 정해집니다. 저장 위치를 바꿔도 기존 데이터는 자동으로 옮겨지지 않습니다.

| 순위 | 조건 | 위치 |
|---|---|---|
| 1 | 비어 있지 않은 `HINOMO_DATA_DIR` | 지정 경로 |
| 2 | 실행 파일 옆에 `portable.txt` 일반 파일 존재 | 실행 파일 옆 `data/` |
| 3 | Windows 기본값 | `%LOCALAPPDATA%\HinomoStudio` |

선택한 폴더에는 SQLite 데이터, 엔진 환경, 작업 파일과 프라이빗 세션이 저장됩니다. 일반 작업에서는 출력 폴더나 원본 파일이 있는 위치를 지정할 수 있습니다. 프라이빗 세션을 복구할 때 출력 위치가 없으면 `<data_dir>/outputs`를 기본 대체 경로로 사용합니다.

앱은 `HINOMO_DATA_DIR`를 통해 엔진 프로세스에 데이터 디렉토리의 절대 경로를 전달합니다. Hugging Face와 Torch 같은 외부 Python 라이브러리는 자체 기본 캐시 디렉토리를 별도로 사용할 수 있습니다.

### 중간 파일 확인과 정리

일반 모드에서 작업이 실패하거나 중단되면 완료한 단계의 영상이 남을 수 있습니다. **작업 대기열** 또는 **중간 파일**에서 해당 단계의 **미리보기**를 누르세요. 작업을 재개하지 않고 영상을 재생하거나 슬라이더로 원하는 위치로 이동할 수 있습니다.

재생 중에는 긴 변이 최대 1,024픽셀인 무음 영상을 표시합니다. 일시정지하면 중간 파일에서 해당 프레임을 원래 해상도로 불러옵니다. 미리보기는 중간 파일을 변경하지 않습니다. 영상을 따로 보관하려면 **폴더 열기**로 파일을 찾아 작업 폴더 밖으로 복사하세요.

- **파일 삭제**는 확인창에 표시된 중간 파일을 영구 삭제합니다. 원본, 최종 결과물과 작업 이력은 유지됩니다. 재개하면 첫 번째로 누락된 단계부터 다시 처리합니다.
- **중간 파일** 탭에서는 파일별 용량과 합계를 확인하고 목록에 있는 파일을 한꺼번에 삭제할 수 있습니다. 실행 중인 작업과 비공개 세션은 제외됩니다.
- **앱 시작 시 자동 정리**의 기본값은 **무기한 보관**입니다. 7일 또는 30일을 선택하면 다음 실행부터 마지막 수정 시각이 기준을 넘은 파일을 정리합니다. 기존 중간 파일도 포함됩니다.

### 작업 이력과 결과물

- **작업 대기열**에서 종료된 작업의 오른쪽 위 **×**를 누르면 해당 이력을 삭제할 수 있습니다. **다시 표시하지 않음**은 중간 파일이 없는 개별 작업에만 적용됩니다. 확인창을 다시 보려면 Shift 키를 누른 채 **×**를 클릭하세요.
- 새로고침 왼쪽의 **휴지통**을 누르면 완료·실패·중단·취소된 작업의 이력을 한꺼번에 삭제할 수 있습니다. 전체 삭제는 매번 확인하며 실행 중인 작업과 대기 중인 작업은 유지됩니다.
- 중간 파일이 있으면 개별·전체 삭제 모두 해당 파일의 개수와 용량을 표시합니다. 기본값은 **이력만 삭제**입니다. **중간 파일도 함께 삭제**를 체크하면 이번에 지우는 이력에 연결된 중간 파일만 영구 삭제합니다. 이전에 이력만 지우고 남긴 파일은 **중간 파일** 탭에서 관리할 수 있습니다.
- 이력을 삭제하면 작업을 재개할 수 없고 결과물 목록에서도 해당 항목이 사라집니다. 원본과 최종 결과물은 항상 디스크에 남습니다.
- **작업 대기열**과 **출력 파일** 탭에서 **파일 열기**를 누르면 완료된 영상이나 자막을 기본 앱으로 엽니다. **폴더 열기**를 누르면 저장 위치를 확인할 수 있습니다.

## 아키텍처

프론트엔드는 Tauri의 비동기 명령으로 작업을 제출합니다. 스케줄러는 GPU 사용을 조절하고 격리된 엔진 프로세스를 감독합니다. 미디어 계층에서는 디코딩과 출력을 처리합니다.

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

[아키텍처 기록](docs/ARCHITECTURE.md) · [엔진 통신 규약](docs/IPC.md) · [프라이버시](docs/adr/0008-privacy-keyring-and-ephemeral-previews.md)

## 디렉토리 구조

아래 구조도에서는 반복되는 엔진 파일과 테스트를 디렉토리 단위로 묶어 표시했습니다.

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

| 디렉토리 | 역할과 설계 경계 |
|---|---|
| `apps/desktop/` | React·Astryx 화면, 번역, 환경설정과 프리셋 선택을 담당합니다. TypeScript 브리지가 명령을 보내고 이벤트를 구독합니다. |
| `apps/desktop/src-tauri/` | Tauri 진입점과 비동기 명령을 제공합니다. AppRuntime이 경로를 결정하고 공유 상태를 초기화해 프론트엔드와 Rust 크레이트를 연결합니다. |
| `crates/core/` | 작업, 시간 구간, 단계 순서, 하드웨어 등급, IPC 메시지와 번역 대체 규칙을 정의합니다. Tauri, DB, GPU 드라이버에 의존하지 않습니다. |
| `crates/media/` | FFprobe 메타데이터, 프레임 시간, FFV1 중간 파일, NVENC·AMF 인코딩과 오디오 스트림 복사를 담당합니다. |
| `crates/runtime/` | 대기열과 GPU 사용 제어, 자식 프로세스 감독, 격리 설치, SQLite 저장, 키링, 프라이빗 세션과 전원 제어를 담당합니다. |
| `engines/` | 어댑터 11개에는 각각 entrypoint.py와 pyproject.toml이 있습니다. LaMa에는 uv.lock도 있습니다. 설치 프로그램은 엔진별로 독립된 환경을 만듭니다. |
| `engines/sdk/` | Python 공용 메시지 처리, 워터마크 탐지, SeedVR2 실행기와 가중치 체크섬 목록을 제공합니다. |
| `catalog/` | 엔진 ID, 최소 VRAM, 라이선스, 진입점, 패키지 인덱스와 기본값을 정의합니다. 카탈로그는 런타임에 내장됩니다. |
| `contracts/` | Rust와 엔진 자식 프로세스가 주고받는 메시지의 버전별 JSON 스키마를 제공합니다. |
| `docs/` | 아키텍처, IPC, 플랫폼 안내, 릴리스 검사와 스크린샷을 모아 두었습니다. |
| `docs/adr/` | 주요 설계 결정과 선택 근거를 기록합니다. |
| `scripts/` | Windows 패키징, 경로·계정명 검사, 파일 허용 목록 및 압축 해제 검증을 담당합니다. |
| `tests/` | 공용 합성 시험 자료와 모의 엔진이 있습니다. 크레이트별 통합 테스트는 각 크레이트의 tests 폴더에 있습니다. |

## 지원 엔진 및 하드웨어 프리셋

[카탈로그](catalog/engines.toml)에는 실행 어댑터 11개, 사용자가 직접 준비하는 NVIDIA RTX Video SDK(BYOB), 계획 항목 1개가 포함되어 있습니다. 엔진 설정에서는 기본적으로 계획 항목을 숨깁니다.

| 작업 | 엔진 | 최소 VRAM(MiB) | 제공 방식 |
|---|---|---:|---|
| 워터마크 | LaMa | 4,096 | 어댑터 |
| 워터마크 | ProPainterX | 8,192 | 비상업용 어댑터 |
| 워터마크 | DiffuEraser | 12,288 | 어댑터 |
| 모자이크 | kukkiri kiyo-v4 | 6,000 | 어댑터 |
| 모자이크 | kukkiri kiyo-ltx-v1.2 (LTX-2.5) | 7,680 | 어댑터 |
| 모자이크 | lada BasicVSR++ | 6,144 | 계획 항목 |
| 업스케일링 | TSPAN | 4,096 | 어댑터 |
| 업스케일링 | FlashVSR+ | 8,192 | 어댑터 |
| 업스케일링 | SeedVR2 3B FP8 | 8,192 | 어댑터 |
| 업스케일링 | SeedVR2 7B | 16,384 | 어댑터 |
| 업스케일링 | NVIDIA RTX Video SDK (BYOB) | 4,096 | BYOB, Windows 전용 |
| 음성 인식 | Kotoba-Whisper (faster-whisper) | 4,096 | 어댑터 |
| 음성 인식 | WhisperX | 6,144 | 어댑터 |

### 업스케일링 출력 해상도

TSPAN, FlashVSR+, SeedVR2 3B·7B에서 **처리 단계 → 해상도 향상 → 출력 해상도**를 열어 주세요. 1280×720 영상을 1920×1080으로 만들려면 **1.5배 확대**를 선택하세요. AI로 2배 확대한 프레임 전체를 Lanczos로 줄입니다. **3배 확대**는 같은 방식으로 4배 모델을 사용합니다. 2배와 4배는 추가 축소 없이 저장합니다. 필요한 메모리는 AI가 처리하는 배율을 기준으로 잡아 주세요.

**해상도 직접 지정**에서는 가로와 세로를 각각 원본의 4배 이내에서 양의 짝수로 입력하세요. 두 변을 모두 충족하는 가장 작은 AI 배율을 사용합니다. 영상을 불러오면 가로와 세로가 연동됩니다. **원본 화면 비율 유지**를 끄면 입력한 비율에 맞춰 영상이 늘어나거나 눌립니다. 일괄 처리 시 배율은 파일마다 계산해 가장 가까운 짝수 픽셀로 반올림하고, 직접 지정한 해상도는 모든 파일에 동일하게 적용합니다.

### Windows에서 Radeon 감지와 VRAM 검사

Radeon을 사용한다면 그래픽 드라이버를 먼저 설치하세요. 시스템에 ROCm SDK를 따로 설치할 필요는 없습니다. 앱의 엔진 설정에서 PyTorch 기반 엔진을 설치하면 해당 엔진의 `.venv`에 ROCm용 PyTorch와 필요한 라이브러리가 함께 설치됩니다. 처음 설치할 때는 인터넷 연결이 필요합니다.

FFmpeg를 설치하거나 다시 찾으면 작업대에서 사용 가능한 코덱을 다시 확인합니다. CUDA와 ROCm 사이를 전환했다면 남은 단계에 필요한 엔진을 현재 GPU에 맞게 설치한 후 작업을 재개하세요. 완료된 단계의 체크포인트가 유효하면 그대로 재사용합니다.

음성 인식 어댑터는 `auto`, `cuda`, `rocm`, `cpu`를 받습니다. 데스크톱 앱은 ROCm 환경에서 `rocm`을 선택합니다. Radeon에서 Kotoba-Whisper와 WhisperX는 기본적으로 CTranslate2 음성 인식을 CPU int8로 처리합니다. WhisperX의 PyTorch 시간 정렬은 ROCm GPU를 사용합니다.

Hinomo는 `hipInfo`에서 외장 Radeon을 우선 선택합니다. 시스템에서 이 도구를 찾거나 실행할 수 없으면 Windows DXGI로 카드를 감지합니다. 모델명이 확인된 RX 6000·7000·9000 제품에는 해당 아키텍처의 ROCm 패키지를 설치하고, 아키텍처가 불확실하면 `device-all`을 사용합니다. Windows와 HIP의 GPU 번호는 다를 수 있어 설치된 엔진의 `hipInfo`로 실행 장치를 확인합니다. 이미 설정된 `HIP_VISIBLE_DEVICES`는 유지합니다.

표의 최소 VRAM은 카드 용량 기준입니다. 여유 VRAM을 확인할 수 없으면 메모리 검사를 통과할 때까지 GPU 작업을 시작하지 않습니다. 외장 GPU의 Windows 메모리 사용량도 확인할 수 있으면 HIP와 Windows가 보고한 여유 공간 중 작은 값을 사용합니다. Radeon의 보고된 총량이 해당 정수 GiB 기준과 같거나 최대 256MiB 작으면, 실행 전 여유 공간 검사에서 시스템 예약분으로 최대 1/16(상한 1GiB)을 허용합니다. 16GiB급 Radeon에서 SeedVR2 7B의 기본 기준은 15,360MiB입니다. 별도로 더 높은 최소치를 지정하면 해당 값을 그대로 적용합니다.

**SeedVR2 7B 자동 오프로딩**은 12GiB급 이상 NVIDIA 또는 AMD GPU에서 FP8, 배치 1로 실제 추론하거나 미리 볼 때 적용합니다. 최종 크기 조정 전 모델 출력이 프레임당 3,686,400픽셀 이하여야 합니다. 예를 들어 1280 × 720 영상을 1.5배로 확대할 때는 2배 모델이 처리하는 2560 × 1440을 기준으로 계산합니다. 작업을 재개할 때도 해당 단계에 실제로 입력되는 체크포인트를 검사합니다. 크기를 확인할 수 없거나 출력이 더 크면 기본 기준을 유지합니다.

| 기본 기준 미만일 때의 여유 VRAM | 시스템 RAM으로 옮길 최소 블록 수 | VAE 타일 한 변의 최댓값 |
| --- | ---: | ---: |
| 13,824MiB 이상 | 24 | 512픽셀 |
| 12,288~13,823MiB | 32 | 512픽셀 |
| 11,264~12,287MiB | 32 | 256픽셀 |

위 수치는 시작을 허용하는 기준이며 실제 최대 사용량은 GPU와 드라이버에 따라 달라집니다. 11,264MiB 미만이면 메모리가 확보되기를 기다린 뒤 시간 내에 확보되지 않으면 마지막 측정값을 표시합니다. 사용자가 더 많은 블록을 옮기거나 더 작은 타일을 선택했다면 그 설정을 유지합니다. 추론 중 메모리가 부족하면 배치를 1로 줄이고 최대 32블록까지 순차적으로 옮긴 뒤, 필요하면 VAE 타일을 256픽셀로 줄여 해당 단계를 다시 시도합니다. RAM과 VRAM 사이의 데이터 전송으로 처리 시간이 늘어날 수 있습니다. 저장된 작업 설정과 출력 배율, 이미 완료한 단계는 유지됩니다.

### 엔진별 추가 준비

- **Kiyo V4·LTX v1.2** — CUDA에서는 [기존 Kukkiri 버전 8de1e03](https://github.com/treehog2/kukkiri/commit/8de1e03af4b005162c5c0f008a30e6b18962df8f)을 유지합니다. ROCm에서는 [Radeon용 포크 ba1dfca](https://github.com/kjm0202/kukkiri/commit/ba1dfca1bdecede0164137481d6ae911d6c5d633)를 별도 환경에 설치합니다. 이전 ROCm 버전이 설치돼 있으면 엔진 설정에서 해당 엔진을 다시 설치하세요. gfx1030에서 LTX v1.2는 rocBLAS INT8을 검사한 뒤 기본적으로 torchops를 사용하며, 지원 조건에 따라 직접 rocBLAS 또는 FP32로 전환합니다.
- **SeedVR2 3B·7B** — 원클릭 설치 시 고정 커밋의 소스(Apache-2.0)를 `<data_dir>/sources/seedvr2/<commit>/`에 설치하고 SHA-256을 검증한 가중치를 `<data_dir>/models/upscale-seedvr2-3b/` 또는 `<data_dir>/models/upscale-seedvr2-7b/`에 저장합니다.
- **SeedVR2 ROCm 자동 설정** — 첫 추론에서 별도 프로세스가 작은 합성 입력으로 3D 합성곱과 시간축을 채널로 묶은 2D 합성곱을 비교합니다. 결과가 유효한 방식 중 2D의 실행 시간 중앙값이 3D보다 10% 넘게 짧으면 2D를 선택합니다. Windows gfx1030에서는 GPU 시간 초과가 관찰된 MIOpen 후보를 미리 제외합니다. 다른 ROCm 기기에서는 3D 측정 실패 시 이 후보를 끄고 한 번 더 측정합니다. 실제 영상의 3D 추론 중 GPU 오류가 발생하거나 엔진이 비정상 종료하면 새 프로세스에서 해당 단계를 처음부터 2D로 한 번 재시도합니다. 성공하면 다음 작업에서도 같은 GPU·런타임·연산 정밀도에 2D를 사용합니다. 취소나 입력 오류는 전환 대상에서 제외합니다. 재측정하려면 작업 종료 후 `<data_dir>/state/seedvr2-conv-*.json`에서 해당 설정 파일을 삭제하세요. 프라이빗 모드에서는 새 측정 결과를 저장하지 않습니다.
- **ProPainterX** — 비상업용 조건(S-Lab License 1.0)에 동의하면 고정 커밋의 소스를 `<data_dir>/sources/propainterx/<commit>/`에 설치하고 가중치 3종의 SHA-256을 검증해 `<data_dir>/models/watermark-propainterx/`에 저장합니다.
  기본 설치에서는 영상 한 편을 처리하는 동안 RAFT, 흐름 보정, ProPainter 모델을 메모리에 유지합니다. 기본 80프레임 단위로 입력과 결과를 교체하고 작업이 끝나거나 취소되면 프로세스를 종료합니다. 직접 지정한 외부 소스는 호환성을 위해 구간마다 별도 실행합니다.
  Windows ROCm의 gfx1030에서는 RAFT의 마지막 반복에서만 흐름을 원래 해상도로 확대하고, 어텐션은 각 영역에서 실제로 참조하는 이웃과 프레임만 모읍니다. 반복 횟수와 참조 범위는 그대로 유지합니다.
- **설치 위치** — 두 엔진 모두 설치 창이나 엔진 설정에서 기본 추천 경로를 변경하거나 기존 폴더를 연결할 수 있습니다. 소스 경로는 각각 `HINOMO_SEEDVR2_DIR`과 `HINOMO_PROPAINTERX_DIR` 환경변수가 UI에 저장한 경로보다 우선합니다.
- **DiffuEraser (실험적)** — CUDA와 ROCm 모두 이전 Diffusers 0.29 환경을 사용 중이라면 엔진 설정에서 DiffuEraser를 다시 설치하세요. 호환 Diffusers 모델을 직접 준비해 주세요. `model_index.json`과 safetensors 가중치를 포함한 폴더를 `<data_dir>/models/watermark-diffueraser/`에 두거나 GUI에서 모델 폴더를 선택합니다.
  [SD 1.5 Inpainting](https://huggingface.co/stable-diffusion-v1-5/stable-diffusion-inpainting)으로 Transformers 5.27.1과 Diffusers 0.44.0에서 프레임별 복원을 확인했습니다. 모델 폴더 구조를 유지하고 JSON 설정, 토크나이저 파일, 안전성 검사기를 포함한 `*.fp16.safetensors` 파일 4개를 준비하세요. 기본 가중치가 없으면 어댑터가 FP16 파일을 자동 선택합니다.
  기본 위치에 설치했다면 모델 경로를 비워 두세요. SD 1.5는 `Inference steps`를 20으로 설정해 짧은 구간부터 확인해 보세요. 프레임마다 같은 초기 노이즈를 사용해 깜빡임을 줄입니다. 안전성 검사기가 출력을 차단하면 해당 영역은 원본으로 유지하고 작업당 한 번 경고합니다.
  [공식 DiffuEraser](https://github.com/lixiaowen-xw/DiffuEraser)의 `brushnet`과 `unet_main`만 있는 폴더에는 `model_index.json`이 없습니다. 이 가중치로 영상 전체를 복원하려면 공식 파이프라인과 추가 모델이 필요합니다.
- **NVIDIA RTX Video SDK (BYOB, 고급 옵션)** — MPC-BE 등에서 실시간 업스케일링으로 재생할 때는 필요 없습니다. 파일을 재인코딩할 때만 선택적으로 등록해 주세요.
- **Hinomo Studio 업데이트** — 엔진 설정에서 직접 새 버전을 확인하거나 자동 확인을 켜세요. 작업·미리보기·설치가 끝나고 전원 예약이 없을 때 **지금 업데이트**를 누르면 앱이 Ed25519 서명과 ZIP·개별 파일의 SHA-256을 검증합니다. 도우미가 관리 파일을 백업하고 교체한 뒤 새 앱의 정상 기동을 확인합니다. 기동에 실패하면 새 프로세스의 종료를 확인한 뒤 자동으로 이전 버전을 복원합니다. 프라이빗 모드에서는 자동 조회와 앱 내 교체를 차단하고 수동 조회 결과를 메모리에만 보관합니다. 검증에 실패한 버전은 설치하지 마세요.
- **업스트림 업데이트 알림** — 엔진 설정에서 kukkiri, SeedVR2, ProPainterX, FlashVSR+의 새 커밋을 확인하고 변경 내역 링크를 열거나 현재 검증 버전을 유지할 수 있습니다. 프라이빗 모드에서는 자동 조회를 차단하고 수동 조회만 허용합니다.

### v1.3.0 안정성 개선

- 데스크톱 런타임, 스케줄러, 작업대를 작업 관리·자원 검사·편집 기능별 모듈로 분리했습니다.
- 하위 프로세스까지 종료됐는지 확인한 뒤 GPU를 다시 사용하고 임시 파일을 정리합니다. 작업·출력 폴더가 있는 각 볼륨에서 자막은 16 MiB, 영상은 256 MiB 이상의 여유 공간을 확인합니다.
- 업데이트가 중단되면 설치 폴더를 옮겨도 미완료 마커가 함께 이동합니다. 마커와 백업을 보존하세요. 안전한 복구를 확인할 수 없으면 작업을 차단하고 복구 절차를 안내합니다.

### 하드웨어 등급과 추천 설정

[하드웨어 등급](crates/core/src/domain.rs)은 총 VRAM(MiB)에 따라 8,000 미만, 8,000–11,999, 12,000–15,999, 16,000–23,999, 24,000 이상의 다섯 구간으로 나뉩니다. 실행할 때는 사용 가능한 VRAM도 확인합니다.

[프리셋 표](apps/desktop/src/lib/hardwarePresets.ts)는 gfx1030을 포함한 모든 GPU에 총 VRAM, 시스템 RAM, 품질 목표를 동일하게 적용합니다. 하드웨어 감지에 성공하면 위에서부터 처음으로 조건이 맞는 행을 적용합니다.

| 조건 | 빠름 | 균형 | 최고 품질 |
|---|---|---|---|
| VRAM 8,192 MiB 미만 또는 RAM 16 GB 미만 | TSPAN 256 | TSPAN 256 | TSPAN 256 |
| VRAM 12,288 MiB 미만 또는 RAM 24 GB 미만 | TSPAN 512 | FlashVSR+ | SeedVR2 3B, 배치 1 |
| VRAM 15,360 MiB 미만 | FlashVSR+ | SeedVR2 3B | SeedVR2 3B + DiffuEraser |
| VRAM 20,480 MiB 이상 및 RAM 30 GB 이상 | FlashVSR+ | SeedVR2 3B | SeedVR2 7B + DiffuEraser + LTX |
| 나머지 | FlashVSR+ | SeedVR2 3B | SeedVR2 3B + DiffuEraser + LTX |
| 감지 실패 | TSPAN 256 | TSPAN 512 | FlashVSR+ |

모든 프리셋의 기본 조합은 kukkiri kiyo-v4와 LaMa입니다. 표에서 LTX는 kiyo-v4를, DiffuEraser는 LaMa를 대체합니다. 모자이크 감도는 빠름·균형·최고 품질 순서로 낮음·중간·높음에 해당합니다.

TSPAN 옆의 숫자는 타일 크기를 뜻합니다. FlashVSR+의 기본 타일 크기는 Below8Gb·Gb8에서 256, Gb12에서 384, Gb16 이상에서 512입니다. SeedVR2 추천 프리셋은 타일 크기 512를 사용합니다. SeedVR2의 추천 배치 크기는 표에 표시된 배치 1을 제외하면 5입니다. 교체하는 블록 수는 3B에서 16개, 7B에서 8개입니다. 추천값은 엔진 기본값과 다를 수 있습니다.

## 빌드·검증·패키징

Windows에서 Git, Rust/Cargo MSVC 도구 체인, Node.js와 npm을 준비해 주세요. 테스트를 실행하기 전에 Python 3.12 환경에 av, cv2, numpy를 설치하고 해당 환경을 활성화해 주세요. `apps/desktop/astryx-themes.ts`는 LF 줄바꿈을 유지해 주세요.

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

저장소 루트에서 [패키징 스크립트](scripts/package-portable-zip.ps1)를 실행하세요. 기본값은 워크스페이스 버전과 `dist/release/`입니다. `-OutputDir`로 출력 폴더를 바꿀 수 있습니다. `-SkipFrontendBuild`는 기존 `apps/desktop/dist/`를 재사용하고 Astryx doctor 검사를 실행합니다. `-Version`은 서명하지 않는 빌드에만 사용할 수 있습니다.

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-portable-zip.ps1
```

스크립트는 빌드 경로를 치환하고 실행 파일과 압축 해제본에서 로컬 계정명과 절대 경로를 검사합니다. ZIP에 실행 파일과 [관리 목록](scripts/portable-files.txt)의 파일이 정확히 들어 있는지 확인하고 SHA-256을 검증합니다. 배포 담당자가 `-SigningKeyPath`를 지정하면 ZIP과 체크섬 옆에 `update-manifest.json`과 `update-manifest.json.sig`를 생성하고 서명을 검증합니다. 개인키는 저장소와 배포 폴더 밖에 보관하세요.

## 검증 범위 및 플랫폼 지원

자동화 검사는 Node 53건, Python SDK 46건, Windows Rust 345건을 대상으로 합니다. [GitHub Actions](.github/workflows/ci.yml)의 `verify-core`는 GPU 없이 Rust 318건을 실행합니다. Python 테스트 중 3건은 PyTorch 또는 ROCm 환경이 추가로 필요합니다. 선택 작업인 `verify-portable-zip`은 배포 ZIP을 검사합니다. [GPU 검증](docs/GPU-VERIFICATION.md)에서는 CUDA 또는 ROCm을 선택해 NVENC 22건 또는 AMF 23건과 해당 환경의 LaMa 종단 간 테스트 1건을 실행합니다.

런타임 라이선스 고지 검사는 Windows용 Rust 외부 크레이트 215개를 고지 목록과 대조합니다. 실제 검증 결과와 미확인 범위는 릴리스 노트에서 확인할 수 있습니다.

[릴리스 노트](docs/RELEASE-NOTES-v1.3.0.md) · [검증 체크리스트](docs/M6-RELEASE-CHECKLIST.md) · [Linux CUDA 가이드](docs/LINUX-CUDA-COMPAT.md)

## 라이선스 및 제3자 고지

Hinomo 코어와 자체 어댑터는 Apache-2.0을 따릅니다. 선택형 엔진은 별도의 Python 환경에서 실행되며, 코드와 모델에는 각각의 이용 조건이 적용됩니다. NVIDIA RTX Video SDK는 직접 준비해 주세요. MPL-2.0 의존성, 글꼴과 Windows 네이티브 구성요소에 관한 자세한 내용은 제3자 고지에서 확인할 수 있습니다.

[LICENSE](LICENSE) · [NOTICE](NOTICE) · [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)
