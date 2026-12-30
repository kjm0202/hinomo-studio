# Apple Silicon 실험판 검증과 인수인계

Hinomo Studio v1.3.0(`08883ce`)을 기준으로 한 macOS arm64 로컬 빌드다. [사용 안내](MACOS.md) · [모델별 근거](MACOS-MODELS.md) · [테스트 분류](TEST-INVENTORY.md) · [서드 파티 고지](../THIRD-PARTY-NOTICES-macOS.md)

## 확인한 제품 범위

- 대상 기기는 M4 Pro 24GB, macOS 27.3.1, SDK 27.3이다. 번들의 최소 실행 버전은 macOS 15다. 실기 검증에는 합성 영상과 일본어 합성 음성을 사용했다.
- Apple MPS로 영상 추론을 실행하고 VideoToolbox 하드웨어로 MP4를 저장한다. H.264와 HEVC 두 가지를 지원하며 둘 다 실기 검사를 통과했다. 인코더별 검사는 `-allow_sw 0`을 적용해 실제 MP4를 생성한다.
- 앱 목록 12개 중 기존 9개 엔진의 이용 조건에 개별 동의하고 새 관리 환경에 설치했다. 이 9개 엔진에 재사용한 가중치와 설정은 총 40개, 21,013,203,796바이트다. 모델과 동의 기록은 앱에 포함하지 않는다.
- 아래 표는 기존 9개 엔진을 실제 앱 창에서 설치하고 미리보기·대기열·내보내기까지 확인한 기록이다. 별도의 Rust 통합 검사는 임시 데이터 폴더와 패키지의 엔진 리소스를 사용한다.

| 앱에서 실행한 경로 | 주요 확인 사항 |
|---|---|
| kukkiri kiyo-v4 | 설치 취소·재설치, HEVC 구간 출력, 원본 AAC |
| LaMa → TSPAN과 Kotoba-Whisper | 수동 마스크, 2배 확대, H.264, 일본어 SRT와 내장 트랙 |
| LaMa → kiyo-v4 → TSPAN과 Kotoba-Whisper | 720p에서 2560×1440, 60프레임 HEVC. QuickTime에서 5초 끝까지 재생 |
| ProPainterX → Lada와 WhisperX | 제거·보호 영역, AAC 보존, H.264, AVPlayer에서 일본어 내장 자막과 SRT 대조 |
| Lada 단독 | 비인물 합성 정물에서 YOLO 자동 탐지 후 BasicVSR++ 복원. 4프레임과 AAC 보존 |
| FlashVSR+ Turbo, SeedVR2 3B FP16 각각 | 2배 확대 후 HEVC, 무음, 서로 다른 두 프레임을 0초와 0.5초에 확인 |

추가 검사에서 SeedVR2는 5프레임, FlashVSR+는 20프레임을 AAC와 함께 저장했다. FFmpeg와 AVFoundation에서 모두 디코딩했고 프레임별 시각과 AAC 패킷 해시가 원본과 일치했다. WhisperX는 영상 처리 없이 일본어 SRT 한 개만 저장했다.

