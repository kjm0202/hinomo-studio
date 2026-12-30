# SeedVR2 3B·7B의 Apple Silicon 실행 경로

**앱에서 3B 모델로 무음 영상 2프레임과 AAC가 있는 영상 5프레임을 각각 2배 확대해 HEVC로 내보냈다.** M4 Pro 24GB, macOS 27.3.1 arm64에서 확인한 결과다. 7B는 앱에서 선택할 수 있는 실험 옵션이다. 이 장비에서는 7B 가중치를 사용한 추론을 실행하지 않았다. 확대 화질과 시간적 일관성, 장시간 실행 시 메모리 사용량은 별도 검증이 필요하다.

## 7B 실험 옵션

1. **엔진 설정**에서 **SeedVR2 7B FP16**을 설치하고 작업대의 **영상 확대**에서 선택한다. 기존 기본값은 TSPAN이다.
2. 앱은 기종과 무관하게 물리 통합 메모리가 32GiB 이상이면 7B를 활성화한다. 통합 메모리를 확인할 수 없거나 용량이 작으면 목록에 이유를 표시하고 설치·미리보기·실행을 차단한다. 이미 설치한 환경과 캐시는 정리할 수 있다.
3. 32GiB는 모델 파일 크기와 변환 시 필요한 여유 공간을 고려한 앱의 실험 기준이다. 해상도와 다른 앱의 메모리 사용량에 따라 실패할 수 있다. 저해상도 영상의 짧은 구간에서 먼저 시험한다.

7B용 잠금 파일로 구성한 환경에서 PyTorch MPS 연산과 128×128 한 프레임의 모의 확대를 검사했다. 256×256 FFV1 출력, 오프라인 모델 누락 처리와 FP8·블록 교체 거부를 확인했다. 앱의 활성화 경계는 메모리 용량을 모의해 검사했고 24GiB Mac에서는 다운로드 전 차단을 확인했다.

## 3B 실행 결과

**추가 앱 검사**에서 160×128, 5fps, 1초 입력을 320×256 HEVC로 내보냈다. 프레임을 한 장씩 처리했고 VAE 인코딩·디코딩 타일 크기는 128, 겹침은 32였다. FFmpeg와 AVFoundation에서 5프레임을 디코딩했다. 영상은 0초부터 0.2초 간격으로 서로 다른 5프레임이었고, 원본과 출력의 AAC 패킷 SHA-256이 같았다. 별도로 아래 2fps 입력의 분할 비교에서 0초와 0.5초에 두 쌍만 표시되고 임시 작업 폴더가 정리됐다.

**앱 창**에서 [이용 조건에 동의하고 엔진 환경을 새로 설치](MACOS-MODELS.md)했다. 사전 검증한 FP16 가중치를 재사용했다. 무음 입력(2fps, 1초)을 MPS로 2배 확대하고 VideoToolbox 하드웨어 HEVC(`hvc1`)로 저장했다. FFmpeg와 AVFoundation에서 두 프레임을 모두 디코딩했다. 0초와 0.5초의 프레임을 비교하니 65,536픽셀 중 63,028개가 달랐다. 로컬 기록은 `tmp/mac-port/logs/extra-seed.log`와 `extra-frame-compare.log`다.

**엔진 단독 IPC**는 비공개·오프라인 모드에서 다운로드와 CPU 자동 대체를 끄고 64×64 한 프레임을 처리했다. FP16 가중치를 불러와 MPS에서 DiT를 BF16으로 변환했다. 가중치를 불러오는 동안 일시적으로 메모리 경고가 발생했으나 정상 상태로 회복했다. 로컬 실행 기록 `tmp/mac-port/logs/seed-3b-one.log`에서 VAE 인코딩, DiT 확대, VAE 디코딩, 후처리와 IPC `result`를 확인했다. 출력 MKV를 다시 디코딩해 FFV1 128×128 한 프레임을 확인했다.

**[Rust 통합 검사](../apps/desktop/src-tauri/tests/macos_mps.rs)**의 `macos_seedvr2_3b`는 앱의 관리 폴더에서 검증된 가중치 7,284,343,622바이트를 사용한다. 초기 비공개 작업은 128×128 한 프레임을 256×256 HEVC로 저장했다. 원본의 해시 보존, 출력의 해상도와 프레임 수 및 `hvc1` 태그, 모델 정리 후 별도로 넣은 파일의 보존을 검사했다. 현재 회귀 검사는 160×128, 5fps, 1초 영상에서 모든 프레임의 표시 시각과 AAC 패킷 해시도 원본과 대조한다.

