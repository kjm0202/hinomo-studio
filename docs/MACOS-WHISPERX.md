# Apple Silicon용 WhisperX 실험 경로

**실제 앱 창에서 WhisperX로 일본어 자막을 생성하고 MP4와 별도 SRT로 내보냈다.** M4 Pro 24GB, macOS 27.3.1 arm64에서 MPS 전사와 정렬을 확인했다. 한 건의 합성 음성을 사용했으므로 실제 대화의 인식률이나 단어별 타임스탬프 정확도는 평가하지 않았다.

## 다국어 음성 인식

작업대의 원본 언어를 `auto`로 두면 large-v3가 오디오 앞부분에서 언어를 한 번 감지한다. 여러 언어가 섞인 영상에는 주된 언어의 코드를 직접 지정할 수 있다. 자막 데이터에는 감지한 코드를 기록한다.

- 일본어는 아래의 Wav2Vec2 정렬과 문장 경계 보정을 적용한다.
- 다른 언어는 Silero가 찾은 음성 구간을 최대 30초로 묶되 1초가 넘는 무음이 있으면 나눈다. WhisperX에 로드된 large-v3로 각 묶음을 전사하고 단어별 시간 정보를 사용해 자막의 시작과 끝을 구한다. 각 묶음의 원래 위치를 더하고 선택 구간 길이로 제한한다. 언어별 정렬 모델을 추가로 받지 않는다.
- M4 Pro에서 약 4초의 합성 음성으로 영어·중국어 직접 지정, 한국어·일본어 자동 감지를 확인했다. 네 경우에 모두 예상 문구가 들어 있었고 자막 구간이 겹치거나 오디오 길이를 넘지 않았다. 이 검사는 긴 대화나 번역 품질을 평가하지 않는다.

37.25초짜리 영어 샘플은 0초, 16초, 33.5초에 같은 음성을 배치했다. 각 구간의 첫 자막이 0초, 15.970초, 33.506초에 시작했다. 31초부터 잘라서 인식했을 때 마지막 구간의 첫 자막은 잘라낸 영상의 2.498초에 시작했다.

## 번역과 이중 자막 검증

