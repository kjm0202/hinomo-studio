# FlashVSR+의 Apple Silicon 실험 경로

**앱에서 Turbo 가중치와 `tiny` 모드로 20프레임을 두 묶음으로 2배 확대해 HEVC로 내보냈다.** M4 Pro 24GB, macOS 27.3.1 arm64, PyTorch 2.14.0에서 MPS로 실행했다. [앱 설치 검사](MACOS-MODELS.md)에서는 이용 조건에 동의하고 사전 검증한 가중치를 재사용해 전용 Python 환경을 새로 설치했다.

## 앱 출력과 Rust 통합 검사

- **최종 로컬 빌드**에서 96×64, 20fps, 1초 합성 영상을 192×128 HEVC(`hvc1`)와 AAC로 내보냈다. 출력 폭을 128픽셀 타일과 8픽셀 겹침으로 둘로 나누고, 시간 순서대로 17프레임과 나머지 3프레임을 처리했다. FFV1과 MP4에 서로 다른 20프레임이 0초부터 50ms 간격으로 저장됐다. 원본과 출력의 AAC 패킷 해시가 같았으며 FFmpeg와 AVFoundation에서 끝까지 디코딩했다.
- 앱에서 64×64 무음 영상(2fps, 1초)을 128×128 HEVC(`hvc1`)로 저장했다. VideoToolbox 하드웨어 인코더만 허용했다. FFmpeg와 AVFoundation에서 두 프레임을 모두 디코딩했다. 0초와 0.5초의 프레임을 비교하니 16,384픽셀 모두 달랐다. 로컬 기록은 `tmp/mac-port/logs/extra-flash.log`와 `extra-frame-compare.log`다.
- [Rust 통합 검사](../apps/desktop/src-tauri/tests/macos_mps.rs)의 `macos_flashvsr`도 기존 무음 2프레임에서 AAC가 있는 20프레임으로 늘렸다. 원본 해시와 표시 시각, 출력 크기와 코덱, AAC 패킷 해시를 확인한다. 관리 대상 가중치 7,020,668,501바이트를 정리할 때 사용자 파일이 보존되는지도 검사한다.

### 프레임 묶음 경계의 색 변화

동일한 20프레임을 앱에서 보정 전후로 두 번 내보냈다. [Mac 작업대](../apps/desktop/src/pages/workbench/useWorkbenchDraft.ts)에서 새 작업은 웨이블릿 색 보정을 사용한다. 이전 작업의 `color_fix=false`는 [작업 계획 검증](../crates/runtime/src/pipeline.rs)에서 그대로 허용한다.

17번째 프레임과 18번째 프레임의 R·G·B 채널별 평균 밝기를 구해, 두 프레임 간 차이의 절댓값을 세 채널에 걸쳐 평균했다. 값의 범위는 0부터 255까지다.

| 대상 | 보정 전 | 보정 후 |
|---|---:|---:|
| FFV1 중간 영상 | 14.779 | 1.065 |
| HEVC 출력 | 14.281 | 0.951 |

원본 입력은 0.296이었다. 보정한 앱의 FFV1을 디코딩한 20프레임은 동일한 설정으로 MPS 엔진을 직접 실행한 결과와 각각 일치했다. 색 변화는 줄었지만 글자와 무늬의 변화는 남았다. 영상 전체의 품질이나 타일 경계가 보이지 않는다는 보장은 없다. 로컬 측정 기록은 `tmp/mac-port/logs/nine-color-app.log`다.

## 초기 단독 실행 결과

