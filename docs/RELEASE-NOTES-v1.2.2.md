# Hinomo Studio v1.2.2

Hinomo Studio는 Windows 11 x64용 무설치 ZIP으로 제공됩니다. 모자이크 복원, 워터마크 제거, 업스케일링과 자막 생성·번역을 지원합니다. 한국어·영어·중국어 UI와 하드웨어 프리셋을 제공하며, 프라이빗 모드와 익명 복구 기능을 사용할 수 있습니다. 작업이 끝난 뒤 절전 모드로 전환하거나 시스템을 종료하도록 예약할 수도 있습니다.

## v1.2.2 주요 변경점 (v1.2.0 대비)

- 엔진 설치 중에는 소스와 `uv` 준비, 가상환경 생성, 패키지 설치, 설치 정보 저장의 4단계와 실시간 로그를 표시합니다. 새 로그가 없어도 2초마다 진행 상태를 갱신합니다. 설치를 취소하면 하위 프로세스까지 종료하고 `uv-cache`는 보존해 다음 설치에 재사용합니다.
- 미리보기 패널에서 진행 상황을 실시간으로 확인하고 취소 버튼으로 프레임 추출을 즉시 중단할 수 있습니다. 설치 후 첫 실행이나 미리보기에서 가중치를 추가로 내려받을 수 있음을 미리 안내합니다. kukkiri kiyo-ltx-v1.2의 LTX-2.5 가중치에는 약 17 GB의 저장 공간을 확보해 주세요.
- 엔진 설정에서 가중치 상태를 확인 불가(`unknown`), 미다운로드(`missing`), 일부 다운로드됨(`partial`), 준비 완료(`ready`)로 표시합니다. 실행 환경과 가중치 저장 폴더를 직접 열 수 있습니다. 엔진별 삭제는 공식 매니페스트에 등록된 앱 관리 파일에만 적용하며 사용자 파일과 외부 공유 Hugging Face 캐시는 보호합니다. 작업·설치·미리보기가 진행 중이면 삭제를 차단합니다.
- ‘모든 엔진’ 상단에 진행 중인 작업을 요약해 표시합니다. 다른 페이지로 이동했다가 돌아와도 진행 중인 작업이 다시 표시됩니다. 작업대와 엔진 설정을 오갈 때 선택한 카테고리도 유지합니다.
- 설치하지 않은 엔진으로 작업을 실행하거나 미리보기를 요청하면 설치 여부를 묻습니다. 단계 카드의 **[설치하기]** 버튼에서도 바로 설치할 수 있습니다. 한국어·영어·중국어 간체의 번역 키 350개를 동기화했습니다.
- kukkiri kiyo-v4와 kiyo-ltx-v1.2에서 캐리지 리턴(`\r`)으로 갱신되는 다운로드 로그를 읽도록 수정했습니다. `check:`, `health:`, `download:` 로그를 복원 진행률로 잘못 계산해 0%에서 55%로 뛰고 멈추던 문제를 해결했습니다.

## 자동화 검증 개선 (v1.2.1 포함)

- GitHub Actions에 GPU 없이 실행하는 `verify-core`와 선택 실행하는 `verify-portable-zip`, `verify-real-gpu`의 3계층을 구성했습니다. `HINOMO_STRICT_TESTS=1`로 엄격 모드를 사용하고, 실GPU 검증 스크립트에서 NVENC와 LaMa CUDA 종단 간 테스트를 구분해 실행합니다.
- `crates/media`의 `verify_artifact_deep` API로 출력물의 스트림, 디코딩, 동기화와 검은 화면을 검사합니다. `scripts/generate-test-fixtures.py`는 같은 조건에서 재현 가능한 시험 영상을 생성하며 `--force`를 지정해야 기존 파일을 덮어쓸 수 있습니다.
- 이전 RTX 5070 Ti LaMa CUDA 종단 간 검증 기준선은 8.52 FPS입니다. VRAM 사용량은 실행 전 5,419 MiB에서 실행 중 5,929 MiB로 늘었고 종료 후 5,282 MiB로 회복됐습니다. 이 수치는 이번 패키징에서 재측정하지 않았습니다.

## 다운로드와 무결성 확인

최종 ZIP 크기는 7,558,934바이트이며 SHA-256은 `da4b90c18d05329fc7bf7d3982730a7e9f50a377bda897026a3c07800a1fec70`입니다.

- `HinomoStudio-v1.2.2-windows-x64-portable.zip`에는 총 34개 파일이 들어 있습니다. 실행 파일, 엔진 어댑터 11개, `engines/sdk/cli_progress.py`를 포함한 공용 SDK 파일, `README.md`, `README.ko.md`, `LICENSE`, `NOTICE`, `THIRD-PARTY-NOTICES.md`를 함께 제공합니다.
- `HinomoStudio-v1.2.2-windows-x64-portable.zip.sha256`에는 소문자로 표기한 SHA-256과 ZIP 파일명이 공백 두 칸으로 구분되어 있습니다.

두 파일을 같은 폴더에 저장하고 그 폴더에서 PowerShell을 열어 아래 명령을 실행해 주세요. 결과가 `True`이면 압축을 풀어 주세요.

```powershell
$zip = 'HinomoStudio-v1.2.2-windows-x64-portable.zip'
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
(Get-Content -LiteralPath "$zip.sha256" -Raw).TrimEnd() -ceq "$hash  $zip"
```

## 실행과 데이터 저장

