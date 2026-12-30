# Lada BasicVSR++의 Apple Silicon 실험 경로

[Mac용 진입점](../engines/mosaic-lada-basicvsrpp/entrypoint.py)은 Lada를 별도 Python 프로세스로 실행한다. [원저자 저장소](https://codeberg.org/ladaapp/lada)와 [공식 미러](https://github.com/ladaapp/lada/tree/20cb34a20a83c72c87a991d2c949032c70085b16)의 같은 커밋을 고정했다. 이 커밋은 개발판 0.11.1.dev0이다. [소스와 모델의 이용 조건](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/README.md#license)은 AGPL-3.0으로 명시되어 있다.

## 실기 검증 결과

M4 Pro가 탑재된 Apple Silicon Mac(arm64, 통합 메모리 24GB)에서 macOS 27.3.1과 macOS SDK 27.3을 사용했다. 모든 검사에서 `PYTORCH_ENABLE_MPS_FALLBACK=0`으로 MPS의 CPU 대체 실행을 껐다.

**실제 앱에서 YOLO 자동 탐지부터 BasicVSR++ 복원·합성과 H.264 내보내기까지 확인했다.** [엔진 설치](MACOS-MODELS.md) 때 이용 조건에 동의하고 사전 검증한 가중치를 재사용해 앱 전용 Python 환경을 새로 설치했다. 기본 설정인 `v4_fast` 탐지기와 BasicVSR++ v1.2를 사용했다. 복원할 영역을 강제로 지정하거나 탐지 결과를 교체하지 않았다.

사람이 등장하지 않는 합성 정물 영상(640×384, 4fps, 1초)의 중앙 120×100픽셀을 모자이크 처리했다. 입력과 **무손실 FFV1 중간 결과**를 비교하니 해당 영역의 12,000픽셀 중 각 프레임에서 11,872개, 11,866개, 11,859개, 11,866개가 바뀌었다. 중앙 영역에서 사방으로 64픽셀의 여백을 둔 사각형 바깥은 네 프레임 모두 변화가 없었다. 최종 MP4는 VideoToolbox 하드웨어 H.264와 AAC로 저장했다. 픽셀 수는 복원 동작과 변경 범위를 확인하는 지표다. 모자이크 전 영상과의 유사도나 실제 영상의 탐지율은 평가하지 않았다.

## 입력과 검사 경로에 따른 차이

| 검사 | 확인한 결과 |
|---|---|
| 앱 창에서 ProPainterX → Lada와 WhisperX | 160×96, 2fps, 5초 합성 영상에서 ProPainterX와 Lada의 FFV1 중간 결과는 픽셀이 같았다. H.264, 원본 AAC, [일본어 자막 트랙과 별도 SRT](MACOS-WHISPERX.md)를 확인했다. |
| [실제 모델 직접 호출](../engines/mosaic-lada-basicvsrpp/test_lada.py) | 256×256 합성 색상 패턴 두 프레임을 Lada의 YOLO 기반 v4-fast 탐지기와 BasicVSR++ v1.2 복원기에 각각 한 배치씩 전달했다. 두 복원 결과 모두 MPS에 있었고 입력과 크기가 같았으며 각 프레임에서 픽셀값이 달라졌다. |
| [엔진 IPC](../engines/mosaic-lada-basicvsrpp/entrypoint.py) | 초기 합성 색상 영상에서는 탐지기가 실행됐으나 복원기를 호출하지 않았다(`BasicVSR++=0`). |
| [Rust 앱 통합 검사 `macos_lada`](../apps/desktop/src-tauri/tests/macos_mps.rs) | 앱 런타임으로 엔진을 설치하고 로컬 가중치 두 개를 준비해 비공개 작업을 완료했다. 160×96, 1초, 4프레임의 하드웨어 HEVC(`hvc1`) 영상과 AAC 한 트랙이 출력 검사를 통과했다. 원본 파일과 오디오 스트림 각각의 SHA-256이 유지됐고 관리 가중치 삭제도 통과했다. |

로컬 `tmp/mac-port/logs/`에서 정물 영상 비교는 `still-lada-diff.log`, ProPainterX와 함께 처리한 결과는 `extra-pp-mask.log`, Rust 검사는 `lada-app.log`에 기록했다. 초기 `lada-roi.log`는 테스트에서 64×64 영역을 지정한 과거 기록이다. 현재 회귀 검사에서는 모델 직접 호출과 정물 영상의 자동 탐지·복원 검사가 모두 통과했다(`nine-py-hw.log`).

## 적용 조건

[원본 macOS 설치 안내](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/docs/macOS_install.md)는 Metal 사용 시 장치를 `mps`로 지정한다. [Hinomo의 전용 환경](../engines/mosaic-lada-basicvsrpp/macos-arm64/pyproject.toml)은 원본의 `cpu` 추가 의존성에 고정된 PyTorch 2.9.1과 torchvision 0.24.1 대신 다른 Mac 엔진과 같은 2.14.0과 0.29.0을 사용한다. Lada가 호출하는 [변형 합성곱](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/lada/models/basicvsrpp/mmagic/basicvsr_plusplus_net.py#L327-L329)과 [비최대 억제](https://github.com/pytorch/vision/blob/v0.29.0/torchvision/csrc/ops/mps/nms_kernel.mm)는 이 버전의 torchvision에 [MPS 커널](https://github.com/pytorch/vision/blob/v0.29.0/torchvision/csrc/ops/mps/deform_conv2d_kernel.mm)이 있다. 개별 모델의 수치 정확성과 처리 속도는 실기 확인 대상이다.

- 실행 시 `HINOMO_COMPUTE_BACKEND=apple_mps`와 `PYTORCH_ENABLE_MPS_FALLBACK=0`을 사용한다. 모델은 FP32로 불러오며 GPU가 없거나 다른 장치를 지정하면 중단한다.
- [원저자의 모델 저장소](https://huggingface.co/ladaapp/lada/tree/bcf461d46d9a98981fc64b815df5178f42215cdf)에서 v4-fast 탐지기와 BasicVSR++ v1.2 복원기만 사용한다. 파일명과 [원저자의 SHA-256](https://huggingface.co/ladaapp/lada/blob/bcf461d46d9a98981fc64b815df5178f42215cdf/checksums_sha256.txt)을 [공통 가중치 목록](../engines/sdk/upscale_weights.json)의 `mosaic-lada-basicvsrpp` 항목에 고정했다. 별도 경로나 임의의 체크포인트를 받지 않는다.
- 비공개 모드, 오프라인 모드 또는 `allow_download=false`에서는 누락·변조된 파일을 다운로드하지 않는다. Ultralytics를 불러오기 전에 [온라인 검사](https://github.com/ultralytics/ultralytics/blob/v8.4.4/ultralytics/utils/__init__.py#L778)를 끄고 설정을 작업별 임시 디렉터리로 격리한다. 라이브러리의 자동 설치도 끈다. [PyTorch의 제한된 로더](https://docs.pytorch.org/docs/2.14/notes/serialization.html#environment-variables)를 강제하고 [v4-fast 파일에 기록된 클래스](https://huggingface.co/ladaapp/lada/blob/bcf461d46d9a98981fc64b815df5178f42215cdf/lada_mosaic_detection_model_v4_fast.pt)만 추가 허용한다.
- [원본 처리기](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/lada/restorationpipeline/frame_restorer.py)는 `ffprobe`를 PATH에서 찾는다. 한 번에 최대 30프레임까지 복원한다. 원본의 디코딩과 잘라내기, 영상 합성에는 호스트 처리가 포함된다. 탐지와 복원 신경망은 MPS를 사용한다. 원본 CLI의 최종 인코딩 및 오디오 병합은 호출하지 않는다.
- [PyAV 19에서 제거된 파일 열기 옵션](https://github.com/PyAV-Org/PyAV/blob/v19.1.0/CHANGELOG.rst#v1900)을 두 영상 리더에서 생략한다. 출력은 입력 해상도의 무음 FFV1 MKV 중간 파일이다. 구간 선택 시 스트림 시작 시각을 반영하고 시작점 이전과 끝점 이상의 프레임은 제외한다. [공통 기록기](../engines/sdk/seedvr2_runner.py)는 첫 출력 프레임을 0으로 두고 입력 PTS 간격을 밀리초 단위로 기록한다. 가변 프레임 간격과 마지막 패킷 길이는 모의 처리기를 사용한 단위 검사에 포함했다.

## 검증 방법

잠금 파일 검사와 기본 단위 검사는 모델을 사용하지 않는다. 두 번째 명령은 해당 엔진의 Python 환경에서 실행한다.

```sh
uv lock --directory engines/mosaic-lada-basicvsrpp/macos-arm64 --check --offline
python -B engines/mosaic-lada-basicvsrpp/test_lada.py -v AdapterTests
```

실제 모델 검사는 로컬 가중치 두 개와 Apple GPU, PATH의 `ffprobe`가 필요하다. `HINOMO_DATA_DIR`에는 `models/mosaic-lada-basicvsrpp` 디렉터리를 포함한 실제 데이터 루트의 절대 경로를 지정한다. 앱에서 설치한 환경으로 아래 두 검사를 순서대로 실행한다. 다운로드는 허용하지 않는다.

```sh
export HINOMO_DATA_DIR="${HINOMO_DATA_DIR:-$HOME/Library/Application Support/io.hinomo.studio}"
HINOMO_COMPUTE_BACKEND=apple_mps PYTORCH_ENABLE_MPS_FALLBACK=0 \
HINOMO_TEST_LADA_MPS=1 HINOMO_OFFLINE=1 OMP_NUM_THREADS=1 \
  "$HINOMO_DATA_DIR/engines-env/envs/mosaic-lada-basicvsrpp/.venv/bin/python" \
  -B engines/mosaic-lada-basicvsrpp/test_lada.py -v ModelTests PipelineTests
```

`ModelTests`는 두 모델을 각각 호출한다. `PipelineTests`는 정물 영상을 무음 FFV1 네 프레임으로 만들고 실제 탐지기와 복원기가 각각 한 배치씩 실행되는지 확인한다. 각 프레임에서 중앙 모자이크의 절반을 넘는 픽셀이 바뀌고, 중앙 288×288 바깥은 그대로여야 한다. 이 판정 범위는 위 앱 출력의 실측값과 구분한다.

엔진 IPC의 마지막 진행 이벤트에서 `YOLO`와 `BasicVSR++` 수치는 각 모델의 호출 횟수다. 탐지기의 자체 준비 연산은 제외한다. 탐지된 영역의 개수는 이 수치로 알 수 없다.
