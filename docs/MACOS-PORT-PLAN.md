# Hinomo Studio macOS 포팅 계획

첫 실험판 이후의 범위와 결과는 [모델별 검증 기록](MACOS-MODELS.md)에서 관리한다. 기존 9개 엔진에 [공식 DiffuEraser 영상 처리](MACOS-DIFFUERASER.md)와 통합 메모리 36GiB 이상 기기용 kiyo-ltx-v1.2를 실험 기능으로 추가했다. 통합 메모리 32GiB 이상에서는 [SeedVR2 7B FP16](MACOS-SEEDVR2.md)도 선택할 수 있다. LTX와 SeedVR2 7B 추론은 해당 기기에서 별도 검증이 필요하다.

> **진행 결과** · 아래 계획의 0–3단계를 M4 Pro에서 수행했다. 4단계는 로컬 서명과 DMG 검증까지 진행했다. Windows 원격 CI, Developer ID 서명, 공증, 타 사용자 배포 검증은 이번 로컬 작업의 범위에서 제외했다. 실제 설치 방법·실측 결과·남은 제약은 [macOS 사용 안내](MACOS.md)에 기록했다. 아래의 예상 일정과 미확인 항목은 구현 전 조사 당시의 기록이다.

대상은 Hinomo Studio v1.3.0 (`08883ce`)이다. [ADR 0009](adr/0009-v1-platform-scope-windows-cuda-first.md)의 Windows 우선 지원을 유지하면서 같은 저장소에서 **Apple Silicon용 실험판**을 개발하는 방안을 제안한다.

## 첫 버전의 목표

Finder에서 앱 실행 → 엔진 설치와 가중치 준비 → 영상 열기 → **kukkiri kiyo-v4**로 1–5초 비교 미리보기 → 선택 구간 또는 전체 영상 처리 → 원본 오디오를 복사한 MP4 저장까지 한 번에 완료하는 것이 목표다.

| 범위 | 제안 |
|---|---|
| 첫 검증 환경 | Apple Silicon 네이티브 arm64, 최신 안정 macOS SDK, M4 Pro 24GB 실기. 다른 칩과 메모리 구성의 최소 사양은 실측 후 정한다. |
| 첫 실험판 | 720p·1080p SDR 고정 프레임률, AAC 또는 무음, H.264 기본과 HEVC 선택, FFV1 중간 파일, 큐·취소·일반 작업 재개·프라이빗 모드 |
| 실험판 이후 | LaMa·TSPAN, 음성 인식·번역, 4K·가변 프레임률·HDR, 고메모리 Mac의 kiyo-ltx를 각각 검증한다. |
| 별도 지원 계획이 필요한 기능 | Intel Mac, NVENC 중간 파일, RTX 전용 기능, 작업 후 절전·종료, 앱 내 자동 교체 |

React·Tauri 2 UI, Rust 작업 큐와 SQLite, [IPC v1](IPC.md), Python 어댑터를 유지한다. Mac 전용 코드는 설치 패키지 선택, GPU 사용 가능 여부, 인코더 선택, 파일 경로와 배포에 집중한다.

## 검증한 근거

초기 조사 당시 Hinomo가 고정한 kukkiri `8de1e03a`는 이미 Apple Silicon을 실험적으로 지원했다. Darwin에서 NVIDIA 의존성을 제외하고 PyTorch MPS를 선택하며, 영상 인코딩에는 VideoToolbox를 쓴다. 같은 리비전의 kiyo-ltx는 메모리 36GiB 미만에서 실행을 거부하고, 안내 속도도 약 1fps다. 현재 24GiB 장비에서는 kiyo-v4가 적합하다. [Mac 안내][mac] · [패키지 선언][deps] · [GPU 선택][device] · [인코더][video] · [CLI 제한][cli]