## 가중치와 메모리

[NumZ 배포 파일](https://huggingface.co/numz/SeedVR2_comfyUI/tree/main)에서 두 모델 모두 FP16 DiT와 공통 FP16 VAE를 사용한다. 파일별 SHA-256은 [프로젝트 목록](../engines/sdk/upscale_weights.json) 및 [고정 원본의 모델 목록](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/blob/f7362118d67db1045f4374428a0f5c814c7d0b7a/src/utils/model_registry.py)과 대조했다.

| 엔진 | DiT 파일 | 공통 `ema_vae_fp16.safetensors` 포함 용량 |
|---|---|---|
| 3B | [seedvr2_ema_3b_fp16.safetensors](https://huggingface.co/numz/SeedVR2_comfyUI/blob/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/seedvr2_ema_3b_fp16.safetensors) | 6.78 GB + 501 MB, 약 6.78 GiB |
| 7B | [seedvr2_ema_7b_fp16.safetensors](https://huggingface.co/numz/SeedVR2_comfyUI/blob/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/seedvr2_ema_7b_fp16.safetensors) | 16.5 GB + 501 MB, 약 15.83 GiB |

표는 가중치 파일 크기다. 두 모델을 각각 실행하면 DiT와 VAE를 함께 캐시하고, 형 변환 중 임시 복사본과 연산 버퍼에도 메모리가 필요하다. [이 Mac의 Metal 권장 작업 크기](MACOS-PORT-PLAN.md)는 약 17.76 GiB다. 7B의 가중치를 뺀 차이가 약 1.93 GiB에 불과해 1프레임에서도 메모리가 부족할 수 있다. 실제 최대 사용량과 최소 사양은 측정 전이다.

[원본 CLI](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/blob/f7362118d67db1045f4374428a0f5c814c7d0b7a/inference_cli.py#L70-L76)는 Mac에서 불러올 때 기본적으로 MPS 할당 상한을 해제한다. [어댑터](../engines/sdk/seedvr2_runner.py)는 PyTorch를 불러오기 전에 해당 프로세스의 상한을 Metal 권장 크기의 100%, 메모리 회수를 시도하는 기준을 90%로 설정한다. [PyTorch MPS 메모리 설정](https://docs.pytorch.org/docs/2.14/mps_environment_variables.html)에 따라 이 값은 MPS 할당기에 적용된다. 운영체제와 다른 앱의 메모리 사용량은 별도로 고려해야 한다.

## 출처와 설치 경로

- [설치기](../crates/runtime/src/installer/sources.rs)는 NumZ와 AInVFX의 [고정 소스](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/tree/f7362118d67db1045f4374428a0f5c814c7d0b7a)를 사용한다. 기본 진입점은 `$HINOMO_DATA_DIR/sources/seedvr2/f7362118d67db1045f4374428a0f5c814c7d0b7a/inference_cli.py`다. 이 리비전의 [라이선스 원문](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/blob/f7362118d67db1045f4374428a0f5c814c7d0b7a/LICENSE)은 Apache 2.0이다.
- ByteDance Seed의 [원본 3B 모델 카드](https://huggingface.co/ByteDance-Seed/SeedVR2-3B/raw/37255ff8cccfb01071b87f635a5948ca8d53117c/README.md)와 [NumZ 변환본의 모델 메타데이터](https://huggingface.co/numz/SeedVR2_comfyUI/raw/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/README.md)는 Apache 2.0을 명시한다. [ByteDance Seed 라이선스 원문](https://github.com/ByteDance-Seed/SeedVR/blob/main/LICENSE)을 참고한다.
- 기본 폴더 `$HINOMO_DATA_DIR/models/upscale-seedvr2-3b/`에 표의 3B DiT와 [ema_vae_fp16.safetensors](https://huggingface.co/numz/SeedVR2_comfyUI/blob/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/ema_vae_fp16.safetensors)를 함께 둔다. [어댑터](../engines/sdk/seedvr2_runner.py)는 NumZ의 `main`에서 파일을 받아 [`seed-3b-fp16`의 SHA-256](../engines/sdk/upscale_weights.json)으로 내용을 고정한다. 두 해시는 [대조한 배포 리비전](https://huggingface.co/numz/SeedVR2_comfyUI/tree/09ced71023636e9bc8cdf9cdecfb2625d1e691e8)의 파일 정보와 일치한다.
- [ByteDance Seed 7B 모델 카드](https://huggingface.co/ByteDance-Seed/SeedVR2-7B)도 Apache 2.0을 명시한다. 7B는 3B와 원본 코드를 공유하고 모델은 `$HINOMO_DATA_DIR/models/upscale-seedvr2-7b/`에 따로 저장한다. [`seed-7b-fp16`](../engines/sdk/upscale_weights.json)에 기록한 DiT와 VAE의 크기는 합계 16,980,659,238바이트다.

## 처리 방식

- `HINOMO_COMPUTE_BACKEND=apple_mps`인 경우에만 Mac 설정을 적용한다. `device`는 `auto` 또는 `mps`다. MPS를 사용할 수 없거나 CPU 자동 폴백이 켜져 있으면 실행을 거부한다.
- `precision=fp16`은 파일 선택에 사용한다. 실제 Mac 연산은 [원본의 BF16 변환](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/blob/f7362118d67db1045f4374428a0f5c814c7d0b7a/src/optimization/compatibility.py#L683-L698)을 따른다. 원본은 가중치 읽기와 형 변환 과정에서 CPU 메모리를 일시적으로 사용할 수 있다. DiT·VAE 추론과 모델 캐시는 MPS를 선택한다.
- [Mac 앱](../crates/runtime/src/pipeline.rs)은 두 모델 모두 2배 확대, SDPA, 색상 보정 없음, 배치 1, VAE 인코딩·디코딩 타일 각각 128, 겹침 32, 블록 교체 0으로 고정한다. Python 어댑터는 5, 9처럼 4n+1을 만족하는 배치도 받지만 앱에서는 한 프레임씩 처리하므로 인접 프레임을 함께 고려하지 못한다.
- 가중치는 Hinomo에서 SHA-256을 확인하고 원본이 같은 파일을 찾는지 대조한다. 비공개·오프라인 작업은 로컬 파일만 사용한다. 원본의 자동 다운로드와 파일 인코딩을 거치지 않고 단일 장치 처리 함수에 RGB 배치를 넘긴다. 중간 영상은 FFV1 MKV다.

## 확인한 범위

- [설치기](../crates/runtime/src/installer/sources.rs)에 고정된 아카이브와 압축 해제 트리의 SHA-256을 확인했다. Python 3.12.16 arm64에서 [3B 잠금 파일](../engines/upscale-seedvr2-3b/macos-arm64/uv.lock)로 41개 패키지를 설치했다. [7B 잠금 파일](../engines/upscale-seedvr2-7b/macos-arm64/uv.lock)은 프로젝트 이름만 다르다.
- 실제 PyTorch 2.14.0으로 원본 CLI의 `--help`와 두 모델의 인자 파싱, MPS 선택 및 BF16 설정을 확인했다. PyAV와 OpenCV를 함께 불러오면 FFmpeg의 AVFoundation 클래스 두 개가 중복됐다는 경고가 발생했다. 원본에서 OmegaConf의 이전 API를 쓰는 경고도 발생했다. 두 검사 모두 정상 종료했다.
- [단위 검사](../engines/sdk/test_apple_seedvr2.py)는 모의 런타임으로 장치, 가중치 선택과 무결성, 비공개 모드 및 기존 CUDA 설정을 검사한다. 별도 IPC 검사에서는 48×32 영상 2프레임을 `dry_run_upscale`로 3B 2배, 7B 4배 확대해 FFV1 출력을 확인했다. 실제 가중치가 없는 비공개 요청은 두 모델 모두 `MODEL_MISSING`으로 끝났다.

## Rust 런타임에서 내보내기 재검사

[Apple Silicon 실기 검사](MACOS.md#apple-silicon-실기)의 준비 조건을 확인하고 `HINOMO_TEST_MODELS_DIR`에 준비한 `models` 폴더의 절대 경로를 지정한다. 엔진 환경과 소스 설치에는 네트워크가 필요할 수 있다. 메모리 사용량이 큰 다른 검사와 동시에 실행하지 않는다.

```sh
cargo test -p hinomo-desktop --locked --test macos_mps -- \
  --ignored --exact macos_seedvr2_3b --test-threads=1 --nocapture
```

7B는 위 명령에서 `macos_seedvr2_3b`를 `macos_seedvr2_7b`로 바꾼다. 이 검사는 32GiB 이상과 로컬 가중치 두 파일이 필요하다. 128×128, 1fps 영상 한 프레임의 HEVC 2배 출력과 원본 AAC 보존을 검사한다. 두 검사 모두 임시 저장 공간이 필요하다.

## 로컬 가중치로 엔진 단독 1프레임 검증하기

아래는 전원과 통풍, 여유 메모리를 확보한 뒤에 실행할 **실제 추론 검사**다. 저장소 루트에서 실행하며 FFmpeg, 3B 엔진용 Python과 이미 준비된 원본 및 가중치가 필요하다. 별도 데이터 폴더를 사용한다면 `HINOMO_DATA_DIR`을 해당 절대 경로로 지정한다. 7B 연구용 검사는 충분한 메모리와 별도로 준비한 7B 환경·가중치가 있어야 한다. 이 경우 `VARIANT=7b`와 실제 Python 경로를 지정한다.

입력 64×64 1프레임과 2배 확대를 택하면 출력은 128×128이다. 원본은 모델 입력을 16의 배수로 패딩한다. 이 예시에서는 VAE의 공간 축소율 8과 DiT의 2×2 패치가 적용되면 8×8 격자가 되고 VAE는 한 타일로 처리한다. 이 크기는 작은 검증용 입력으로 선정했으며 지원 가능한 최소 해상도는 확인하지 않았다.

```sh
export VARIANT=3b
export HINOMO_DATA_DIR="${HINOMO_DATA_DIR:-$HOME/Library/Application Support/io.hinomo.studio}"
export SEED_PY="$HINOMO_DATA_DIR/engines-env/envs/upscale-seedvr2-$VARIANT/.venv/bin/python"
export HINOMO_SEEDVR2_DIR="$HINOMO_DATA_DIR/sources/seedvr2/f7362118d67db1045f4374428a0f5c814c7d0b7a"
export SEED_WEIGHTS="$HINOMO_DATA_DIR/models/upscale-seedvr2-$VARIANT"
export HINOMO_COMPUTE_BACKEND=apple_mps PYTORCH_ENABLE_MPS_FALLBACK=0 OMP_NUM_THREADS=1
export HINOMO_OFFLINE=1 HF_HUB_OFFLINE=1 PYTHONDONTWRITEBYTECODE=1
nice -n 15 "$SEED_PY" -B - <<'PY'
import hashlib, json, os, subprocess, sys, tempfile
from pathlib import Path
import av

root = Path(os.environ["HINOMO_SEEDVR2_DIR"])
tree = hashlib.sha256()
for name in sorted(p.relative_to(root).as_posix() for p in root.rglob("*")):
    path = root / name
    if path.is_symlink():
        raise SystemExit("Unexpected link in SeedVR2 source")
    if path.is_file():
        tree.update(name.encode() + b"\0" + hashlib.sha256(path.read_bytes()).digest())
if tree.hexdigest() != "202fa61922e829a91cd4f57e3732059cccf9440da82d745c382241875e857dd3":
    raise SystemExit("Check the pinned NumZ source tree")
variant = os.environ["VARIANT"]
assert variant in ("3b", "7b")
engine = "upscale-seedvr2-" + variant
script = Path.cwd() / "engines" / engine / "entrypoint.py"
with tempfile.TemporaryDirectory() as tmp:
    source, output = (Path(tmp).resolve() / name for name in ("in.mkv", "out.mkv"))
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                    "testsrc2=size=64x64:rate=24", "-frames:v", "1", "-c:v", "ffv1", str(source)], check=True)
    params = dict(device="mps", precision="fp16", attention="sdpa", blocks_to_swap=0,
                  batch_size=1, scale=2, vae_encode_tile_size=128, vae_decode_tile_size=128,
                  vae_overlap=32, color_correction="none", model_path=os.environ["SEED_WEIGHTS"],
                  allow_download=False, dry_run_upscale=False)
    spec = dict(engine_id=engine, attempt=1, private_mode=True, source_media=str(source),
                output_path=str(output), params=params)
    run = dict(protocol_version="1", type="run", sequence=1, job_id="local", stage_id="upscale",
               attempt_id="one", spec=spec)
    proc = subprocess.run([sys.executable, "-B", str(script)], cwd=tmp,
                          input=json.dumps(run) + "\n", text=True, stdout=subprocess.PIPE)
    print(proc.stdout)
    proc.check_returncode()
    assert json.loads(proc.stdout.splitlines()[-1])["type"] == "result"
    with av.open(str(output)) as video:
        assert video.streams.video[0].codec_context.name == "ffv1"
        assert [(frame.width, frame.height) for frame in video.decode(video=0)] == [(128, 128)]
PY
```

검사가 성공하면 마지막 이벤트가 `result`이고 128×128 FFV1 한 프레임이 디코딩된다. 검증 후 임시 영상은 자동으로 삭제된다. 이 검사만으로 전체 앱의 내보내기나 장시간 처리를 검증할 수는 없다.