- 합성 FFV1 입력은 64×64 두 프레임이었다. 출력은 128×128 두 프레임이고 원본 파일의 해시는 유지됐다. [진입점](../engines/upscale-flashvsr-plus/entrypoint.py)이 정상 종료하고 IPC `result`를 반환했다.
- 출력 두 프레임을 같은 위치끼리 비교한 결과 RGB 채널 값 49,152개 중 43,166개가 달랐다. 로컬 기록은 `tmp/mac-port/logs/flash-ipc.log`다. 두 프레임이 서로 다르다는 확인이며, 화질과 시간적 일관성은 별도 평가가 필요하다.
- 비공개·오프라인으로 실행했고 `PYTORCH_ENABLE_MPS_FALLBACK=0`으로 자동 CPU 대체를 껐다. 설정은 `attention=sdpa`, `tile_size=128`, `tile_overlap=8`, `sparse_ratio=2`, `local_range=11`, `color_fix=false`였다. 출력이 타일 하나에 들어가 타일 경계는 검증하지 않았다.
- MPS 할당기의 상한과 메모리 회수 기준은 각각 `PYTORCH_MPS_HIGH_WATERMARK_RATIO=1.0`, `PYTORCH_MPS_LOW_WATERMARK_RATIO=0.9`였다. 가중치를 불러오는 동안 일시적으로 메모리 압력 경고가 발생한 뒤 정상 상태로 회복했다.

## 코드와 Turbo 가중치 출처

