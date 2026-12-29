# Hinomo Studio v1.2.3

Hinomo Studio는 Windows 11 x64용 무설치 ZIP으로 제공됩니다. 이번 버전부터 앱에서 새 릴리스를 확인하고 공식 다운로드 페이지를 열 수 있습니다.

## v1.2.3 주요 변경점 (v1.2.2 대비)

- 새 버전이 있으면 상단 배너에 현재 버전과 새 버전, 릴리스 제목을 표시합니다. **다운로드 열기**로 공식 GitHub 릴리스 페이지를 열거나 **이 버전 무시**로 해당 버전의 알림을 숨길 수 있습니다.
- 엔진 설정에서 현재 앱 버전과 업데이트 상태를 확인할 수 있습니다. **앱 업데이트 확인**으로 수동 조회하거나 앱과 엔진의 자동 확인 설정을 함께 변경할 수 있습니다. 한국어·영어·중국어 간체의 안내 문구와 버튼을 동기화했습니다.
- 공식 저장소 `Cayde-20/hinomo-studio`의 최신 정식 릴리스만 조회합니다. 초안과 프리릴리스를 제외하고 SemVer 2.0.0의 세 숫자를 비교합니다. 예를 들어 `1.10.0`은 `1.2.3`보다 최신입니다. 선행 0이 붙은 번호와 경로 문자를 거부하고, 검증된 태그의 `v` 접두사 유무를 보존해 공식 릴리스 URL을 만듭니다.
- 자동 확인은 24시간 캐시를 사용합니다. GitHub가 ETag에 대해 변경 없음(HTTP 304)을 반환하면 기존 결과를 재사용합니다. `HINOMO_OFFLINE=1`에서는 네트워크 조회를 중단합니다.
- 프라이빗 모드에서는 자동 확인을 차단하고 수동 조회와 버전 무시를 세션에만 적용합니다. 요청이 잠금을 기다리거나 저장을 준비하는 중 프라이빗 모드로 전환하면 디스크 기록을 차단합니다. 전환 직후 일반 모드로 돌아와도 대기 중이던 요청은 기록되지 않습니다.

## 다운로드와 무결성 확인

최종 ZIP 크기는 7,602,606바이트이며 SHA-256은 `8de62f5b2486268e06711ad9bcb5dfdf333afe10623d23beddf9503471766630`입니다.

- `HinomoStudio-v1.2.3-windows-x64-portable.zip`에는 실행 파일, 엔진 어댑터 11개, 공용 SDK, 두 README와 라이선스 문서를 포함한 34개 파일이 들어 있습니다.
- `HinomoStudio-v1.2.3-windows-x64-portable.zip.sha256`에는 SHA-256과 ZIP 파일명이 공백 두 칸으로 구분되어 있습니다.

두 파일을 같은 폴더에 저장하고 PowerShell에서 아래 명령을 실행해 주세요. 결과가 `True`이면 압축을 풀어 주세요.

```powershell
$zip = 'HinomoStudio-v1.2.3-windows-x64-portable.zip'
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
(Get-Content -LiteralPath "$zip.sha256" -Raw).TrimEnd() -ceq "$hash  $zip"
```

## 실행과 데이터 저장

- Windows 11 x64, NVIDIA CUDA GPU와 드라이버, Microsoft Edge WebView2 Runtime을 준비해 주세요. 영상 출력에는 GPU와 FFmpeg의 NVENC 지원이 필요합니다.
- 쓰기 가능한 폴더에 ZIP을 풀고 `hinomo-desktop.exe`를 실행해 주세요. 엔진 설정에서 라이선스를 확인한 뒤 필요한 엔진을 설치하세요.
- 기본 데이터 폴더는 `%LOCALAPPDATA%\HinomoStudio`입니다. 실행 전에 실행 파일 옆에 빈 `portable.txt` 파일을 만들면 같은 폴더의 `data/`를 사용합니다. `HINOMO_DATA_DIR`을 지정하면 해당 경로가 우선합니다.

## 검증 범위

- Windows에서 Rust 포맷 검사, Clippy, Node 45건, Python SDK 32건, mock IPC 8개 시나리오가 통과했습니다. 런타임 의존성 204개의 라이선스 목록을 대조해 누락과 초과가 각각 0건임을 확인했습니다.
- 엄격 모드에서 CI의 GPU-free 검증 블록을 실행했습니다. Rust 290건 중 267건이 통과했고 실패는 0건이었습니다. 실모델 LaMa CUDA 1건은 무시했고 NVENC 22건은 별도 실행 대상으로 분류했습니다. SKIP 메시지는 0건이었습니다.
- 프론트엔드와 `custom-protocol` 릴리스 빌드가 통과했습니다. Astryx doctor는 통과 27건, 경고 1건(`cli-on-path`), 실패 0건, 정보 10건을 기록했습니다.
- 빌드 직후, 압축 전, 압축 해제 후 실행 파일에서 로컬 경로와 계정명을 검사한 결과 모두 ASCII 0건, UTF-16LE 0건이었습니다. ZIP의 34개 파일을 허용 목록과 대조하고 SHA-256과 체크섬 파일을 검증했습니다.
- 실제 GitHub 응답, 운영체제의 브라우저 실행, 데스크톱 앱 수동 조작, NVENC 22건과 실모델 LaMa CUDA 종단 간 실행은 이번 검증 범위에서 제외했습니다. Linux CUDA 실행과 LTX-2.5 가중치 다운로드도 확인하지 않았습니다.

## 라이선스

코어와 자체 어댑터는 Apache-2.0으로 배포합니다. 엔진과 가중치에는 개별 이용 조건이 적용됩니다. ProPainterX는 비상업용으로만 사용할 수 있습니다. 자세한 조건은 ZIP의 `LICENSE`, `NOTICE`와 `THIRD-PARTY-NOTICES.md`에서 확인할 수 있습니다.