[번역과 이중 자막](MACOS.md#자막-생성-및-번역)은 음성 인식 후 앱의 공용 번역 단계에서 처리한다. 엔진에는 번역 키를 전달하지 않는다.

[실기 검사](../apps/desktop/src-tauri/tests/macos_mps.rs)의 `macos_multilingual_subtitles`는 영어 합성 음성을 자동 감지하고 앱의 HTTP 클라이언트로 로컬 모의 서버에 번역을 요청한다. TSPAN 2배 확대 후 AVPlayer에서 한국어 자막 두 개의 문구·표시 시각이 `.ko.srt`와 일치했다. `.dual.srt`에는 같은 시각에 한국어 번역문과 영어 원문이 차례로 들어갔다. 원본과 출력의 AAC 패킷 해시도 일치했다.

[작업 대기열 검사](../apps/desktop/src-tauri/src/runtime/tests/apple_subtitles.rs)는 원격 응답을 모의해 원격 번역, 로컬 재시도, 비공개 모드의 작업별 승인과 재사용 차단을 확인한다. 외부 서비스에 실제 자막이나 API 키를 보내지 않는다. 번역 품질과 각 서비스의 호환성은 별도 검증이 필요하다.

## 앱에서 내보낸 자막과 재생 결과

[엔진별 이용 조건에 동의하고 앱에서 Python 환경을 새로 설치](MACOS-MODELS.md)했다. 가중치는 사전 검증한 로컬 캐시를 재사용했다. ProPainterX → [Lada](MACOS-LADA.md) 영상 처리와 WhisperX를 함께 선택하고 **MP4에 자막 트랙 포함**을 켰다. 160×96, 2fps, 5초 영상이 VideoToolbox 하드웨어 H.264로 저장됐다. 원본과 출력의 AAC 패킷 해시가 일치했다.

MP4의 일본어(`jpn`) `mov_text` 트랙은 하나였고 강제 표시 속성은 꺼져 있었다. [AVPlayer 재생 검사](../scripts/check-macos-subtitles.swift)로 두 문장이 실제로 표시되고 아래 SRT와 문구·시각이 일치하는지 확인했다. 로컬 기록은 `tmp/mac-port/logs/extra-pp-wx.log`다.

```srt
1
00:00:00,126 --> 00:00:02,631
今日はとても良い天気です。

2
00:00:02,631 --> 00:00:04,414
明日は東京に行きます。
```

이 예시는 초기 앱에서 자막 트랙과 SRT를 함께 내보낸 결과다. WhisperX가 문장의 끝 시각을 구할 때 다음 문장의 첫 글자까지 포함하는 문제를 수정했다. 정렬용 입력에만 시간 정보가 없는 공백을 넣어 두 문장을 구분한다. [Mac 어댑터](../engines/stt-whisperx/macos-arm64/whisperx_mps.py)의 `_JapaneseSentences.for_alignment`가 처리한다.

수정 후 같은 영상에서 영상 처리 단계를 모두 끄고 **작업 실행**을 눌렀다. 영어·한국어·중국어에서 SRT만 저장한다는 안내를 확인했고 두 미리보기 버튼은 모두 비활성화됐다. 출력 폴더에는 `.ja.srt` 하나만 생성됐다. 두 문장과 전체 시작·종료 시각은 그대로였고 문장 경계는 2.631초에서 2.470초로 바뀌었다. 영상 인코더를 사용할 수 없게 한 Rust 통합 검사에서도 같은 시각을 얻었다.

수정된 DMG의 앱 창에서 ProPainterX → Lada와 WhisperX를 다시 함께 실행했다. H.264 영상의 일본어 트랙을 SRT로 추출한 결과는 자막 단독 작업의 파일과 바이트 단위로 같았다. 두 문장의 구간은 0.126~2.470초와 2.470~4.414초였다. AVPlayer에서 렌더링한 자막과 원본 AAC 패킷 해시도 확인했다.

## 엔진 단독 검사와 Rust 통합 검사

macOS Kyoko로 합성한 4,593 ms 길이의 일본어 WAV를 [Python 어댑터](../engines/stt-whisperx/macos-arm64/whisperx_mps.py)의 [IPC 검사](../engines/stt-whisperx/macos-arm64/check_transcription.py)에 입력했다. 비공개·오프라인으로 실행했으며 음성을 업로드하지 않았다. 명시적인 CPU 요청은 거부됐고, MPS에서 Silero 음성 감지, large-v3 전사, 일본어 정렬이 완료됐다.

영어 Punkt를 사용한 초기 IPC 검사에서는 두 문장이 일본어 자막 한 구간(126–4,414 ms)으로 반환됐고 `--expect 東京` 검사가 통과했다. 일본어 문장 분리 규칙과 문장 끝 시각을 수정한 뒤에는 위와 같이 두 구간으로 나뉜다.

같은 음성을 5초짜리 합성 MP4에 넣어 TSPAN 2배 확대와 일본어 자막 생성을 함께 요청했다. [Rust 통합 검사](../apps/desktop/src-tauri/tests/macos_mps.rs)의 `macos_whisperx`에서 320×192 HEVC 10프레임과 원본 AAC 패킷의 해시 일치를 확인했다. **MP4에 자막 트랙 포함**을 켜면 강제 표시 속성이 없는 일본어 `mov_text` 트랙이 하나 생성됐다. 출력 영상에서 이 트랙을 다시 추출해 별도 SRT의 두 문장과 시작·종료 시각이 밀리초 단위까지 같은지 확인했다. 테스트용 가중치를 정리한 뒤에는 가중치가 준비되지 않은 상태로 표시됐다.

## 각 단계가 실행되는 위치

| 단계 | Mac에서 선택한 경로 | 확인할 점 |
|---|---|---|
| 음성 구간 감지 | [WhisperX의 Silero](https://github.com/m-bain/whisperX/blob/v3.8.6/whisperx/vads/silero.py)의 구간 분리·병합을 유지한다. 초기화 시 [Silero 6.3 패키지](https://github.com/snakers4/silero-vad/blob/v6.3/src/silero_vad/model.py)의 JIT 모델과 16 kHz 모노 오디오를 MPS로 옮긴다. | 기본 구현은 Torch Hub에서 코드를 불러오며 [JIT 로더의 기본 장치](https://github.com/snakers4/silero-vad/blob/v6.3/src/silero_vad/utils_vad.py#L240-L244)는 CPU다. Mac 어댑터는 각 호출의 입력과 출력이 MPS 텐서인지 확인한다. 실제 JIT 연산 지원은 아래 검사로 확인할 수 있다. |
| 전사 | [WhisperX 3.8.6](https://github.com/m-bain/whisperX/blob/v3.8.6/whisperx/asr.py)의 `load_model`에 로컬 [Systran large-v3](https://huggingface.co/Systran/faster-whisper-large-v3/tree/edaa852ec7e145841d8ffdb056a99866b5f0a478)와 준비한 Silero를 넘긴다. | [CTranslate2 4.9.5](https://opennmt.net/CTranslate2/hardware_support.html#apple-metal-performance-shaders)의 실험적 MPS 백엔드를 사용한다. CTranslate2의 `auto`는 CPU를 선택하므로 장치를 `mps`로 명시한다. 런타임의 실제 장치와 FP16 선택을 다시 확인한다. |
| 일본어 정렬 | [WhisperX의 align](https://github.com/m-bain/whisperX/blob/v3.8.6/whisperx/alignment.py)을 호출한다. 지정된 일본어 Wav2Vec2 모델의 [SFconvertbot 변환본](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-japanese/tree/2785e99ab97df77a32b5bd0ece5c9fa188a02f19)을 MPS에 올린다. | [원본 코드](https://github.com/m-bain/whisperX/blob/v3.8.6/whisperx/alignment.py#L235-L277)는 음향 모델 추론 뒤 점수를 CPU로 복사해 정렬 경로를 계산한다. 정렬 실패로 단어가 비어 있는 구간은 저장하지 않고 작업을 중단한다. |

PyAV 디코딩과 리샘플링, 음향 특성 추출, 구간 병합, 정렬 경로 계산, JSON 저장에는 CPU를 사용한다. WhisperX의 `FasterWhisperPipeline.device`는 이 환경에서 `cpu`로 표시된다. 전사 모델의 장치는 내부 CTranslate2 객체의 `pipeline.model.model.device`로 검사한다. 모델을 CPU로 전환해 재시도하는 경로는 없다. 앱에 반환하는 자막은 기존 `SubtitleTrack` 형식의 구간별 시작·종료 시간과 텍스트다.

## 실행 조건과 비공개 모드

- 엔진 실행 환경에서 `HINOMO_COMPUTE_BACKEND=apple_mps`, `PYTORCH_ENABLE_MPS_FALLBACK=0`을 사용한다. `device=mps`, `model_id=large-v3`, `compute_type=float16`, `vad_method=silero`, `diarize=false`로 제한한다. 요청의 `device=auto`도 MPS를 지정한다. 화자 분리와 pyannote VAD는 지원하지 않는다.
- [잠금 파일](../engines/stt-whisperx/macos-arm64/uv.lock)은 arm64용 Python 3.12 환경에 맞췄다. [WhisperX 안정판의 의존성](https://github.com/m-bain/whisperX/blob/v3.8.6/pyproject.toml)은 PyTorch와 torchaudio 2.8 계열을 요구한다. 다른 엔진과 가상환경을 공유하지 않는다.
- 모델 경로는 `$HINOMO_DATA_DIR/models/stt-whisperx`다. [파일 목록과 SHA-256](../engines/stt-whisperx/macos-arm64/weights.json)에 따라 `asr/`와 `ja/`의 파일 10개(약 4.36 GB)를 확인한다. `asr/model.bin`은 CTranslate2에서 직접 읽으며, 일본어 정렬 모델에는 safetensors만 사용한다. 두 폴더의 추가 파일과 심볼릭 링크는 거부한다.
- 비공개 모드, `allow_download=false`, `HINOMO_OFFLINE=1`에서는 누락이나 해시 불일치가 있으면 다운로드 없이 중단한다.

## 일본어 문장 분리

[WhisperX 원본](https://github.com/m-bain/whisperX/blob/v3.8.6/whisperx/alignment.py#L189-L196)은 일본어에서 영어 Punkt를 요청하며 로컬에 없으면 다운로드를 시도한다. Mac 어댑터는 정렬 중에만 `alignment.nltk_load`를 교체하고 예외가 발생해도 원래 함수로 복원한다. NLTK 패키지는 WhisperX 의존성으로 유지한다. 별도 Punkt 데이터는 다운로드하거나 읽지 않는다.

문장 구간은 원문에서 `。！？!?`, 마침표와 줄바꿈을 기준으로 구한다. 연속된 감탄·물음표와 닫는 따옴표를 앞 문장에 붙인다. `第１．`, `3.14`, `……`, `...`와 `「本当？」と` 같은 표현은 중간에서 자르지 않는다. 이 규칙은 원문 문자 위치를 유지하며 문맥에 따른 모든 예외를 판별하지는 않는다.

## 설치 소스와 라이선스

[설치 명세](../engines/stt-whisperx/macos-arm64/pyproject.toml)와 잠금 파일은 PyPI 패키지를 지정한다. 모델 파일은 아래 Hugging Face 리비전과 SHA-256으로 고정한다. [macOS 고지](../THIRD-PARTY-NOTICES-macOS.md)에도 출처와 라이선스를 기록했다.

| 구성 요소 | 출처와 라이선스 |
|---|---|
| WhisperX | Max Bain의 [WhisperX 3.8.6](https://pypi.org/project/whisperx/3.8.6/)은 [BSD-2-Clause](https://github.com/m-bain/whisperX/blob/v3.8.6/LICENSE)다. |
| 전사 | [SYSTRAN large-v3 변환본](https://huggingface.co/Systran/faster-whisper-large-v3/tree/edaa852ec7e145841d8ffdb056a99866b5f0a478)은 MIT를 명시한다. [OpenAI Whisper 저장소](https://github.com/openai/whisper#license)는 코드와 가중치에 MIT를 명시하며, [OpenAI의 Hugging Face 원본 카드](https://huggingface.co/openai/whisper-large-v3)는 Apache-2.0을 표시한다. 설치되는 파일은 SYSTRAN의 변환본이다. [faster-whisper 1.2.1](https://github.com/SYSTRAN/faster-whisper/blob/v1.2.1/LICENSE)과 [CTranslate2 4.9.5](https://github.com/OpenNMT/CTranslate2/blob/v4.9.5/LICENSE)는 MIT다. |
| 음성 감지 | Silero Team의 [Silero VAD 6.3](https://pypi.org/project/silero-vad/6.3/)에 포함된 JIT 모델을 사용한다. [MIT](https://github.com/snakers4/silero-vad/blob/v6.3/LICENSE)다. |
| 일본어 정렬 | Jonatas Grosman이 [Facebook XLSR-53](https://huggingface.co/facebook/wav2vec2-large-xlsr-53)을 일본어로 미세 조정한 [모델 카드](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-japanese/raw/2785e99ab97df77a32b5bd0ece5c9fa188a02f19/README.md)는 Apache-2.0을 명시한다. 같은 저장소의 [safetensors 변환본](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-japanese/tree/2785e99ab97df77a32b5bd0ece5c9fa188a02f19)을 사용한다. |

## 검증 방법

저장소 루트에서 다음 검사를 수행했다. 단위 테스트는 PyAV·NumPy로 합성 PCM을 자르고 모델 대역으로 장치 선택, 파일 검증, 오프라인 동작, 정렬과 취소를 검사한다.

```sh
uv lock --check --offline --project engines/stt-whisperx/macos-arm64
python -B -m unittest discover -s engines/stt-whisperx/macos-arm64 -p 'test_whisperx_mps.py'
```

추가로 M4 Pro에서 잠금 파일대로 설치한 환경의 WhisperX와 CTranslate2를 불러왔다. PyTorch는 MPS 사용 가능 상태였고 CTranslate2는 MPS의 FP16 지원을 보고했다. 추론 모델을 대역으로 교체해 `whisperx.load_model`을 호출했을 때 CTranslate2 생성자에 `mps`와 `float16`이 전달됐다. 일본어 모델의 설정 파일을 읽은 `Wav2Vec2Processor`는 어휘 2,341개를 인식했다. 이 과정에서 Python의 네트워크 감사 훅이 기록한 연결 시도는 없었다.

이 환경에서는 pyannote가 선택적 디코더인 TorchCodec에 필요한 FFmpeg 공유 라이브러리를 찾지 못했다는 경고가 발생했다. Mac 어댑터는 PyAV로 디코딩한 배열을 전달하므로 pyannote의 파일 디코더를 호출하지 않는다.

전원을 연결하고 엔진 의존성이 설치된 환경에서 아래 명령으로 **Silero만 실기 검사**할 수 있다. 패키지에 포함된 JIT에 길이 512인 무음 샘플 묶음 3개를 연속으로 보낸다. 외부 모델이나 미디어가 필요 없다.

```sh
HINOMO_COMPUTE_BACKEND=apple_mps PYTORCH_ENABLE_MPS_FALLBACK=0 OMP_NUM_THREADS=1 \
  python -B engines/stt-whisperx/macos-arm64/check_vad.py
```

로컬 모델을 준비한 뒤 엔진 환경의 Python으로 전체 IPC 검사를 실행한다. `sample.wav`는 실제 일본어 PCM WAV 경로로 바꾼다. `--expect`는 선택 사항이며 여러 번 지정할 수 있다. `--clip-ms 시작 끝`을 더하면 해당 구간을 추출하고 자막 시간을 구간 시작 기준으로 검사한다.

```sh
export HINOMO_DATA_DIR="${HINOMO_DATA_DIR:-$HOME/Library/Application Support/io.hinomo.studio}"
OMP_NUM_THREADS=1 "$HINOMO_DATA_DIR/engines-env/envs/stt-whisperx/.venv/bin/python" \
  -B engines/stt-whisperx/macos-arm64/check_transcription.py \
  sample.wav "$HINOMO_DATA_DIR/models/stt-whisperx" --expect 東京
```

영어 음성은 `--language en --expect Boston`처럼 검사한다. 한국어 자동 감지는 `--auto --language ko --expect 서울`처럼 예상 언어를 지정한다. 검사기는 CPU 요청 거부, MPS 완료 이벤트, 자막 언어·형식과 시간 범위를 확인한다. 화면에는 자막 원문을 제외한 시간 구간과 일치 개수 등을 출력한다. 실제 앱에서의 작업 취소와 파일 정리는 별도 확인이 필요하다.

Rust 통합 검사는 [Apple Silicon 실기 검사](MACOS.md#apple-silicon-실기)의 준비 조건과 macOS Kyoko 음성이 필요하다. 로컬 가중치를 사용하려면 WhisperX와 TSPAN 2배 모델이 있는 `models` 폴더의 절대 경로를 `HINOMO_TEST_MODELS_DIR`에 지정한다. 엔진 설치에는 네트워크가 필요할 수 있다. 이미 내보낸 영상만 확인할 때는 두 번째 명령의 파일명을 해당 MP4와 SRT로 바꿔 실행한다.

```sh
cargo test -p hinomo-desktop --locked --test macos_mps -- \
  --ignored --exact macos_whisperx --test-threads=1 --nocapture
xcrun swift scripts/check-macos-subtitles.swift video.mp4 video.ja.srt
```
