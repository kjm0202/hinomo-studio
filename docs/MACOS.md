# Hinomo Studio macOS 실험판

Apple Silicon에서 영상 복원, 수동 마스크 제거, 확대, 다국어 음성 인식과 자막 번역을 지원하는 실험판이다. 영상 추론은 PyTorch MPS에서 실행한다. WhisperX는 PyTorch와 CTranslate2의 MPS 경로를 함께 사용한다. MP4 출력은 Apple VideoToolbox의 하드웨어 인코더를 사용한다. Windows 빌드의 NVIDIA 설정은 그대로 유지된다. 카탈로그 전체의 상태는 [모델별 검증 기록](MACOS-MODELS.md)에서 확인할 수 있다.

## 처음 실행하기

1. Apple Silicon Mac에서 FFmpeg와 FFprobe를 준비한다. Homebrew를 사용한다면 터미널에서 `brew install ffmpeg`를 실행한다. `uv`도 Homebrew로 미리 설치할 수 있다. 앱은 `uv`를 찾지 못하면 공식 배포 파일과 체크섬을 받아 앱 데이터 폴더에 준비한다.
2. `Hinomo Studio.app`을 열거나, 로컬로 만든 DMG에서 앱을 응용 프로그램 폴더로 복사해 실행한다. **엔진 설정**에서 FFmpeg가 준비됐는지 확인한다. 설치 후에는 **다시 확인**을 누른다.
3. **엔진 설정**에서 필요한 모델의 이용 조건을 확인하고 설치한다. 엔진별로 Python 3.12와 PyTorch 환경을 준비하고 MPS 연산을 검사한다. 가중치가 없는 경우 첫 미리보기나 작업을 일반 모드로 실행해 다운로드한다. 가중치, 캐시와 중간 영상에 여유 공간이 필요하다.
4. **영상 불러오기**에서 파일을 선택한다. **처리 단계**에서 사용할 모델과 순서를 정하고 **샘플 미리보기 (1-5초)**로 영상 결과를 확인한다. 기본 선택은 kiyo-v4 하나다. 다른 작업만 진행하려면 이 단계를 끈다.
5. 전체 영상 또는 시작·종료 구간을 지정한다. **내보내기**에서 코덱과 출력 폴더를 정한 뒤 **작업 실행**을 누른다. 원본을 유지하고 별도 MP4에 영상과 원본 오디오를 저장한다.

출력은 **H.264**(기본값)와 **HEVC** 두 가지다. HEVC는 MP4에 `hvc1` 태그를 사용한다. 두 코덱 모두 FFmpeg로 `-allow_sw 0`을 지정해 짧은 영상의 하드웨어 인코딩에 성공한 항목만 표시한다. kiyo-v4와 kiyo-ltx-v1.2는 내부 작업에 H.264가 필요하므로 HEVC를 고르더라도 H.264 하드웨어 지원이 필요하다. 소프트웨어 인코더로 자동 전환하지 않는다.

**내보내기 → 하드웨어 등급**에서 Mac 모델명과 칩 이름, CPU·GPU 코어 수, 통합 메모리 용량을 확인할 수 있다. macOS에서 조회할 수 없는 항목은 표시하지 않는다. 통합 메모리 용량은 별도 GPU의 VRAM 등급으로 환산하지 않는다.

### 모델 선택