| 이번 조사에서 실행한 항목 | 결과와 의미 |
|---|---|
| M4 Pro, macOS 27.3.1, SDK 27.3 | Metal 장치와 통합 메모리 24GiB를 확인했다. Metal 권장 작업 메모리는 약 17.76GiB였다. 이 수치는 성능 유지를 위한 추정치다. [Apple 설명](https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize) |
| CPython 3.12.16 arm64, uv 0.14.0 | 기본 PyPI에서 현행 v4 선언은 `torch==2.14.0+cu130`에서 의존성 해석에 실패했다. 아래 Mac 후보는 바이너리 패키지 41개의 조합을 찾았다. 설치와 import, kukkiri 소스 빌드, 가중치 다운로드는 수행하지 않았다. |
| FFmpeg 9.1, 720p 30fps 합성 영상 2초 | FFV1/BGR0 → H.264·HEVC VideoToolbox 각각 하드웨어 모드(`-allow_sw 0`)와 별도 `libx264` 출력에서 모두 60프레임을 확인했다. 원본에서 복사한 AAC 패킷 데이터의 해시가 일치했다. |
| 1080p 30fps 합성 영상 중 1.1–4.1초 | FFV1 중간 파일에서 두 VideoToolbox 인코더 모두 90프레임을 출력했다. 영상 3.000초, AAC 3.017초로 길이 차이가 약 17ms였다. 한글과 공백이 있는 경로를 사용했다. |

의존성 후보는 아래처럼 설치 없이 다시 확인할 수 있다. 이 명령은 kukkiri 자체를 제외한 주요 런타임 패키지만 검사한다.

```sh
printf '%s\n' 'torch==2.14.0' 'torchvision==0.29.0' 'numpy>=2' \
  'opencv-python-headless>=4.10' 'rfdetr>=1.10' 'safetensors>=0.4' 'av>=14' |
  uv pip compile --no-config --no-python-downloads --python 3.12 --only-binary :all: -
```

**조사 당시의 미확인 항목**은 kiyo-v4 실추론, 앱을 통한 처리와 취소, Finder 실행과 배포였다. 이후 실기 결과와 로컬 서명 범위는 [검증 기록](MACOS-HANDOFF.md)에 정리했다. 조사 당시 PATH에서 Cargo와 rustc를 찾지 못해 Rust 빌드를 첫 단계에 포함했다.

## 개발 순서와 통과 기준

개발자 1명이 기존 코드에 익숙하고 첫 단계에서 업스트림 수정이 필요하지 않다고 가정했다. 내부 실험판까지 **8–13인일**, 외부 배포 준비에 **2–4인일**을 추가로 예상한다. 서명 자격 준비와 외부 심사 대기 시간은 별도다.

| 순서 | 작업 | 통과 기준 | 예상 |
|---|---|---|---|
| 0 | Mac에서 고정 버전 CLI와 앱 빌드를 각각 검증 | MPS 실제 연산, 실모델 처리 300프레임, 앱 빌드 결과와 남은 오류 기록 | 1–2일 |
| 1 | Mac 앱 경로와 엔진 설치 지원 | Finder에서 실행해 FFmpeg·FFprobe를 찾고 kiyo-v4를 설치·제거·재설치할 수 있다. | 2–3일 |
| 2 | GPU 검사와 어댑터, 미리보기 연결 | NVIDIA 도구 없이 실모델 비교 미리보기와 취소 후 다음 작업이 성공한다. | 3–5일 |
| 3 | 최종 출력, 큐·재개, 프라이빗 모드 검증 | 1080p 입력의 전체·구간 출력과 실패 복구, 원본 보존 및 임시 파일 정리 검사를 통과한다. | 2–3일 |
| 4 | Mac CI와 서명된 배포본 | 서명·공증한 DMG를 내려받은 별도 사용자 환경에서 첫 작업을 완주하고 Windows CI도 통과한다. | 2–4일 |

### 0. 앱에 연결하기 전의 검증

