# Mac용 DiffuEraser 영상 복원

[Mac 실험판 사용법](MACOS.md) · [모델별 검증 기록](MACOS-MODELS.md) · [모델별 이용 조건](../THIRD-PARTY-NOTICES-macOS.md#diffueraser-for-video)

Mac 실험판은 [공식 DiffuEraser 영상 모델](https://github.com/lixiaowen-xw/DiffuEraser/tree/8e6f279ac7531e27ad1849c6f8dab5372a8597e7)을 사용한다. M4 Pro 24GiB에서 공식 가중치로 짧은 합성 영상 4종을 처리했다. 내보내기까지의 실험 결과는 아래 표를 참고한다.

## 시작하기

1. **엔진 설정 → 워터마크 제거 → DiffuEraser**에서 이용 조건을 확인한다. ProPainter는 [S-Lab License 1.0](https://github.com/sczhou/ProPainter/blob/main/LICENSE)의 비상업적 사용 조건을 따른다. [Stable Diffusion 1.5](https://huggingface.co/stable-diffusion-v1-5/stable-diffusion-v1-5)의 CreativeML OpenRAIL-M과 [PCM 가중치 안내](https://huggingface.co/wangfuyun/PCM_Weights)도 확인한다. 설치하려면 이 엔진에 별도 동의가 필요하다.
2. 설치 시 전용 Python 3.12 환경과 고정된 소스 코드를 준비한다. 앱과 DMG에는 가중치가 들어 있지 않다. 기본 경로에서는 일반 모드로 처음 실행할 때 누락되거나 손상된 파일을 받을 수 있다. [필요한 21개 파일](../engines/watermark-diffueraser/macos-arm64/weights.json)의 합계는 11,176,210,825바이트다. 설치 환경과 작업용 영상에 별도 공간이 필요하다.
3. **작업대 → 처리 단계 → 워터마크 제거**에서 DiffuEraser를 선택한다. 지울 영역에 사각형을 그리고 짧은 구간부터 미리 본다. 여러 영역을 동시에 지정할 수 있다. 마스크는 선택 구간의 모든 프레임에서 같은 위치에 적용한다.
4. 출력은 원본 영상 크기를 유지한다. 모델은 긴 변을 최대 512픽셀로 제한해 추론한다. 마스크 밖의 원본 픽셀을 그대로 보존한 FFV1 중간 영상을 만든다. 최종 H.264 또는 HEVC 압축 단계에서는 마스크 밖에도 손실이 생길 수 있다.

## 오프라인과 외부 모델 폴더

기본 모델 경로는 `$HINOMO_DATA_DIR/models/watermark-diffueraser`다. 기본 데이터 폴더는 `~/Library/Application Support/io.hinomo.studio`다. 외부 모델을 쓰려면 다음 폴더가 함께 들어 있는 상위 폴더를 선택한다. 파일의 상대 경로와 SHA-256은 설치 명세와 일치해야 한다.

| 폴더 | 사용하는 내용 |
|---|---|
| `diffuEraser` | [BrushNet과 UNetMotion의 설정 및 가중치](https://huggingface.co/lixiaowen/diffuEraser/tree/ad510dca07fa8e155d4bd8d002085bb8ec8f60e5) |
| `propainter` | [ProPainter, recurrent flow completion, RAFT](https://github.com/sczhou/ProPainter/releases/tag/v0.1.0) |
| `stable-diffusion-v1-5` | 모델 인덱스, 텍스트 인코더, 토크나이저, 스케줄러, 특징 추출기, 안전 검사기 |
| `sd-vae-ft-mse` | [VAE 설정과 가중치](https://huggingface.co/stabilityai/sd-vae-ft-mse) |
| `PCM_Weights/sd15` | [PCM 2단계 LoRA](https://huggingface.co/wangfuyun/PCM_Weights/tree/39560fead4ce00f94db3cb8e93dd8fba90ec0be6/sd15) |

비공개 작업, 오프라인 모드, 다운로드를 끈 작업, 외부 모델 경로에서는 파일을 자동으로 받거나 덮어쓰지 않는다. 모델 경로의 심볼릭 링크를 거부한다. 공식 소스는 별도 관리 폴더에 두고 아카이브와 압축 해제 후의 파일 트리를 검증한다. 모델을 불러올 때는 검증한 21개 파일만 임시 폴더에서 보이게 한다. 사용자 모델 폴더에 든 Python 코드나 임의의 추가 파일을 실행하지 않는다.

## 처리 방식

- [Mac 실행기](../engines/watermark-diffueraser/macos-arm64/video.py)는 ProPainter의 흐름 계산과 복원에 FP32를 사용한다. 중간 MP4를 만들지 않고 RGB 프레임을 메모리에서 전달한다. 이 단계의 긴 변은 최대 320픽셀이다.
- VAE로 사전 복원 결과를 인코딩하고 BrushNet과 UNetMotion에 마스크와 주변 프레임을 함께 전달한다. PCM은 2단계로 실행한다. 공간 어텐션이 큰 경우 프레임별로 나눠 메모리 사용량을 줄인다. 시간축의 어텐션은 같은 22프레임을 함께 본다. PyTorch의 CPU 자동 전환은 끈다.
- 처음에는 22프레임을 한 번에 처리한다. 이후 구간은 앞선 원본 4프레임과 새 프레임을 함께 사용한다. 마지막 구간이 짧으면 마지막 이미지를 반복해 입력을 채운다. 앞 구간의 프레임과 반복해서 채운 프레임은 출력하지 않는다.
- 실제 마스크 영역만 원본에 다시 합성한다. 내보낼 프레임에 SD 1.5 안전 검사를 적용한다. 비정상 수치나 안전 검사 실패가 발생하면 중단하고 미완성 결과를 삭제한다. 영상 처리 중에는 원본의 각 프레임 시각을 밀리초 단위로 유지한다.

## 실기 기록

M4 Pro 24GiB, macOS 27.3.1에서 흰 사각형이 있는 합성 영상을 사용했다. 모델의 실제 영상 처리 결과를 FFV1에서 원본과 비교한 뒤 VideoToolbox의 소프트웨어 대체를 금지하고 MP4로 인코딩했다. 모든 출력 파일을 끝까지 디코딩해 프레임 수와 오디오를 확인했다.

| 입력 | 실제 처리 | 매 프레임 마스크 안에서 바뀐 픽셀 | 마스크 밖 변경 | 프레임 시각 최대 오차 | MP4 |
|---|---|---:|---:|---:|---|
| 256×160, 22fps | 22프레임, 외부 모델 폴더 | 2,560 / 2,560 | 0 | 0ms | H.264 + AAC, 22프레임 |
| 640×384, 24000/1001fps | 80~1,090ms 구간, 두 구간 연결 | 15,360 / 15,360 | 0 | 0ms | HEVC + AAC, 25프레임 |
| 512×512, 4fps | 4프레임, 짧은 입력과 누락 파일 복구 | 16,384 / 16,384 | 0 | 0ms | H.264 + AAC, 4프레임 |
| 320×192, 22fps | 22프레임, 사각형 두 개와 원본 대조 | 2,304 / 2,304 | 0 | 0ms | H.264 + AAC, 22프레임 |

네 시험 모두 마스크 안에서 완전히 검은 픽셀은 없었다. 첫 번째와 세 번째 입력은 각각 약 43초와 90초가 걸렸다. 모델 준비 시간이 포함된 단일 실행 측정이며 처리량 기준으로 사용하기 어렵다. 512×512 시험에서는 누락된 설정 3개와 손상된 설정 1개를 다시 받았다. 메모리 부족이 발생했던 640×384 입력은 공간 어텐션을 나눈 뒤 두 구간 모두 완료했다. 큰 영상의 세부 복원, 장시간 사용, 구간 경계의 깜빡임과 체감 화질은 추가 평가가 필요하다.

네 번째 시험에서는 FFmpeg의 `testsrc2`에 흰색 사각형 두 개를 덮었다. 왼쪽 위 좌표와 크기는 각각 (24, 48) 64×24와 (200, 96) 32×24다. 가리기 전 원본과 마스크 내부를 비교한 평균 절대 오차는 8비트 RGB 기준 148.44에서 60.50으로 59.2% 줄었다. 22프레임 모두 오차가 줄었지만 경계의 색 번짐과 일부 어두운 부분은 남았다. 단일 합성 도안에서 측정한 수치다. 확산 모델이 실행마다 노이즈를 새로 생성하므로 같은 영상을 반복 처리해도 마스크 안의 결과가 달라질 수 있다.

다른 시험에서 구체 세 개를 렌더링한 정물 영상이 SD 1.5 안전 검사에 걸렸다. 거부된 프레임을 교체하는 과정에서 PIL 이미지의 `shape`를 찾던 오류를 고쳤다. 같은 입력으로 다시 검사해 거부 사유를 표시하고 중간 파일을 남기지 않는 동작을 확인했다. 이 사례는 위 4건의 내보내기 결과에서 제외했다.

위 표는 엔진 실행과 하드웨어 내보내기를 독립 검증한 결과다. DMG 안의 실행기로도 22프레임 추론, 비공개 취소 및 임시 폴더 정리를 확인했다. 앱 설정 화면에서는 설치 전 라이선스 안내와 미동의 시의 차단을 확인했다. 새 엔진의 설치 동의 및 앱 대기열을 통한 내보내기는 이 표에 포함하지 않았다.

### 재현

모델이 없어도 Mac 실행기의 경로 검사, 다운로드 제한, 마스크 합성, 구간 처리와 취소를 검사할 수 있다. 일반 개발 환경에 NumPy와 Pillow가 필요하다.

```sh
python -B -m unittest discover -s engines/sdk -p 'test_apple_diffueraser*.py'
uv lock --check --project engines/watermark-diffueraser/macos-arm64
```

설치부터 비공개 작업과 H.264 내보내기까지 검사할 때는 [실기 명령 및 동의 조건](MACOS.md#apple-silicon-실기)을 따른다. `macos_diffueraser`는 격리된 환경에 엔진을 설치하고 준비한 가중치를 사용한다.

### 기존 이미지 어댑터

Windows의 로컬 Diffusers 이미지 인페인팅과 Mac 영상 모델은 서로 다른 파일을 요구한다. 기존 [이미지 호환성 검사](../engines/watermark-diffueraser/macos-arm64/check_inpaint.py)는 소스 트리에서만 별도로 실행한다. 미학습 모델을 사용하는 이 검사는 Mac 앱에서 제공하는 영상 복원 경로와 분리돼 있다. 앱은 관리 소스가 없거나 가중치가 맞지 않으면 오류를 표시한다.