엔진 설정에 표시되는 12개 중 기존 9개는 실제 앱 창에서 설치부터 내보내기까지 확인했다. 추가한 [세 실험 엔진](#추가-실험-엔진)은 검증 범위와 사용 조건을 먼저 확인한다.

| 작업 | 선택 방법 |
|---|---|
| 모자이크 복원 | 기본값은 kukkiri kiyo-v4다. 첫 실행에서 약 321MB를 받는다. 사전 검사로 건너뛴 구간은 내용을 확인하고 필요할 때만 사전 검사를 끈다. [lada BasicVSR++](MACOS-LADA.md)는 별도 엔진으로 약 84MB를 받는다. |
| 수동 영역 제거 | 워터마크 제거를 켜고 원본 위에서 지울 영역을 그린다. LaMa는 한 프레임씩, ProPainterX는 주변 프레임도 참고해 채운다. Mac의 ProPainterX는 FP32를 사용하며 S-Lab 비상업용 조건에 동의해야 한다. 보호 영역은 지정할 수 있고 자동 탐지는 지원하지 않는다. |
| 영상 확대 | TSPAN은 1.5배, 2배, 3배, 4배와 직접 지정한 해상도를 지원한다. 직접 지정할 때는 가로와 세로가 각각 원본의 4배 이하인 양의 짝수여야 한다. [SeedVR2 3B](MACOS-SEEDVR2.md)(약 7.3GB)와 [FlashVSR+ Turbo](MACOS-FLASHVSR.md)(약 7GB)는 2배 고정이다. 두 모델은 24GB Mac에서도 로딩 중 메모리 경고가 발생했다. 1초 입력으로 각각 최대 5프레임과 20프레임을 내보냈다. 메모리와 중간 영상 크기를 줄이려면 확대를 마지막 단계로 둔다. |
| 자막 | Kotoba-Whisper v2.0(약 1.5GB)은 일본어 전용이다. [WhisperX large-v3](MACOS-WHISPERX.md)(약 4.4GB)는 다국어 음성 인식과 원본 언어 자동 감지를 지원한다. 화자 분리는 지원하지 않는다. |

### 자막 생성 및 번역

1. 작업대에서 **자막 생성 및 번역**을 켠다. WhisperX의 **원본 언어**는 `auto`가 기본이다. 앞부분에 말소리가 적거나 첫 언어와 주 언어가 다르면 `ko`, `en`, `ja`, `zh` 같은 Whisper 언어 코드를 직접 입력한다. Kotoba-Whisper의 원본 언어는 `ja`로 고정된다.
2. 원문만 저장할 때는 번역 프로필을 비워 둔다. 번역하려면 **프로필 및 사전 관리**에서 OpenAI 호환 서버의 전체 요청 주소와 모델 이름을 등록한다. 로컬 주소는 `http://127.0.0.1:11434/v1/chat/completions`처럼 경로까지 입력한다. API 키가 필요한 서버라면 키도 입력한다. 앱은 키를 macOS 키체인에 따로 보관한다. 작업대에서 번역 언어와 프로필을 선택하고 필요하면 용어 사전을 지정한다.
3. 로컬 번역에는 실행 중인 로컬 서버가 필요하다. **로컬 전용**은 원격 API를 사용하지 않는다. 원격 HTTPS 프로필과 로컬 프로필을 함께 선택하면 원격 실패 시 로컬로 재시도한다. 번역하지 못한 줄은 원문을 유지하며 미번역 수를 표시한다.
4. 원격 번역 시 자막 텍스트, 주변 문맥과 용어 사전을 선택한 서버로 보낸다. 비공개 모드에서는 기본적으로 전송을 차단한다. 원격 번역이 필요한 경우 주소를 확인하고 파일 하나에 한해 **이번 작업만 원격 번역 허용**을 켠다. 승인 없이 로컬 프로필을 선택하면 로컬에서 처리한다.
5. **외부 .srt 파일 저장**은 원문 또는 번역문을 저장한다. **이중 자막**은 같은 표시 시각에 번역문과 원문을 두 줄로 배치해 `.dual.srt`로 따로 저장한다. 영상 처리 단계가 있을 때 **MP4에 자막 트랙 포함**을 켜면 기본 자막을 재생 중에 선택할 수 있다. 영상 단계를 모두 끄면 인코더 없이 SRT만 만들 수 있다.

### 추가 실험 엔진

세 엔진 모두 [이용 조건](../THIRD-PARTY-NOTICES-macOS.md)을 확인하고 **엔진 설정**에서 설치한다. 모델 파일은 앱과 별도로 받는다. 처음에는 일반 모드에서 짧은 구간을 미리 본다. 세 엔진은 MPS가 필요하며 CUDA나 CPU로 자동 전환하지 않는다.

- **영상 확대 → [SeedVR2 7B FP16](MACOS-SEEDVR2.md)**은 Mac 기종에 관계없이 통합 메모리 **32GiB 이상**에서 선택할 수 있다. 앱이 용량을 확인하지 못하거나 32GiB 미만이면 설치와 실행이 비활성화된다. 모델 파일은 약 17GB이며 3B와 별도로 저장한다. 한 프레임씩 2배 확대한다. 활성화 기준을 충족해도 메모리가 부족할 수 있으니 저해상도 영상의 짧은 구간으로 먼저 시험한다. 7B 실추론은 아직 검증하지 않았다.
- **모자이크 복원 → kukkiri kiyo-ltx-v1.2**는 통합 메모리가 **36GiB 이상**이어야 한다. 용량이 작거나 확인할 수 없으면 다운로드 전에 설치와 실행을 차단한다. 이 경우 kiyo-v4나 Lada를 선택한다. 앱은 MPS를 자동 선택하고 [kukkiri v0.19.9](../engines/mosaic-kukkiri-kiyo-ltx-v12/macos-arm64/pyproject.toml)로 단일 패스만 실행한다. LTX-2.x Community License가 적용된다. [모델 파일 9개](../engines/mosaic-kukkiri-kiyo-ltx-v12/macos-arm64/weights.json)는 약 16.5GB이며 다른 볼륨에서 작업하면 임시 사본에 같은 용량이 더 필요할 수 있다. 메모리 조건을 충족한 기기에서의 추론은 아직 검증하지 않았다.
- **워터마크 제거 → [DiffuEraser](MACOS-DIFFUERASER.md)**를 선택하고 원본에서 지울 영역을 사각형으로 그린다. 공식 영상 모델은 주변 프레임을 함께 처리한다. 한 번에 22프레임씩, 긴 변을 최대 512픽셀로 제한해 추론한 뒤 지정한 영역만 원본 해상도에 맞춰 합성한다. 모델 파일 21개는 약 11.2GB다. ProPainter를 사용하므로 S-Lab 1.0의 개인 비상업용 조건에 동의해야 한다. Windows용 프레임별 Diffusers 모델 폴더는 이 경로에서 사용할 수 없다.

### 지원 범위

| 항목 | 이번 빌드 |
|---|---|
| 대상 | arm64. 번들 최소 버전은 macOS 15.0이다. 잠금 파일의 OpenCV arm64 휠이 이 버전부터 제공된다. 검증은 M4 Pro 24GB, macOS 27.3.1, SDK 27.3에서 진행했다. |
| 입력 | 720p·1080p SDR, 30fps 고정 프레임률, AAC 또는 무음으로 검증했다. 저프레임률 및 불규칙 시각의 짧은 합성 영상도 별도로 확인했다. HDR·4K·다른 오디오 형식과 모든 엔진의 가변 프레임률 처리는 미검증이다. |
| 작업 | 여러 영상 단계의 순차 처리, 1–5초 미리보기, 구간 자르기, 취소, 영상 작업 복구, 비공개 모드, 다국어 음성 인식, 로컬·원격 번역과 이중 자막을 지원한다. |
| 인코더 | 이 M4 Pro에서 H.264와 HEVC는 하드웨어 인코딩에 성공했다. |
| 제외 | Intel Mac, NVIDIA RTX Video SDK, Windows 전용 프리셋과 NVENC 체크포인트, 전원 예약, 앱 자동 교체는 제공하지 않는다. |
| 배포 | 앱과 DMG에 로컬용 ad hoc 서명을 적용한다. Developer ID 서명, Apple 공증, 공개 업로드는 수행하지 않는다. 다른 Mac에서 다운로드한 사본은 Gatekeeper가 차단할 수 있다. |

## 저장 위치와 문제 해결

- 기본 데이터 폴더는 `~/Library/Application Support/io.hinomo.studio`다. `engines-env`에는 격리 환경, `models/mosaic-kukkiri-kiyo-v4/kiyo-v4`에는 가중치를 둔다. 검출기 변환 캐시는 작업별 임시 폴더에 만든다. 앱 번들에는 엔진 어댑터와 설치 명세를 넣는다. 앱 교체 후 설치 지문이 달라지면 재설치가 필요하다.
- **모델 폴더 선택**에서 해당 엔진의 추천 기본 경로를 고르면 사용자 지정이 해제된다. 다른 엔진의 모델 폴더나 전체 `models` 폴더 등 관리 경로와 겹치는 위치는 새 외부 소스나 모델 경로로 저장할 수 없다. 이전 버전에서 잘못된 위치를 지정했다면 해당 엔진의 **기본 경로 사용**을 누른다. 사용자가 지정했던 외부 파일은 그대로 유지한다.
- **작업 재개** 시 앱이 저장된 중간 파일을 순서대로 확인한다. 대기열의 완료 수는 이번 실행에서 확인을 마친 단계만 포함한다. 영상 형식을 확인할 수 없는 중간 파일이 있으면 해당 단계부터 다시 실행하므로 그 단계의 엔진과 가중치가 필요하다. 원본이 달라진 경우 재개하지 않는다.
- **비공개 첫 실행** 전에 일반 모드에서 필요한 파일을 준비한다. kiyo-v4는 사전 검사를 꺼도 가중치 5개를 모두 검사한다. 누락이나 손상이 있으면 비공개 작업을 중단한다. 임시 검출기 변환에 약 141~282MB가 필요하고, 가중치와 작업 폴더가 서로 다른 볼륨이면 약 321MB가 더 필요할 수 있다.
- **가중치**는 엔진별 파일 목록과 SHA-256으로 확인한다. kiyo-v4는 기본 검출기까지 5개 파일을 확인한다. kiyo-v4 정리는 설치 명세에 있는 파일만 지운다. 별도로 둔 `detector.pth`와 `detector.sha256`은 유지한다. 다른 프로젝트의 공용 모델 캐시는 정리하지 않는다.
- **비공개 모드**에서는 SQLite에 작업 이력을 남기지 않는다. 미리보기와 CLI 로그를 포함한 임시 작업 폴더는 정상 완료나 취소 시 정리한다. 직접 저장한 출력과 모델은 남는다. 일반 작업은 원본이 바뀌지 않고 유효한 체크포인트가 있어야 재개할 수 있다.
- **디스크 공간**은 원본 MP4 크기보다 넉넉히 확보한다. 30초 이상 처리할 때 FFV1 12프레임 샘플로 필요한 작업 공간을 추정한다. 화면 복잡도가 크게 달라지면 실제 사용량이 달라질 수 있다.
- **LaMa 설치 환경**은 [Mac 설치 명세](../engines/watermark-lama/macos-arm64/pyproject.toml)에서 `opencv-python`을 제외하고 `opencv-python-headless`로 `cv2`를 제공한다. 일반 `uv pip check`는 `simple-lama-inpainting`의 의존성 이름이 달라 경고 1건을 출력한다. 앱과 같은 잠금 파일로 `uv sync --frozen --check --no-install-project`를 실행하고 실제 LaMa 추론을 확인했다. 두 OpenCV 패키지를 함께 설치할 필요는 없다.
- **메모리 압력** 경고가 지속되면 다른 메모리 사용량이 큰 앱을 닫고 다시 실행한다. Apple Silicon에서는 별도의 가용 VRAM 값을 요구하지 않는다.
- **FFmpeg 경로**는 PATH와 `/opt/homebrew/bin`, `/usr/local/bin` 등을 확인한다. 특수 설치는 두 파일이 함께 있는 절대 경로를 `HINOMO_FFMPEG_DIR`로 지정한다. 아래 예시는 별도 데이터 폴더로 앱을 열 때도 사용할 수 있다.

```sh
open -n --env "HINOMO_FFMPEG_DIR=/opt/homebrew/bin" \
  --env "HINOMO_DATA_DIR=$HOME/Library/Application Support/Hinomo Test" \
  "target/release/bundle/macos/Hinomo Studio.app"
```

### 검증에 쓴 모델을 다시 사용하기

기본 앱 데이터와 분리해 검사하려면 [로컬 실행기](../scripts/launch-macos-local.command)에 모델 폴더를 지정한다. 해당 폴더의 상위 디렉터리에 엔진 실행 환경과 작업 이력을 저장한다. 자주 쓰는 방법과 패키지 점검 절차는 [로컬 검증 기록](MACOS-HANDOFF.md)을 참고한다.

기본 검증 폴더는 `tmp/mac-port/engines-arm64/data`다. 설치기가 관리하는 가중치와 설정 파일은 기존 9개 엔진 합계 40개로 약 21GB였다. 검사 폴더에 남아 있던 WhisperX용 Punkt 아카이브 1개는 Mac 어댑터에서 사용하지 않아 이 수치에서 제외했다. 새로 설치한 관리 환경과 캐시에 약 9.4GiB, 외부 소스에 약 64MiB를 더 사용했다. 실행 환경과 캐시 크기는 설치 상태에 따라 달라진다. 모델, 동의 기록, Python 환경은 앱과 DMG에 포함되지 않는다.

기존 모델 폴더를 쓸 때는 `HINOMO_TEST_MODELS_DIR`에 마지막 디렉터리 이름이 `models`인 절대 경로를 지정한다. 새 환경에서는 앱에서 엔진별 이용 조건을 확인하고 설치한다. `tmp`를 정리하기 전에 모델과 출력, 복구에 필요한 체크포인트를 보존한다.

언어, 일반 출력 폴더, 마스크 프리셋은 WebKit의 로컬 저장소를 사용한다. `HINOMO_DATA_DIR`을 바꿔도 같은 앱의 설정을 공유할 수 있으므로 출력 경로를 확인한다. 비공개 모드에서 지정한 별도 출력 폴더는 모드를 나가면 초기화된다.

```sh
# 서명과 기존 9개 엔진의 디렉터리 확인. LTX, SeedVR2 7B, DiffuEraser 폴더가 없으면 안내만 표시한다.
scripts/launch-macos-local.command --check
# 기존 모델을 쓰는 로컬 앱 실행
HINOMO_TEST_MODELS_DIR="$HOME/Hinomo Test/models" scripts/launch-macos-local.command
```

## 빌드와 테스트

최신 안정 Xcode 명령줄 도구와 macOS SDK, arm64 Rust stable, Node.js와 npm, Python 3, FFmpeg가 필요하다. 저장소 루트에서 실행한다.

```sh
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
(cd apps/desktop && npm ci && npm test)
python3 scripts/build-macos.py
```

[빌드 스크립트](../scripts/build-macos.py)가 Rust 의존성 고지, Tauri 빌드, Astryx 검사, 서명 및 DMG 무결성을 확인한다. 빌드 경로를 치환하고 읽기 전용으로 마운트한 사본의 실행 아키텍처와 리소스를 원본과 대조한다. 앱에 로컬 홈 경로 또는 예상하지 않은 파일이 있으면 빌드가 실패한다. 검증을 마친 DMG와 SHA-256 파일을 함께 교체하고, 교체 중 오류가 발생하면 이전 파일을 복구한다.

- 앱은 `target/release/bundle/macos/Hinomo Studio.app`에 생성된다.
- 디스크 이미지는 `target/release/bundle/dmg/Hinomo-Studio_1.3.0_aarch64.dmg`에 생성된다.
- [Mac 전용 설치 명세](../engines/mosaic-kukkiri-kiyo-v4/macos-arm64/pyproject.toml)는 [kukkiri v0.19.9](https://github.com/treehog2/kukkiri/releases/tag/v0.19.9)의 [커밋 22c3928](https://github.com/treehog2/kukkiri/commit/22c3928ffd0562c3400c0b6467c95f126c0d35a0)을 사용한다. Git 아카이브에서 만든 패키지는 `0.0.0.dev0`으로 표시될 수 있다. 설치 버전은 아카이브 커밋과 [uv.lock](../engines/mosaic-kukkiri-kiyo-v4/macos-arm64/uv.lock)의 해시로 구분한다.
- [공통 고지](../THIRD-PARTY-NOTICES.md)와 [Mac 고지](../THIRD-PARTY-NOTICES-macOS.md)는 앱 리소스에도 포함된다.

### GPU 없는 환경

격리된 Python 3.12 환경에 `av`, `opencv-python-headless`, `numpy`, `pillow`를 설치한다. 엔진 미설치 상황도 확인하므로 이 환경에는 kukkiri를 설치하지 않는다.

```sh
uv venv --python 3.12 .venv
uv pip install --python .venv/bin/python av opencv-python-headless numpy pillow
export HINOMO_PYTHON="$PWD/.venv/bin/python" HINOMO_STRICT_TESTS=1
"$HINOMO_PYTHON" -B -m unittest discover -s engines/sdk -p 'test_*.py' -v
"$HINOMO_PYTHON" -B -m unittest discover -s engines/mosaic-lada-basicvsrpp -p 'test_*.py' -v
"$HINOMO_PYTHON" -B -m unittest discover -s engines/stt-whisperx/macos-arm64 -p 'test_*.py' -v
"$HINOMO_PYTHON" -B scripts/test-build-macos.py -v
"$HINOMO_PYTHON" -B tests/fixtures/mock_engine.py
python3 scripts/test-macos.py
```

[Mac CI](../.github/workflows/ci.yml)는 위의 일반 테스트와 앱 빌드를 수행한다. [검사 스크립트](../scripts/test-macos.py)는 Windows GPU 검사 목록 중 Mac에서 실인코딩이 필요한 항목을 분리한다. 별도 원본 아카이브가 제공되지 않으면 `original_archives`도 분리한다. GitHub Actions는 로컬 검증 과정에서 원격 실행하지 않았다.

### Apple Silicon 실기

기본 검사에는 위 Python 테스트 환경과 `HINOMO_STRICT_TESTS=1`을 썼다. `HINOMO_TEST_ARCHIVES`에 준비한 원본 아카이브와 가중치 폴더를 지정해 `installer::tests::original_archives`도 확인했다. 이 환경 변수가 없으면 해당 검사는 파일을 확인하지 않고 반환한다. 플랫폼별 분류는 [테스트 인벤토리](TEST-INVENTORY.md)를 참고한다.

```sh
# 위에서 지정한 HINOMO_PYTHON과 HINOMO_STRICT_TESTS를 유지한다.
export PATH="$(dirname "$HINOMO_PYTHON"):$PATH"
cargo test --workspace --locked --no-fail-fast -- --test-threads=1
```

아래 실기 테스트는 임시 데이터 폴더에 실제 엔진과 가중치를 설치한다. [kukkiri 이용 조건](https://github.com/treehog2/kukkiri/tree/22c3928ffd0562c3400c0b6467c95f126c0d35a0)과 [엔진별 이용 조건](../THIRD-PARTY-NOTICES-macOS.md)을 확인한다. ProPainterX의 비상업용 조건에 동의하는 경우에만 해당 검사를 포함한다. 설치와 다운로드가 여러 번 발생할 수 있다. 기기 진단 명령은 모델을 설치하지 않는다.

```sh
xcrun swift scripts/check-macos-video.swift
export HINOMO_ENGINES_DIR="$PWD/target/release/bundle/macos/Hinomo Studio.app/Contents/Resources/engines"
cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --test-threads=1 --nocapture \
  --skip macos_propainterx --skip macos_seedvr2_3b --skip macos_seedvr2_7b --skip macos_flashvsr --skip macos_whisperx \
  --skip macos_multilingual_subtitles --skip macos_cached_model_inventory --skip macos_kiyo_ltx --skip macos_diffueraser
# 캐시한 WhisperX와 TSPAN 가중치, Samantha 음성, 로컬 HTTP 테스트 서버로 한국어 자막 출력 검사
HINOMO_TEST_MODELS_DIR="$PWD/tmp/mac-port/engines-arm64/data/models" \
  cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --exact macos_multilingual_subtitles --nocapture
# WhisperX 일본어 음성 인식 및 시간 정렬
cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --test-threads=1 --nocapture macos_whisperx
# 통합 메모리와 디스크에 여유가 있을 때만 실행
cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --test-threads=1 --nocapture macos_seedvr2_3b macos_flashvsr
# ProPainterX 비상업용 조건에 동의한 경우
cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --test-threads=1 --nocapture macos_propainterx
# 다운로드·삭제 없이 캐시 검사. DiffuEraser 포함 10개에 32GiB 이상이면 SeedVR2 7B, 36GiB 이상이면 LTX도 준비한다.
HINOMO_TEST_MODELS_DIR="$PWD/tmp/mac-port/engines-arm64/data/models" \
  cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --test-threads=1 --nocapture macos_cached_model_inventory
```

세 실험 엔진의 검사는 각각 해당 모델 파일만 임시 데이터 폴더에 복사한다. 아래 명령은 설치 시 이용 조건에 동의한 것으로 처리하므로 각 조건에 동의한 경우에만 해당 명령을 실행한다. 캐시 경로는 실제 `models` 폴더로 바꾼다. SeedVR2 7B의 두 FP16 파일은 그 아래 `upscale-seedvr2-7b/`에, LTX 파일은 `mosaic-kukkiri-kiyo-ltx-v12/kiyo-ltx-v1.2/`에, DiffuEraser 파일은 `watermark-diffueraser/`에 준비한다. LTX 검사는 36GiB 미만에서 설치 차단만 확인하고 종료한다.

```sh
# 통합 메모리 32GiB 이상에서 SeedVR2 7B의 FP16 DiT와 VAE를 준비한 경우
HINOMO_TEST_MODELS_DIR="$PWD/tmp/mac-port/engines-arm64/data/models" \
  cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --exact macos_seedvr2_7b --test-threads=1 --nocapture
# LTX-2.x Community License에 동의하고 36GiB 이상에서 kiyo-ltx-v1.2 파일 9개를 준비한 경우
HINOMO_TEST_MODELS_DIR="$PWD/tmp/mac-port/engines-arm64/data/models" \
  cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --exact macos_kiyo_ltx --test-threads=1 --nocapture
# ProPainter의 개인 비상업용 조건과 SD 1.5 등 모델별 조건에 동의하고 DiffuEraser 파일 21개를 준비한 경우
HINOMO_TEST_MODELS_DIR="$PWD/tmp/mac-port/engines-arm64/data/models" \
  cargo test -p hinomo-desktop --locked --test macos_mps -- --ignored --exact macos_diffueraser --test-threads=1 --nocapture
```

[진단 스크립트](../scripts/check-macos-video.swift) 뒤에 MP4 파일을 지정하면 AVFoundation 재생 가능 여부와 시작·끝 근처의 프레임도 확인한다. [실기 테스트](../apps/desktop/src-tauri/tests/macos_mps.rs)의 `macos_queue`도 세 출력 파일에 이 검사를 수행한다. 하드웨어 세션 생성 성공과 앱에서 사용하는 FFmpeg의 코덱 지원은 각각 확인해야 한다.

### 프레임 시각 검사

`macos_irregular_frame_times`는 FFV1 중간 영상에 불규칙한 간격으로 기록된 30개 프레임의 표시 시각을 실제 H.264와 HEVC 결과와 비교한다. `macos_clip_timing`은 첫 프레임의 시각이 5초인 합성 영상에서 100~700ms 구간만 선택한다. TSPAN 2배와 kiyo-v4로 각각 처리해 0·290·430ms의 세 프레임, 영상 길이 600ms, 원본 파일의 SHA-256 보존을 확인했다. 영상 전용 FFV1의 마지막 프레임 길이를 MP4에도 전달해 마지막 프레임이 명목 프레임률에 맞춰 잘리는 현상을 막았다.

미리보기는 짧은 결과 영상의 실제 프레임 수를 넘지 않는다. 간격이 불규칙하면 구간의 첫 프레임부터 같은 순번을 원본에서 찾는다. 구간 시작이 프레임 사이에 있을 때 표시 시각은 첫 프레임까지의 간격만큼 앞설 수 있다. kiyo-v4는 구간 처리 시 원본 시각을 보관하며, CLI 반환 프레임 수가 달라지면 작업을 중단한다. 구간을 지정하지 않은 전체 영상에는 kukkiri 자체의 프레임률 변환이 적용될 수 있다.

## 실측 기록

M4 Pro 24GB에서 FFmpeg 9.1과 Python 3.12를 사용했다. 영상 엔진과 Kotoba-Whisper는 torch 2.14.0을 사용한다. [WhisperX 전용 환경](MACOS-WHISPERX.md)은 torch·torchaudio 2.8.0과 CTranslate2 4.9.5를 사용한다. 입력은 움직이는 색상 패턴에 픽셀화 영역을 넣은 합성 영상과 일본어·영어·한국어·중국어 합성 음성이다. 실제 영상의 복원 품질이나 처리 속도를 보장하는 벤치마크로 사용할 수 없다.

[모델별 검증표](MACOS-MODELS.md)의 **앱 통과** 기준을 충족한 엔진은 Mac 목록 12개 중 9개다. 별도로 [공식 DiffuEraser](MACOS-DIFFUERASER.md)는 합성 영상 4종으로 MPS 추론과 VideoToolbox 출력을 각각 확인했다. 신규 엔진을 앱에 설치하고 대기열에서 내보내는 검사는 남아 있다. LTX와 SeedVR2 7B는 24GiB에서 설치·미리보기·작업 제출 차단을 확인했다.

- 일반 회귀 검사와 별도 실기 검사의 범위는 [로컬 검증 기록](MACOS-HANDOFF.md)에 정리했다. Windows GPU 검사는 Mac 실기 결과에 포함하지 않았다.
- 종료 신호를 보낸 후 macOS에서 프로세스 그룹을 조회할 때 한 차례 `EPERM`이 발생했다. 기존 종료 제한 시간 안에서 조회를 반복하도록 수정했다. 오류가 계속되면 종료 확인 실패로 처리한다. 작업 취소 후 자식과 손자 프로세스가 모두 사라지는지 30회 반복 검사하고 전체 회귀 검사에서도 확인했다.
- Python 기본 검사와 별도로 설치된 FlashVSR+ 환경에서 텐서 연산 검사 3건, Lada 환경에서 [실제 MPS 검사 2건](MACOS-LADA.md)을 실행했다.
- [실기 검사](../apps/desktop/src-tauri/tests/macos_mps.rs)는 데스크톱 런타임을 직접 호출한다. 번들 안의 엔진 파일로 로컬 모델 9개를 대조하고, 최소 PATH 환경에서 도구 탐색과 하드웨어 인코더 선택을 확인했다. LaMa와 TSPAN은 두 중간 영상을 완성한 다음 테스트용 엔진을 제거하고도 재추론 없이 최종 파일을 저장했다.

| 검사 | 결과 |
|---|---|
| CLI 비교 | 720p 10초 입력에서 v0.19.8과 v0.19.9 모두 300프레임 중 64프레임을 복원했다. 가중치 캐시 재사용 시 각각 15.94초와 14.73초였다. 원본과 출력의 AAC 패킷 해시가 일치했다. |
| 앱 실행 | DMG에서 한글과 공백이 포함된 경로로 앱을 복사했다. 최소 PATH로 실행해 데이터베이스 초기화와 FFmpeg·uv 탐색을 확인했다. |
| 엔진 설치 | 설치 취소 후 재시도, 재시작, 제거 및 재설치, 설치 잠금 파일 변경·누락을 확인했다. uv가 없는 조건에서 공식 arm64용 uv 0.14.0의 다운로드와 체크섬 검증, 재사용에 성공했다. |
| 모델 관리 | 검출기 설정 파일을 바꾸자 가중치 검사에 실패했다. 모델 정리 후 같은 폴더에 둔 별도 파일은 보존됐다. |
| 미리보기 | 1초 미리보기와 5초 비공개 미리보기에서 각 3쌍의 PNG를 받았다. 미리보기 취소 후 다음 작업에 성공했다. |
| 큐 | 실행 중인 비공개 CLI를 취소해 종료를 확인한 뒤 3건을 처리했다. 720p H.264 300프레임과 원본 AAC, 1080p HEVC 90프레임과 구간 AAC, 1080p H.264 무음 1,800프레임이 검사를 통과했다. |
| 재생 | FFmpeg 심층 검사와 AVFoundation 전체 프레임 디코딩을 통과했다. HEVC 구간은 영상 3.000초, 컨테이너 약 3.017초였다. |
| 복구 | 출력 폴더 생성을 막아 실패시킨 뒤 재시작했다. 체크포인트로 복구한 90프레임을 확인했다. 원본을 변경한 별도 작업의 재개는 거부했다. |
| 오류 | FFprobe 누락과 지원하지 않는 출력 코덱 요청을 거부했다. 메모리 압력·OOM·여유 공간 부족은 모의 입력으로 검증했다. |
| 마스크와 확대 | LaMa → TSPAN 2배 작업에서 실패 후 중간 결과 재사용, HEVC 4프레임과 AAC 보존을 확인했다. ProPainterX는 마스크 밖 픽셀 보존, H.264 출력 및 비공개 이력 정리를 확인했다. |
| 자막 | Kotoba-Whisper와 WhisperX로 단독 SRT 및 TSPAN 2배 HEVC 10프레임·원본 AAC·SRT 동시 출력을 확인했다. MP4 자막을 켜면 일본어 트랙이 하나 생성됐고 WhisperX의 문구와 시작·종료 시각이 SRT와 일치했다. Kotoba-Whisper로 옵션을 끈 경우 MP4의 자막 트랙이 0개이고 별도 SRT가 남았다. |
| DMG 사본 | 한글과 공백이 포함된 경로로 앱을 복사하고 디스크 이미지를 분리했다. 사본의 엔진으로 자막 삽입을 켜고 끈 두 작업을 수행했다. 각 작업이 끝난 후 앱 서명과 43개 리소스를 다시 검사했다. |

첫 kiyo-v4 실험판에서 Rust 기본 테스트 309건, Mac 실기 테스트 7건, 프런트엔드 테스트 53건, Python SDK 테스트 32건을 통과했다. 추가 엔진의 검사 결과는 [모델별 검증표](MACOS-MODELS.md)에서 따로 관리한다. 큐 검사는 macOS의 `/var`와 `/private/var` 경로 차이로 첫 DMG 사본 검사에서 실패했다. 출력 파일과 지정 폴더의 실제 경로를 비교하도록 테스트를 수정하고 같은 환경에서 세 건을 다시 처리해 통과했다. Windows용 NVENC 체크포인트 검사와 LaMa CUDA 실기 검사는 이 Mac에서 실행하지 않았다.

### 실제 앱 창과 재생 검사

DMG에서 복사한 앱을 별도 데이터 폴더로 실행했다. 앱 창에서 영어에서 한국어로 전환하고 MPS·메모리·FFmpeg 표시, 엔진 약관에 동의하기 전 설치 버튼의 비활성 상태, 안내 창 취소를 확인했다. 한글과 공백이 있는 경로에서 5초짜리 448×256 합성 영상을 열고 1초 지점의 영상과 메타데이터를 확인했다. 출력 폴더, 1~4초 구간과 HEVC를 지정했다. 엔진이 없는 상태에서 미리보기를 요청하자 설치 안내가 떴고 취소 후에도 설정이 유지됐다. MP4 자막은 기본값이 꺼짐이며 영상 처리를 전부 끄면 해당 옵션도 꺼지고 비활성화됐다.

- **마스크와 구간**은 드래그로 만든 영역을 한글 프리셋에 저장한 뒤 지우고 다시 불러왔다. 재실행 후에도 표시 좌표는 `[0.01, 0.01, 0.23, 0.15]`로 일치했다. 프레임 이동과 추출 후 클립 시작 지점에 `00:02.100`이 반영됐다. 처리 순서 교환과 기본 순서 복구도 확인했다.
- **설정 보존**은 일반 출력 폴더와 비공개 폴더를 다르게 지정해 확인했다. 일반 모드로 돌아오면 원래 폴더가 복원됐고 다시 비공개 모드를 켜면 경로가 비워졌다. 앱을 재실행하면 언어와 일반 출력 폴더는 유지됐고 입력 영상은 비어 있었다. 코덱은 H.264였다.
- **모델 선택**은 LaMa와 ProPainterX, kiyo-v4와 Lada, TSPAN과 SeedVR2 3B 및 FlashVSR+ Turbo, Kotoba-Whisper와 WhisperX가 나타나는지 확인했다. ProPainterX의 비영리 조건과 고용량 확대 모델 두 개의 메모리 주의 문구도 확인했다.

**설치부터 내보내기까지**는 9개 엔진의 [이용 조건](../THIRD-PARTY-NOTICES-macOS.md)에 개별 동의한 뒤 확인했다. 사전에 검증한 가중치·설정 파일을 재사용하고 Python 환경은 앱에서 새로 설치했다. 첫 실행에서 설치를 취소한 뒤 재설치에 성공해도 이전 오류가 화면에 남았다. 취소와 완료 안내는 자동으로 닫히게 하고 같은 엔진의 이전 알림을 교체하도록 수정했다. 수정한 DMG에서 kiyo-v4 환경 제거, 가중치 유지, 설치 취소와 재설치를 다시 확인했다.

처음 세 작업은 1~3초 미리보기로 처리 전후 세 쌍을 확인하고 대기열에 제출했다. 앞의 두 작업은 알림 수정 전 앱에서, 통합 작업은 수정한 DMG 사본에서 실행했다. 합성 영상에서는 kiyo-v4의 사전 검사를 건너뛰고 실제 복원 모델을 실행했다. 이어서 나머지 다섯 엔진의 미리보기와 내보내기를 네 작업으로 확인했다.

| 앱에서 실행한 작업 | MP4 결과 | 추가 확인 |
|---|---|---|
| kiyo-v4 구간 처리 | HEVC 448×256, 12fps, 36프레임 | 1~4초 구간에서 영상 3.000초, AAC 3.011초 |
| LaMa → TSPAN 2배와 Kotoba-Whisper | H.264 320×192, 2fps, 10프레임 | 직접 그린 마스크, 원본 AAC, 일본어 자막 트랙과 별도 SRT |
| LaMa → kiyo-v4 → TSPAN 2배와 Kotoba-Whisper | HEVC 2560×1440, 12fps, 60프레임 | 720p 5초 입력, 처리 약 75초, 원본 AAC, 일본어 자막 트랙과 별도 SRT |
| ProPainterX → Lada와 WhisperX | H.264 160×96, 2fps, 10프레임 | 마스크와 보호 영역, 원본 AAC, 일본어 트랙과 별도 SRT. 이 합성 패턴은 Lada가 탐지하지 않아 별도로 정물 영상을 검사했다. |
| Lada 자동 탐지와 복원 | H.264 640×384, 4fps, 4프레임 | 강제 영역 없이 합성 정물의 중앙 모자이크를 탐지·복원했고 AAC가 일치했다. |
| TSPAN 4배 | H.264 384×256, 20fps, 20프레임 | 96×64 입력, 원본 AAC와 프레임 시각 유지 |
| FlashVSR+ Turbo 2배 | HEVC 128×128, 2fps, 2프레임 | 64×64 입력, 무음, 프레임 시각 0초와 0.5초 |
| SeedVR2 3B FP16 2배 | HEVC 256×256, 2fps, 2프레임 | 128×128 입력, 무음, 프레임 시각 0초와 0.5초 |

위 일곱 출력은 모두 FFmpeg와 AVFoundation에서 마지막 프레임까지 디코딩했다. 세 자막 작업은 원본과 AAC 패킷의 SHA-256이 같았다. AVPlayer에서 렌더링한 일본어 두 문장과 별도 SRT의 문구·시각이 일치했다. QuickTime 인스펙터는 통합 파일의 HEVC, AAC와 활성화된 일본어 트랙을 표시했다. 통합 파일을 다시 열어 QuickTime의 재생 버튼을 눌렀다. 타임라인이 0.08초, 3.41초를 지나 5.00초에 도달했고 재생이 자동으로 멈췄다. 각 작업 후 원본 파일의 SHA-256을 대조하고 이력, 대기 중인 정리 작업과 체크포인트를 확인했다.

추가로 원본 AAC가 있는 1초짜리 영상 두 개를 HEVC로 확대했다. SeedVR2 3B는 160×128에서 320×256으로 5프레임을, FlashVSR+ Turbo는 96×64에서 192×128로 20프레임을 저장했다. 두 영상 모두 AAC 패킷과 각 프레임의 표시 시각을 보존했다. 저프레임률 분할 미리보기에서 2fps 입력의 0초와 0.5초가 한 번씩 표시됐다. WhisperX 단독 작업은 일본어 2문장의 SRT 한 개만 저장했다. 구간 분리 수정 전후의 차이는 [WhisperX 검사](MACOS-WHISPERX.md)에 기록했다.

**대기열 회귀 검사**에서 세 영상 단계의 중간 파일이 완성된 뒤 최종 인코딩 중에도 완료 표시가 0/3에 머물렀다. 검증한 체크포인트를 기준으로 진행 수를 고쳤다. 앱 창에서 LaMa 완료 후 1/3, kiyo-v4 완료 후 2/3, TSPAN까지 완료하면 3/3을 확인했다. 자막을 함께 생성해도 영상 단계 수에는 포함되지 않았다. ProPainterX와 Lada를 함께 실행한 작업은 1/2를 거쳐 2/2로 끝났다. 두 대형 확대 모델은 각각 1/1이었다. 대기열만 수정한 전후에는 네 작업의 디코딩 영상과 AAC가 일치했다. 최종 MP4의 압축 스트림 자체는 달랐다. 이 비교에서는 두 영상에 똑같이 나타난 검은 채움 결함을 잡아내지 못했다.

**ProPainterX를 사용한 이전 작업**에서 지운 영역이 검게 남았다면 원본으로 새 작업을 제출한다. 이미 생성한 영상과 완료한 중간 결과는 자동으로 바뀌지 않는다. Mac에서는 기존 프리셋이 FP16을 요청해도 새 추론에 FP32를 적용한다. 같은 합성 입력을 두 번 내보내 두 결과 모두 [마스크 안의 색과 보호 영역](MACOS-MODELS.md#propainterx-정밀도)을 확인했다.

통합 영상의 우측 상단 표식 영역에서 RGB 세 채널이 모두 50 미만인 픽셀은 LaMa 처리 전 프레임당 3,815~3,816개에서 처리 후 60프레임 모두 0개로 줄었다. 희미한 사각형 윤곽은 남았다. 채도가 높은 색상 막대 경계의 잔무늬는 TSPAN의 FFV1 중간 영상부터 보였다. 같은 영역을 잘라 MPS와 PyTorch CPU 기준 계산에서 각각 재현했다. 첫 프레임에서 160×160 영역 외에 64×720 세로 구간을 별도로 대조했다. 확대 영상의 x=429 열에서 검은 선이 577픽셀 이어지는 현상이 두 계산에서 일치했다. 강한 적색·녹색 경계에서는 이런 줄무늬가 생길 수 있다. 앱의 영상 추론과 최종 인코딩은 각각 MPS와 VideoToolbox 하드웨어를 사용했다.

QuickTime Player에서 H.264와 HEVC 합성 영상을 각각 끝까지 재생했다. 이 두 파일은 재생 검사 전용이다. 별도로 Rust 앱의 내보내기 경로를 사용해 두 코덱 모두 60프레임과 원본 AAC 보존을 확인했다. AVPlayer에서 일본어 트랙을 선택하고 자막 두 문장의 렌더링 이미지와 별도 SRT의 문구·시작·종료 시각을 대조했다. 자막 누락, 문구 변경, 종료 시각 변경은 각각 실패로 검출했다.

다음 실기 검사는 AI 엔진 설치 없이 실행할 수 있다. 두 번째 명령은 일본어 트랙 하나와 겹치지 않는 자막이 있는 짧은 출력물을 음소거로 재생하며 검사한다.

```sh
HINOMO_OFFLINE=1 cargo test -p hinomo-desktop --locked --offline --test macos_mps -- --ignored --exact macos_player_subtitles --nocapture --test-threads=1
xcrun swift scripts/check-macos-subtitles.swift path/to/movie.mp4 path/to/movie.ja.srt
```

프런트엔드는 한국어·영어·중국어 렌더링을 검사했다. 로컬 브라우저에서는 Mac 응답을 모의 입력해 도구 누락 시 작업 차단을 확인했다. 최소 버전의 macOS와 다른 칩, 실제 외장 디스크·디스크 고갈, 별도 사용자 계정과 공증 배포는 검증하지 않았다. 구현 전 조사와 후속 엔진 범위는 [포팅 계획](MACOS-PORT-PLAN.md)에 정리했다.