- Windows 11 x64, NVIDIA CUDA GPU와 드라이버, Microsoft Edge WebView2 Runtime을 준비해 주세요. 영상 출력에는 GPU와 FFmpeg의 NVENC 지원이 필요합니다.
- 쓰기 가능한 폴더에 ZIP 전체를 풀고 `hinomo-desktop.exe`를 실행해 주세요. FFmpeg가 없으면 자동 설치를 진행해 주세요. 엔진 설정에서 라이선스를 확인한 뒤 필요한 엔진만 설치해 주세요. 설치에는 인터넷 연결이 필요합니다. PATH에 `uv`가 없으면 설치 프로그램이 자동으로 내려받습니다.
- 기본 데이터 저장 위치는 `%LOCALAPPDATA%\HinomoStudio`입니다. 휴대용 모드를 사용하려면 앱을 실행하기 전에 실행 파일 옆에 `portable.txt`라는 빈 일반 파일을 만들어 주세요. 데이터는 같은 폴더의 `data/`에 저장됩니다. `HINOMO_DATA_DIR` 환경변수에 값이 있으면 두 설정보다 우선 적용됩니다.

앱은 `HINOMO_DATA_DIR`를 통해 엔진 프로세스에 데이터 디렉터리의 절대 경로를 전달합니다. Hugging Face와 Torch 같은 외부 Python 라이브러리는 자체 기본 캐시 디렉터리를 별도로 사용할 수 있습니다.

## 엔진별 추가 준비

- **SeedVR2 3B·7B** — 원클릭 설치 시 고정 커밋의 소스(Apache-2.0)를 `<data_dir>/sources/seedvr2/<commit>/`에 설치하고 SHA-256을 검증한 가중치를 `<data_dir>/models/upscale-seedvr2-3b/` 또는 `<data_dir>/models/upscale-seedvr2-7b/`에 저장합니다.
- **ProPainterX** — 비상업용 조건(S-Lab License 1.0)에 동의하면 고정 커밋의 소스를 `<data_dir>/sources/propainterx/<commit>/`에 설치하고 가중치 3종의 SHA-256을 검증해 `<data_dir>/models/watermark-propainterx/`에 저장합니다.
- **설치 위치** — 두 엔진 모두 설치 창이나 엔진 설정에서 기본 추천 경로를 변경하거나 기존 폴더를 연결할 수 있습니다. 소스 경로는 각각 `HINOMO_SEEDVR2_DIR`과 `HINOMO_PROPAINTERX_DIR` 환경변수가 UI에 저장한 경로보다 우선합니다.
- **DiffuEraser (실험적)** — 호환 Diffusers 모델을 직접 준비해 주세요. `model_index.json`과 safetensors 가중치를 포함한 폴더를 `<data_dir>/models/watermark-diffueraser/`에 두거나 GUI에서 모델 폴더를 선택합니다.
- **NVIDIA RTX Video SDK (BYOB, 고급 옵션)** — MPC-BE 등에서 실시간 업스케일링으로 재생할 때는 필요 없습니다. 파일을 재인코딩할 때만 선택적으로 등록해 주세요.
- **업스트림 업데이트 알림** — 엔진 설정에서 kukkiri, SeedVR2, ProPainterX, FlashVSR+의 새 커밋을 확인하고 변경 내역 링크를 열거나 현재 검증 버전을 유지할 수 있습니다. 프라이빗 모드에서는 자동 조회를 차단하고 수동 조회만 허용합니다.

## 검증 범위

[기준 커밋 93d72db의 GitHub Actions 실행](https://github.com/Cayde-20/hinomo-studio/actions/runs/52308920599)에서 `verify-core`가 통과했습니다. GPU 없이 실행한 Rust 테스트는 261건 통과, 실패 0건, 무시 1건이었습니다. 선택 작업인 `verify-portable-zip`과 `verify-real-gpu`는 건너뛰었습니다.

이번 Windows 패키징에서는 Node 40건과 Python SDK 32건이 모두 통과했습니다. 엄격 모드로 실행한 Rust 테스트 284건 중 NVENC 22건을 포함해 283건이 통과했고 실패는 0건이었습니다. 실모델 테스트 `m2_wave3_real_lama_cuda_vertical_e2e` 1건은 무시했습니다. Rust 포맷 검사, Clippy, 프론트엔드 빌드와 `custom-protocol` 릴리스 빌드도 통과했습니다. Windows x64 런타임 의존성 204개의 라이선스 고지를 대조한 결과 누락과 초과는 각각 0건이었습니다. Astryx doctor는 통과 27건, 경고 1건(`cli-on-path`), 실패 0건, 정보 10건을 기록했습니다.

빌드 직후, 압축 전과 압축 해제 후에 실행 파일을 검사했습니다. 사용자 경로, 로컬 계정명, 저장소·워크트리 경로는 세 검사 모두 ASCII 0건, UTF-16LE 0건이었습니다. ZIP의 34개 파일이 허용 목록과 일치했고 `README.md`와 `README.ko.md`는 저장소의 최종본과 바이트 단위로 일치했습니다. ZIP의 SHA-256과 `.sha256` 파일을 대조했습니다.

이번 패키징에서는 GUI 수동 조작, LTX-2.5 가중치 약 17 GB의 실제 다운로드, 실모델 LaMa CUDA 종단 간 처리와 Linux CUDA 실행을 별도로 확인하지 않았습니다.

## 라이선스

코어와 자체 어댑터는 Apache-2.0으로 배포합니다. 필요할 때 설치하는 엔진과 가중치에는 각각의 이용 조건이 적용됩니다. kukkiri에는 GPL-3.0-only와 Apache-2.0 조건이 모두 적용되며 ProPainterX는 비상업용으로만 사용할 수 있습니다. NVIDIA RTX Video SDK는 직접 확보해 등록해 주세요. 자세한 조건은 ZIP의 `LICENSE`, `NOTICE`와 `THIRD-PARTY-NOTICES.md`에서 확인할 수 있습니다.