[Mac 잠금 파일](../engines/upscale-flashvsr-plus/macos-arm64/uv.lock)은 OpenImagingLab의 [FlashVSR+ 0.1.0 소스](https://github.com/OpenImagingLab/FlashVSR_Plus/tree/b515ffc6dba57fdc9ad84c66cadd87d05f27590a)를 아카이브 SHA-256으로 고정한다. 해당 커밋의 [라이선스 원문](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/LICENSE)은 Apache-2.0이다. [원본 설치 안내](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/README.md#L151-L178)가 연결하는 Ruchang Yao의 [모델 저장소](https://huggingface.co/ruchangyao/FlashVSR_plus/commit/1168fe35adad72cd7d4d51a0289591d6b0186f3e)도 Apache-2.0을 명시한다.

기본 설치 위치는 `$HINOMO_DATA_DIR/models/upscale-flashvsr-plus/`다. [`flash-turbo` 목록](../engines/sdk/upscale_weights.json)에 네 파일의 SHA-256을 고정한다. 합계는 7,020,668,501바이트이며, 프롬프트 텐서는 코드 저장소의 `prompt_tensor/`에서 가져와 모델 폴더 바로 아래에 둔다.

| 로컬 파일과 고정 출처 | 용도 |
|---|---|
| [turbo/dit.safetensors](https://huggingface.co/ruchangyao/FlashVSR_plus/blob/1168fe35adad72cd7d4d51a0289591d6b0186f3e/turbo/dit.safetensors) | Turbo 확산 트랜스포머 |
| [turbo/lq_proj_in.safetensors](https://huggingface.co/ruchangyao/FlashVSR_plus/blob/1168fe35adad72cd7d4d51a0289591d6b0186f3e/turbo/lq_proj_in.safetensors) | 저해상도 입력 투영 |
| [TCDecoder.ckpt](https://huggingface.co/ruchangyao/FlashVSR_plus/blob/1168fe35adad72cd7d4d51a0289591d6b0186f3e/TCDecoder.ckpt) | Tiny 디코더 |
| [posi_prompt.pth](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/prompt_tensor/posi_prompt.pth) | 사전 계산된 프롬프트 텐서 |

## 실행 조건

- [Mac 전용 환경](../engines/upscale-flashvsr-plus/macos-arm64/pyproject.toml)은 Python 3.12 arm64, PyTorch 2.14.0, Windows와 같은 FlashVSR+ 커밋을 고정한다. 업스트림의 [권장 PyTorch 범위](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/requirements.txt)는 2.5 이상 2.8 미만이다. 이 범위를 벗어난 2.14.0에서 실제 모델로 검증한 범위는 위의 `tiny` 구성이다.
- [진입점](../engines/upscale-flashvsr-plus/entrypoint.py)은 `HINOMO_COMPUTE_BACKEND=apple_mps`에서만 [Mac 어댑터](../engines/sdk/apple_flashvsr.py)를 사용한다. 장치는 `auto` 또는 `mps`, 어텐션은 `sdpa`만 받는다. [PyTorch의 MPS CPU 폴백](https://docs.pytorch.org/docs/2.14/mps_environment_variables.html)은 끈다. 미지원 연산이 발생하면 작업을 중단한다.
- [Mac 앱](../crates/runtime/src/pipeline.rs)은 위에서 검증한 Turbo `tiny` 2배 설정만 허용한다. Python 어댑터에는 `tiny-long`(Turbo와 TCDecoder), `full`(base와 Wan VAE) 경로도 있다. 기존 [가중치 목록](../engines/sdk/upscale_weights.json)의 SHA-256과 공통 다운로드 정책을 그대로 따른다. 비공개 작업이나 오프라인 모드에서 누락·변조된 파일은 `MODEL_MISSING`으로 처리한다.
- 앱에 전달하는 중간 파일은 FFV1 MKV다. 직접 MP4 출력은 거부한다. 영상 입출력, OpenCV의 입력 리사이즈와 NumPy 타일 합성은 기존 호스트 처리다. 최종 내보내기는 앱의 VideoToolbox 경로가 담당한다.

## 원본 코드와 달라진 부분

[업스트림의 시간 및 회전 위치 임베딩](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/models/embeddings.py)은 FP64를 사용한다. [MPS는 FP64 텐서를 지원하지 않는다](https://github.com/pytorch/pytorch/blob/v2.14.0/aten/src/ATen/native/mps/OperationUtils.mm#L64-L68). Mac은 두 계산을 FP32로 수행한 뒤 원래 정밀도로 돌린다. 모델의 기본 정밀도는 BF16이다. CUDA와 픽셀 단위로 같은 결과를 보장하지 않는다.

[스트림 실행기](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/inference/runners/stream.py)와 [Tiny 디코더](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/inference/decoders/tiny.py)가 CPU에 보관하는 중간 텐서를 MPS에 유지한다. 원본의 1단계 스케줄러, 투영, DiT와 디코더 모듈을 사용한다. 첫 묶음은 13프레임, 이후는 16프레임씩 디코딩하고 마지막 패딩을 제거한다. 색 보정도 MPS에서 수행한다. `tiny-long`의 KV 캐시는 GPU에 남긴다. Wan VAE는 외부 타일로 이미 분할된 입력을 받아 내부 CPU 타일 합성을 끈다.

블록 마스크를 전체 토큰 쌍에 펼치면 메모리 사용량이 커진다. Mac 어댑터는 원본이 선택한 마스크 행을 쿼리 창 하나씩 SDPA에 전달한다. 임베딩과 어텐션 교체는 단일 작업 프로세스의 DiT 구간에 한정하고 실패 시에도 복원한다. 의존성의 비공개 메서드를 호출하므로 커밋을 올리기 전에 스케줄과 함수 서명을 다시 대조해야 한다.

## 재검증

```sh
uv lock --directory engines/upscale-flashvsr-plus/macos-arm64 --check --offline
python -B -m unittest -v engines/sdk/test_apple_flashvsr.py
```

위 검사는 모델 가중치를 사용하지 않는다. PyTorch가 없는 환경에서는 텐서 계산 테스트를 건너뛴다. 실제 모델로 내보내기를 재검사하려면 [Apple Silicon 실기 검사](MACOS.md#apple-silicon-실기)의 준비 조건을 확인하고 `HINOMO_TEST_MODELS_DIR`에 준비한 `models` 폴더의 절대 경로를 지정한다. 엔진 설치에는 네트워크가 필요할 수 있다.

```sh
cargo test -p hinomo-desktop --locked --test macos_mps -- \
  --ignored --exact macos_flashvsr --test-threads=1 --nocapture
```

타일 두 개를 넘는 고해상도 영상, 장시간 메모리 사용량, 이 모델에서의 취소와 재시작은 확인하지 않았다. 4배 확대, `full`의 VAE와 `tiny-long`의 33프레임 묶음도 실제 모델 검증 범위에서 제외했다.