실제 모델의 결과를 비교할 때는 [화질과 재생 관찰](MACOS.md#실제-앱-창과-재생-검사)을 함께 본다. 특히 대형 확대 모델은 로딩 중 메모리 압력 경고가 있었다. 장시간 영상의 안정성이나 실제 촬영 영상의 화질은 이 검사만으로 판단할 수 없다.

## 추가 실험 엔진

- **kiyo-ltx-v1.2**는 24GiB M4 Pro에서 다운로드 전 설치 차단을 확인했다. 36GiB 이상의 Mac에서 [실기 검사](MACOS.md#apple-silicon-실기)로 설치·취소·단일 패스 복원과 내보내기를 확인해야 한다. 메모리 조건을 충족하지 못하면 `macos_kiyo_ltx`는 차단 동작만 확인하고 통과한다.
- **[DiffuEraser](MACOS-DIFFUERASER.md)**는 공식 모델과 수동 마스크로 합성 영상 4종의 MPS 추론 및 MP4 출력을 확인했다. 21개 파일은 11,176,210,825바이트다. 앱은 가중치를 인식했으며 이용 조건 미동의 상태에서 설치를 차단했다. 앱 설치 및 대기열 내보내기는 미검증이다.

## 빌드와 패키지 점검

1. [빌드 준비](MACOS.md#빌드와-테스트)대로 프런트엔드 의존성을 설치하고 `python3 scripts/build-macos.py`를 실행한다. 새 버전 번호나 태그를 만들지 않아도 된다.
2. [빌드 검사](../scripts/test-build-macos.py)는 리소스 누락·변조, 로컬 경로 노출, DMG와 해시 교체 실패 시 복구를 다룬다. 빌드 중 Astryx, 서명, arch, 읽기 전용 마운트와 라이선스 파일을 확인한다.
3. 아래 명령으로 이미지 무결성과 서명을 다시 확인한다. 마운트한 DMG에서 복사한 앱의 리소스로 [실기 검사](MACOS.md#apple-silicon-실기)를 실행한다.
4. 앱 데이터 폴더를 분리하고 한글과 공백을 포함한 경로에서 실행한다. 모델 설치 상태, 출력 위치, 입력 파일 해시, 자막과 원본 오디오, 재시작 후 이력을 대조한다. 언어와 일반 출력 경로는 WebKit에서 공유할 수 있다.

```sh
codesign --verify --deep --strict --verbose=2 "target/release/bundle/macos/Hinomo Studio.app"
(
  cd target/release/bundle/dmg || exit 1
  image=Hinomo-Studio_1.3.0_aarch64.dmg
  shasum -a 256 -c "$image.sha256" &&
    hdiutil verify "$image" &&
    codesign --verify --strict "$image"
)
```

## 회귀 검사

- [Mac 실기 검사](../apps/desktop/src-tauri/tests/macos_mps.rs)는 Finder와 같은 최소 PATH, 관리형 uv, 설치·재설치, 비공개 모드와 모델 손상, 작업 취소·대기열·복구를 포함한다. 고용량 모델은 순차 실행한다.
- DMG 사본의 엔진 리소스로 실기 20건을 통과했다. 이후 재개 시의 완료 단계 판정과 외부 경로 저장을 고친 뒤 해당 DMG 사본으로 6건을 다시 확인했다. 기존 모델 9개 검증, Finder 실행 환경, 설치·재설치, LaMa → TSPAN 복구, kiyo-v4 복구 및 입력 변경 거부, 작업 제출 전 검사가 포함됐다.
- 이후 [ProPainterX 정밀도](MACOS-MODELS.md#propainterx-정밀도)를 수정한 DMG에서 실제 마스크 안의 색, Finder 실행 환경, 설치된 모델 목록과 제출 전 검사 등 4건을 재실행했다. 새 DMG에서 9개 엔진을 총 8개 작업으로 검사했다. ProPainterX → Lada와 WhisperX를 두 번 반복했고 무손실 중간 영상과 H.264 결과를 비교했다. LaMa → kiyo-v4 → TSPAN과 Kotoba, SeedVR2, FlashVSR+도 다시 내보냈다. Lada의 정물 자동 탐지, TSPAN 4배 확대, WhisperX의 SRT 단독 저장까지 확인했다. 이전 빌드에서 제거 영역 전체가 검게 나온 작업은 화질 검증 통과에서 제외했다.
- 두 실험 엔진 추가 후에 만든 DMG에서 7건을 확인했다. Finder 실행 환경, 10개 모델의 무결성, 설치·재설치, 제출 조건, 불규칙한 프레임 시각, kiyo-v4 오프라인 동작, 24GiB 기기의 LTX 설치 차단 검사다. kiyo-v4는 일반 모드에서도 다운로드를 명시적으로 끄면 누락 모델을 받지 않았다. DiffuEraser의 비공개 처리, 취소와 임시 파일 정리는 묶음에 포함된 실행기를 별도로 호출해 확인했다.
- 비공개 모드에서 새 모델을 받지 않으므로 취소·대기열 테스트는 준비된 kiyo-v4 가중치 5개를 복사한다. 캐시를 지정하지 않으면 일반 모드에서 먼저 미리보기를 실행한다. 별도의 오프라인 검사에서 모델 누락·손상과 최초 다운로드를 확인한다.
- FFV1 체크포인트의 표시 시각과 마지막 프레임 길이를 VideoToolbox MP4에 전달한다. 비정상 원점·불규칙 시각의 [별도 구간 검사](MACOS.md#프레임-시각-검사)와 고정 24fps 회귀 검사를 유지한다.
- 대기열은 영상 단계를 저장하거나 이전 체크포인트를 재검증한 뒤 완료 수를 올린다. 엔진의 진행률이나 동시에 실행 중인 음성 인식으로는 완료 수가 바뀌지 않는다. 기본 순서와 사용자 지정 순서, 실패 후 처음부터 재실행하지 않고 복구하는 경로를 검사했다.
- [경로 저장 검사](../crates/runtime/src/installer/sources.rs)에서는 기존 사용자 모델을 유지하고 해당 엔진의 추천 기본 폴더로 전환했다. 관리 모델 폴더와 겹치는 외부 경로는 설정을 저장하기 전에 거부한다. 이전 버전의 경로는 자동으로 변경하지 않는다. DMG에서 복사한 앱으로 별도 프로필의 잘못된 ProPainterX 설정을 초기화했다. 외부 폴더를 지정한 뒤 전체 `models` 폴더 선택을 거부하는지 확인했다. 엔진의 기본 폴더를 선택하면 사용자 지정값이 사라졌고 외부 파일은 그대로였다.
- 앱의 두 영상 미리보기 버튼은 자막 전용 작업에서 비활성화된다. 일본어 SRT 단독 출력에는 영상 인코더가 필요 없다. 내장 자막은 영상 단계가 있을 때만 설정할 수 있다.
- FlashVSR+의 새 Mac 작업에서는 웨이블릿 색 보정을 켠다. [실제 출력 비교](MACOS-FLASHVSR.md#프레임-묶음-경계의-색-변화)에서 프레임 묶음이 바뀌는 지점의 색 변화가 줄었다. 보정을 끄고 저장한 작업의 설정은 유지한다.
- Windows 복구 계획의 이전 JSON과 명시적인 최소 타일 설정은 유지한다. FlashVSR+가 메모리 부족으로 재시도하는 시점에만 최소 128을 적용한다. 기존 CUDA 작업 재개는 모의 IPC로 검사했다.

## 공개 전 남은 범위

- 이 빌드는 로컬 ad hoc 서명 상태다. 공개 배포에는 별도의 버전·배포 정책 결정, Developer ID 서명 및 공증, 다운로드한 사본의 Gatekeeper 동작 확인이 남아 있다.
- 원격 CI와 Windows 실기 NVENC·CUDA는 실행하지 않았다. PR 검토 시 Windows 및 macOS CI를 확인하고, Windows 배포 전에는 [Windows GPU 검사](GPU-VERIFICATION.md)와 포터블 ZIP 검사를 실행한다.
- [엔진별 고지](../THIRD-PARTY-NOTICES-macOS.md)와 설치 시 개별 동의를 유지한다. ProPainterX와 DiffuEraser의 ProPainter에는 S-Lab 비상업용 조건이 적용된다. kiyo-ltx-v1.2는 LTX-2.x Community License를 확인한다. [SeedVR2 7B](MACOS-SEEDVR2.md)는 통합 메모리 32GiB 이상에서 실험 옵션으로 제공한다. NVIDIA RTX Video SDK는 Mac 설치 목록에서 제외한다.