- 최신 안정 Rust와 Xcode를 준비한다. `cargo check --workspace --locked`와 프런트엔드 설치·테스트·빌드를 실행하고, `custom-protocol` 릴리스 빌드도 확인한다. Tauri CLI 2의 버전을 고정한다.
- 빈 arm64 Python 3.12 환경에 위 패키지와 [고정된 kukkiri][deps]를 설치한다. `torch.backends.mps.is_available()`와 MPS 텐서 연산을 모두 확인한 뒤 `python -m kukkiri check --model kiyo-v4`를 실행한다. [Apple의 MPS 검증 방법](https://developer.apple.com/metal/pytorch/)
- 이용 조건에 동의한 뒤 [기존 Windows 검증](M0-RISK-MATRIX.md#32-kukkiri-kiyo-v4-실추론-완료)과 같은 720p·30fps·10초 조건으로 테스트한다. 복원 대상이 있는 합성 샘플에서 실제 처리 프레임 수가 0보다 큰지 확인한다. 최초 실행과 재실행의 로딩 시간, 처리 fps, 메모리 사용량, 임시 디스크 사용량을 따로 기록한다.
- **진행 판단**은 독립 CLI의 실추론 결과로 내린다. MPS 연산이나 패키지 호환성에서 실패하면 실패 지점과 재현 환경을 먼저 고정한다. 이때 앱 쪽은 모의 엔진으로 검증하되 실모델 지원 표시는 보류한다.

### 1. Finder에서 설치까지

- [Tauri 설정](../apps/desktop/src-tauri/tauri.conf.json)은 현재 번들 생성이 꺼져 있다. [플랫폼별 설정](https://v2.tauri.app/reference/config/)인 `tauri.macos.conf.json`에서만 번들을 켜고 `.icns`, 공통 Python SDK, v4 어댑터와 설치 명세를 [앱 리소스](https://v2.tauri.app/develop/resources/)에 포함한다. 가중치와 가상환경은 앱 밖에 둔다.
- [초기화](../apps/desktop/src-tauri/src/lib.rs)에서 Tauri 경로를 사용할 수 있도록 런타임 생성을 `setup` 단계로 옮기거나 경로를 주입한다. [현재 엔진 탐색](../apps/desktop/src-tauri/src/runtime/dto.rs)은 LaMa 진입점 유무로 경로를 판정한다. 배포본에서는 번들의 `Resources/engines`에서 필요한 파일을 직접 확인한다. `HINOMO_DATA_DIR` 등 명시적 경로 설정은 유지하고 기본 쓰기 경로는 `~/Library/Application Support/io.hinomo.studio`로 둔다. 번들 내부의 Python 바이트코드 생성을 막는다.
- [설치기](../crates/runtime/src/installer.rs)의 Darwin용 uv 확보, 체크섬 검증과 `.venv/bin/python` 처리를 재사용한다. [v4 설치 명세](../engines/mosaic-kukkiri-kiyo-v4/pyproject.toml) 옆에 `macos-arm64/pyproject.toml`과 `uv.lock`을 둔다. 고정 커밋의 kukkiri를 직접 의존성에 포함한다. `uv sync --frozen` 경로에서는 현행 `no_deps_packages` 단계가 실행되지 않는다.
- Mac에서 [카탈로그](../catalog/engines.toml)의 `cu130`과 NVIDIA 추가 인덱스를 전달하지 않는다. 선택한 명세와 잠금 파일로 설치 지문을 계산하고, 설치 상태 조회와 실행 직전에도 일치 여부를 확인한다. `--weights`로 앱 관리 폴더를 지정해 [모델 상태 조회](../crates/runtime/src/installer/weights.rs)와 실제 저장 위치를 맞춘다. 사용자 공용 캐시는 삭제하지 않는다. [업스트림 가중치 처리][weights]
- [FFmpeg 자동 설치](../crates/runtime/src/ffmpeg.rs)는 Windows x64 전용이다. 초기에는 Homebrew 설치를 안내하고 Finder에서 셸 설정 없이도 `/opt/homebrew/bin` 및 사용자가 지정한 폴더를 탐색한다. 두 실행 파일의 동작을 확인하고 [자식 프로세스 환경](../apps/desktop/src-tauri/src/runtime/mod.rs)에도 같은 경로를 전달한다.

### 2. 추론과 미리보기

| 현재 동작 | 변경안 |
|---|---|
| [런타임](../apps/desktop/src-tauri/src/runtime/mod.rs)이 항상 `NvidiaSmi`를 생성한다. [감독기](../crates/runtime/src/supervisor.rs)는 프로세스 시작 전에 가용 VRAM을 검사한다. | Rust에서 CUDA와 Apple MPS의 실행 조건을 분리한다. Mac에서는 장치와 설치된 엔진의 MPS 동작 여부, 시스템 메모리 압력을 확인한다. 사용 불가 사유를 UI에 전달하고, 메모리 압력이 높으면 제한 시간 안에 대기·취소·실패를 처리한다. |
| [카탈로그](../crates/runtime/src/catalog.rs), [스케줄러](../crates/runtime/src/scheduler/mod.rs), 감독기에서 GPU 엔진의 최소 VRAM을 재확인한다. | 세 경로가 동일한 플랫폼별 요구 사항을 사용하게 한다. Mac에 CUDA용 6,000MiB 기준을 적용하거나 통합 메모리 전체를 가용 VRAM으로 보고하지 않는다. [단일 GPU 큐](../crates/runtime/src/scheduler/gpu.rs)와 자식 프로세스 종료 확인은 유지한다. |
| [설정](../apps/desktop/src-tauri/src/runtime/engines.rs)은 설치 명세 존재 여부로 설치 가능 여부를 판정하고, [작업 화면](../apps/desktop/src/pages/workbench/useWorkbenchDraft.ts)은 LaMa를 기본으로 켠다. | Rust가 지원 엔진·설치 여부·실행 가능 여부·사유와 출력 옵션을 내려준다. 첫 실행은 v4 단독으로 설정한다. [추천 프리셋](../apps/desktop/src/lib/hardwarePresets.ts)과 저장 설정을 필터링한다. 설치·미리보기·제출·재개 명령에서도 미지원 조합을 거부한다. 빈 단계가 LaMa로 이어지는 기존 경로도 검사한다. |

[v4 어댑터](../engines/mosaic-kukkiri-kiyo-v4/entrypoint.py)는 다음 순서로 변경한다.

1. 격리 환경에서 MPS 연산을 확인한 뒤 CLI 자식에만 `KUKKIRI_DEVICE=mps`를 설정한다. 기존 IPC의 `medium`을 CLI의 `normal`로 변환한다. 사전 검사에서 건너뛴 입력은 종료 코드 2와 `skipped:` 진단을 함께 확인해 `INVALID_INPUT`으로 구분한다. [고정 버전 CLI][cli]
2. Mac에서는 NVDEC용 MKV → H.264 사전 변환을 분리한다. FFV1 입력을 CLI가 정확히 읽을 수 있는지 검사하고, 구간을 잘라야 할 때는 시작 프레임과 종료 경계를 검증한다. 임시 MP4 → FFV1 변환에 드는 시간과 공간을 기록한다.
3. 미리보기와 본 작업 모두 `result` 수신, 정상 종료, Rust 산출물 검증을 통과해야 완료한다. MPS 메모리 부족은 `OOM`으로 분류하고 실제로 줄일 파라미터가 있을 때만 한 번 재시도한다. 취소 시 Python·kukkiri·FFmpeg가 속한 프로세스 그룹의 종료를 확인한다.

### 3. 결과 저장과 프라이빗 모드

- [미디어 계층](../crates/media/src/lib.rs)의 `NvencCodec`에서 사용자 선택 코덱과 실제 인코더를 분리한다. 기존 Windows 직렬화 값은 보존한다. Mac에서는 `h264_videotoolbox`, `hevc_videotoolbox` 중 하드웨어 시험 인코딩을 통과한 것만 제공한다. HEVC MP4에는 `hvc1` 태그를 적용한다. Windows NVENC 경로는 유지한다.
- kukkiri도 내부적으로 VideoToolbox를 쓴다. 최종 출력의 `libx264` 대체만으로는 엔진 내부 인코딩 실패를 해결할 수 없다. 최초에는 두 구간의 오류를 구분해 안내한다. 이후 단일 단계 작업에서 CLI 결과의 코덱·크기·프레임·구간이 일치하면 원본 오디오와 영상 스트림을 재인코딩 없이 합치는 최적화를 검토한다.
- [디스크 검사](../crates/runtime/src/scheduler/disk.rs)의 영상 작업 최소 여유 공간은 현재 256MiB다. 짧은 샘플의 FFV1 크기와 전체 길이로 필요 공간을 추정해 장시간 작업 전에 알린다. 저장 공간 부족 시 원본과 기존 결과를 보존하고 불완전한 출력을 정리한다.
- [kukkiri 자체 로그][logs]는 표준 오류를 앱에서 폐기해도 생길 수 있다. 프라이빗 모드에서는 `KUKKIRI_LOG_DIR`, `KUKKIRI_TEMP`, `TMPDIR`을 해당 작업의 임시 폴더로 지정한다. 가중치는 별도로 관리한다. 정상 완료·취소·강제 종료 후 재실행 시 DB, 이력, 외부 로그와 임시 파일을 [프라이버시 정책](adr/0008-privacy-keyring-and-ephemeral-previews.md)에 맞춰 검사한다. 현행 LTX 전용 파트 복구는 v4 지원 범위에서 제외한다.

### 4. 회귀 검증과 배포

| 실행 위치 | 통과 기준 |
|---|---|
| [CI](../.github/workflows/ci.yml) | 기존 Windows 검증을 유지한다. Mac arm64에서 Rust 검사·모의 IPC·설치기·FFV1·프런트엔드 테스트, 빌드와 `npx astryx doctor --built dist`를 실행한다. CUDA·NVENC 전용 검사를 분류하고 실기 미실행 항목 수를 별도로 보고한다. |
| 실제 Mac | 최초 설치와 캐시 재사용, 1초·5초 미리보기, 10초 기준 샘플, 1080p 장시간 작업, 연속 작업 3건을 확인한다. [심층 검사](../crates/media/src/verify.rs)로 전체 디코딩·프레임 수·해상도·오디오 유무를 검사한다. 고정 프레임률 테스트에서 A/V 길이 차이 목표는 1프레임 이내다. QuickTime 재생도 확인한다. |
| 실패·복구 | 네트워크 중단, FFprobe 누락, 디스크 부족, OOM, 각 단계 취소를 재현한다. 자식 프로세스 잔존 여부와 다음 작업 실행, 원본 해시, 일반 작업의 재개와 변경된 원본 거부를 확인한다. 경로에는 한글·공백·외장 볼륨과 `/var` 등의 심볼릭 링크를 포함한다. |
| 배포 후보 | [Tauri 앱 번들](https://v2.tauri.app/distribute/macos-application-bundle/)과 DMG를 만들고 [Developer ID 서명·공증](https://v2.tauri.app/distribute/sign/macos/)을 진행한다. 별도 사용자 환경에서 Finder로 앱을 열고 FFmpeg 준비부터 결과 저장까지 확인한다. 앱 교체 후 기존 데이터와 설치 엔진도 확인한다. |

초기 배포는 DMG 수동 업데이트로 한다. [Windows용 서명 ZIP 업데이트](../crates/runtime/src/portable/mod.rs)와 [전원 예약](../crates/runtime/src/power.rs)은 Mac UI에서 제공하지 않는다. [제3자 고지 검사](../scripts/check-runtime-notices.py)에 Mac 대상 의존성 목록을 추가하고, 한·영 사용자 안내에 실측 기기와 제약을 기록한다.

## 첫 실험판 이후의 진행 상황

1. **LaMa·TSPAN**은 kiyo-v4와 함께 실행해 MPS 다단계 처리, FFV1 재개와 내보내기를 확인했다.
2. **자막·번역**은 [다국어 WhisperX, 로컬·원격 번역과 이중 자막](MACOS.md#자막-생성-및-번역)을 지원한다. 앱은 번역 API 키를 [macOS 키체인](../apps/desktop/src-tauri/src/runtime/mod.rs)에 보관한다. 실제 배포 빌드에서 키체인 접근 거부·재시작 후 조회와 외부 번역 서비스별 호환성을 별도로 점검한다. 비공개 모드는 작업별 승인 전 원격 전송을 차단한다.
3. **SeedVR2, FlashVSR+, ProPainterX와 Lada**는 짧은 합성 영상에서 실제 앱 대기열과 내보내기를 확인했다.
4. **kiyo-ltx-v1.2**는 36GiB 이상 실기에서 설치·속도·메모리·취소를 별도로 검증해야 한다. **[DiffuEraser](MACOS-DIFFUERASER.md)**는 공식 영상 모델의 MPS 추론과 하드웨어 출력을 확인했다. 새 엔진에 동의한 뒤 앱에서 설치·내보내기를 검증하는 단계가 남았다.

[mac]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/README.md#mac-apple-silicon-experimental
[deps]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/pyproject.toml#L10-L25
[device]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/kukkiri/device.py#L16-L36
[video]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/kukkiri/video_io.py#L60-L64
[cli]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/kukkiri/cli.py
[weights]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/kukkiri/weights.py
[logs]: https://github.com/treehog2/kukkiri/blob/8de1e03af4b005162c5c0f008a30e6b18962df8f/kukkiri/health.py#L229-L260
