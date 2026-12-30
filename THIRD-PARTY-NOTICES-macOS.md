# Hinomo Studio for macOS · Third-party notices

This supplement covers the Apple Silicon build of `hinomo-desktop` with `custom-protocol`. It accompanies [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), which contains the shared Rust license texts, frontend and font notices, SQLite attribution and the source link for `option-ext 0.2.0` under MPL-2.0. The Windows inventory and WebView2 notice apply to the Windows build.

| Scope | Count | Target |
|---|---:|---|
| Rust runtime | 216 external crates | `aarch64-apple-darwin`, normal dependencies excluding procedural macros and workspace crates |

The app includes adapters and installation manifests. Python environments and model weights are installed separately. FFmpeg and ffprobe are supplied separately by the user.

| Mac adapter | Upstream and model notices |
|---|---|
| kukkiri kiyo-v4 | [kukkiri v0.19.9](https://github.com/treehog2/kukkiri/releases/tag/v0.19.9) and the model terms linked from that release |
| kukkiri kiyo-ltx-v1.2 (experimental) | [kukkiri v0.19.9](https://github.com/treehog2/kukkiri/tree/22c3928ffd0562c3400c0b6467c95f126c0d35a0#license) (GPL-3.0-only with Apache-2.0 components) and the [pinned LTX-2 implementation](https://github.com/Lightricks/LTX-2/tree/f0f2f8607189c78a72420b2b63cb1975b5eca179). The LTX-2.x Community License applies to the kiyo-ltx weights. See the [external weight manifest](engines/mosaic-kukkiri-kiyo-ltx-v12/macos-arm64/weights.json). |
| LaMa | [simple-lama-inpainting](https://github.com/enesmsahin/simple-lama-inpainting) and its [Big LaMa weights](https://github.com/enesmsahin/simple-lama-inpainting/releases/tag/v0.1.0) |
| lada BasicVSR++ | The experimental Mac adapter runs [lada 0.11.1.dev0](https://github.com/ladaapp/lada/tree/20cb34a20a83c72c87a991d2c949032c70085b16) in a separate Python process. [Upstream](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/README.md#license) declares [AGPL-3.0](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/LICENSE.md) for its source and [v4-fast detection and generic v1.2 restoration weights](https://huggingface.co/ladaapp/lada/tree/bcf461d46d9a98981fc64b815df5178f42215cdf). [Ultralytics 8.4.4](https://github.com/ultralytics/ultralytics/blob/v8.4.4/LICENSE) uses AGPL-3.0. The [OpenMMLab BasicVSR++ network in lada](https://github.com/ladaapp/lada/blob/20cb34a20a83c72c87a991d2c949032c70085b16/lada/models/basicvsrpp/mmagic/basicvsr_plusplus_net.py#L1-L3) carries the SPDX expression `Apache-2.0 AND AGPL-3.0`. |
| DiffuEraser video (experimental) | [Pinned DiffuEraser code](https://github.com/lixiaowen-xw/DiffuEraser/tree/8e6f279ac7531e27ad1849c6f8dab5372a8597e7#license) (Apache-2.0 with separate third-party terms) uses [ProPainter](https://github.com/sczhou/ProPainter/blob/main/LICENSE) under the **non-commercial** S-Lab License 1.0. See [model requirements](docs/MACOS-DIFFUERASER.md). |
| ProPainterX | [Pinned ProPainterX source](https://github.com/Zarxrax/ProPainterX/tree/2db605d5e84c879ef2e7c69f4908d90795ee9b97). The S-Lab License 1.0 non-commercial restriction requires explicit opt-in. This adapter uses manual masks and RAFT. |
| FlashVSR+ Turbo | OpenImagingLab's [FlashVSR+ 0.1.0 source](https://github.com/OpenImagingLab/FlashVSR_Plus/tree/b515ffc6dba57fdc9ad84c66cadd87d05f27590a) includes the [prompt tensor](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/prompt_tensor/posi_prompt.pth) and declares [Apache-2.0](https://github.com/OpenImagingLab/FlashVSR_Plus/blob/b515ffc6dba57fdc9ad84c66cadd87d05f27590a/LICENSE). Ruchang Yao's [model repository](https://huggingface.co/ruchangyao/FlashVSR_plus/commit/1168fe35adad72cd7d4d51a0289591d6b0186f3e) declares Apache-2.0 for the [Turbo DiT](https://huggingface.co/ruchangyao/FlashVSR_plus/blob/1168fe35adad72cd7d4d51a0289591d6b0186f3e/turbo/dit.safetensors), [input projection](https://huggingface.co/ruchangyao/FlashVSR_plus/blob/1168fe35adad72cd7d4d51a0289591d6b0186f3e/turbo/lq_proj_in.safetensors) and [TCDecoder](https://huggingface.co/ruchangyao/FlashVSR_plus/blob/1168fe35adad72cd7d4d51a0289591d6b0186f3e/TCDecoder.ckpt). |
| SeedVR2 3B FP16 | The [NumZ and AInVFX runner](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/blob/f7362118d67db1045f4374428a0f5c814c7d0b7a/inference_cli.py) uses [Apache-2.0](https://github.com/numz/ComfyUI-SeedVR2_VideoUpscaler/blob/f7362118d67db1045f4374428a0f5c814c7d0b7a/LICENSE). [ByteDance Seed's original 3B model card](https://huggingface.co/ByteDance-Seed/SeedVR2-3B/raw/37255ff8cccfb01071b87f635a5948ca8d53117c/README.md) and [NumZ's model metadata](https://huggingface.co/numz/SeedVR2_comfyUI/raw/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/README.md) declare [Apache-2.0](https://github.com/ByteDance-Seed/SeedVR/blob/main/LICENSE). The adapter uses NumZ's [FP16 DiT](https://huggingface.co/numz/SeedVR2_comfyUI/blob/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/seedvr2_ema_3b_fp16.safetensors) and [FP16 VAE](https://huggingface.co/numz/SeedVR2_comfyUI/blob/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/ema_vae_fp16.safetensors). |
| SeedVR2 7B FP16 | Uses the same NumZ runner and FP16 VAE as 3B. The [ByteDance Seed 7B model card](https://huggingface.co/ByteDance-Seed/SeedVR2-7B) and [NumZ FP16 DiT](https://huggingface.co/numz/SeedVR2_comfyUI/blob/09ced71023636e9bc8cdf9cdecfb2625d1e691e8/seedvr2_ema_7b_fp16.safetensors) list Apache-2.0. The [weight manifest](engines/sdk/upscale_weights.json) pins both files by SHA-256. |
| TSPAN | [spandrel](https://github.com/chaiNNer-org/spandrel) and the TSPAN weights described in the shared notices |
| Kotoba-Whisper | [Kotoba-Whisper v2.0](https://huggingface.co/kotoba-tech/kotoba-whisper-v2.0/tree/7eb575277d18909a4af8a24e3ae8cce2e99794ae) and [Transformers](https://github.com/huggingface/transformers), both Apache-2.0. The Windows faster-whisper backend is separate. |
| WhisperX for Japanese | [Python environment](engines/stt-whisperx/macos-arm64/uv.lock), [verified external weights](engines/stt-whisperx/macos-arm64/weights.json) and [component notices](#whisperx-for-japanese). |

## DiffuEraser for video

The [Mac video adapter](engines/watermark-diffueraser/macos-arm64/video.py) loads the [DiffuEraser checkpoint](https://huggingface.co/lixiaowen/diffuEraser/tree/ad510dca07fa8e155d4bd8d002085bb8ec8f60e5), the [Stable Diffusion 1.5 base components](https://huggingface.co/stable-diffusion-v1-5/stable-diffusion-v1-5/tree/451f4fe16113bff5a5d2269ed5ad43b0592e9a14) (CreativeML OpenRAIL-M), the [Stability AI MSE VAE](https://huggingface.co/stabilityai/sd-vae-ft-mse) (MIT), [PCM 2-Step](https://huggingface.co/wangfuyun/PCM_Weights/tree/39560fead4ce00f94db3cb8e93dd8fba90ec0be6/sd15), and [ProPainter weights](https://github.com/sczhou/ProPainter/releases/tag/v0.1.0). Review the upstream terms before installation. The [manifest](engines/watermark-diffueraser/macos-arm64/weights.json) records the SHA-256 digest for every file. These assets are external to the app and disk image.

## WhisperX for Japanese

The [standalone engine check](docs/MACOS-WHISPERX.md) completed local transcription and alignment of one 4.593-second Japanese speech sample on Apple MPS. This check did not measure accuracy or exercise the Rust app or its native window.

| Component | Attribution and license |
|---|---|
| [WhisperX 3.8.6](https://pypi.org/project/whisperx/3.8.6/) | © 2024 Max Bain. [BSD-2-Clause](https://github.com/m-bain/whisperX/blob/v3.8.6/LICENSE). |
| Speech recognition | [faster-whisper 1.2.1](https://github.com/SYSTRAN/faster-whisper/blob/v1.2.1/LICENSE), © 2023 SYSTRAN, and [CTranslate2 4.9.5](https://github.com/OpenNMT/CTranslate2/blob/v4.9.5/LICENSE), © 2018– SYSTRAN and © 2019– The OpenNMT Authors, use MIT. |
| Whisper large-v3 weights | The adapter installs the [SYSTRAN CTranslate2 conversion](https://huggingface.co/Systran/faster-whisper-large-v3/tree/edaa852ec7e145841d8ffdb056a99866b5f0a478), which declares MIT. [OpenAI's Whisper repository](https://github.com/openai/whisper#license) identifies its code and weights as [MIT](https://github.com/openai/whisper/blob/main/LICENSE), © 2022 OpenAI. The [OpenAI large-v3 card on Hugging Face](https://huggingface.co/openai/whisper-large-v3) lists Apache-2.0. |
| [Silero VAD 6.3](https://pypi.org/project/silero-vad/6.3/) | © 2020–present Silero Team. The [MIT-licensed package](https://github.com/snakers4/silero-vad/blob/v6.3/LICENSE) includes the [JIT model](https://github.com/snakers4/silero-vad/blob/v6.3/src/silero_vad/model.py). |
| Japanese alignment weights | Jonatas Grosman's [Japanese Wav2Vec2 model](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-japanese/raw/2785e99ab97df77a32b5bd0ece5c9fa188a02f19/README.md) and its [Facebook XLSR-53 base model](https://huggingface.co/facebook/wav2vec2-large-xlsr-53) declare Apache-2.0. The adapter uses [SFconvertbot's conversion in the author's repository](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-japanese/tree/2785e99ab97df77a32b5bd0ece5c9fa188a02f19). |
| Alignment libraries | Hugging Face [Transformers 4.57.6](https://github.com/huggingface/transformers/blob/v4.57.6/LICENSE), [Safetensors 0.8.0](https://github.com/huggingface/safetensors/blob/v0.8.0/LICENSE) and [NLTK 3.10.4](https://pypi.org/project/nltk/3.10.4/) use Apache-2.0. The adapter splits Japanese sentences locally without installing NLTK Punkt data. |

## Runtime Inventory

| Declared licenses | Count | Packages |
|---|---:|---|
| 0BSD OR MIT OR Apache-2.0 | 1 | [adler2 2.0.1](https://crates.io/crates/adler2/2.0.1) |
| Apache-2.0 | 2 | [sync_wrapper 1.0.3](https://crates.io/crates/sync_wrapper/1.0.3), [tao 0.38.0](https://crates.io/crates/tao/0.38.0) |
| Apache-2.0 AND ISC | 1 | [ring 0.17.14](https://crates.io/crates/ring/0.17.14) |
| Apache-2.0 AND MIT | 1 | [dpi 0.1.2](https://crates.io/crates/dpi/0.1.2) |
| Apache-2.0 OR BSL-1.0 | 1 | [ryu 1.0.23](https://crates.io/crates/ryu/1.0.23) |
| Apache-2.0 OR ISC OR MIT | 2 | [hyper-rustls 0.27.11](https://crates.io/crates/hyper-rustls/0.27.11), [rustls 0.23.49](https://crates.io/crates/rustls/0.23.49) |
| Apache-2.0 OR MIT | 23 | [atomic-waker 1.1.2](https://crates.io/crates/atomic-waker/1.1.2), [ctor 1.0.15](https://crates.io/crates/ctor/1.0.15), [ed25519 2.2.3](https://crates.io/crates/ed25519/2.2.3), [equivalent 1.0.3](https://crates.io/crates/equivalent/1.0.3), [fastrand 2.5.0](https://crates.io/crates/fastrand/2.5.0), [fnv 1.0.7](https://crates.io/crates/fnv/1.0.7), [idna_adapter 1.2.2](https://crates.io/crates/idna_adapter/1.2.2), [indexmap 2.15.0](https://crates.io/crates/indexmap/2.15.0), [muda 0.22.3](https://crates.io/crates/muda/0.22.3), [pin-project-lite 0.2.19](https://crates.io/crates/pin-project-lite/0.2.19), [signature 2.2.0](https://crates.io/crates/signature/2.2.0), [tauri 2.13.1](https://crates.io/crates/tauri/2.13.1), [tauri-plugin-dialog 2.9.0](https://crates.io/crates/tauri-plugin-dialog/2.9.0), [tauri-plugin-fs 2.8.0](https://crates.io/crates/tauri-plugin-fs/2.8.0), [tauri-runtime 2.13.1](https://crates.io/crates/tauri-runtime/2.13.1), [tauri-runtime-wry 2.14.0](https://crates.io/crates/tauri-runtime-wry/2.14.0), [tauri-utils 2.11.1](https://crates.io/crates/tauri-utils/2.11.1), [utf8_iter 1.1.0](https://crates.io/crates/utf8_iter/1.1.0), [utf_types 1.0.0](https://crates.io/crates/utf_types/1.0.0), [uuid 1.30.0](https://crates.io/crates/uuid/1.30.0), [window-vibrancy 0.8.1](https://crates.io/crates/window-vibrancy/0.8.1), [wry 0.58.2](https://crates.io/crates/wry/0.58.2), [zeroize 1.9.2](https://crates.io/crates/zeroize/1.9.2) |
| Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 1 | [rustix 1.1.7](https://crates.io/crates/rustix/1.1.7) |
| BSD-2-Clause OR Apache-2.0 OR MIT | 1 | [zerocopy 0.8.66](https://crates.io/crates/zerocopy/0.8.66) |
| BSD-3-Clause | 5 | [alloc-no-stdlib 3.0.0](https://crates.io/crates/alloc-no-stdlib/3.0.0), [alloc-stdlib 0.3.0](https://crates.io/crates/alloc-stdlib/0.3.0), [curve25519-dalek 4.1.4](https://crates.io/crates/curve25519-dalek/4.1.4), [ed25519-dalek 2.2.0](https://crates.io/crates/ed25519-dalek/2.2.0), [subtle 2.6.1](https://crates.io/crates/subtle/2.6.1) |
| BSD-3-Clause AND MIT | 1 | [brotli 9.1.6](https://crates.io/crates/brotli/9.1.6) |
| BSD-3-Clause OR MIT | 1 | [brotli-decompressor 6.4.2](https://crates.io/crates/brotli-decompressor/6.4.2) |
| CC0-1.0 OR MIT-0 OR Apache-2.0 | 2 | [constant_time_eq 0.6.2](https://crates.io/crates/constant_time_eq/0.6.2), [dunce 1.0.5](https://crates.io/crates/dunce/1.0.5) |
| CDLA-Permissive-2.0 | 1 | [webpki-roots 1.0.12](https://crates.io/crates/webpki-roots/1.0.12) |
| ISC | 2 | [rustls-webpki 0.103.17](https://crates.io/crates/rustls-webpki/0.103.17), [untrusted 0.9.0](https://crates.io/crates/untrusted/0.9.0) |
| MIT | 38 | [block2 0.6.2](https://crates.io/crates/block2/0.6.2), [bytes 1.12.2](https://crates.io/crates/bytes/1.12.2), [cfb 0.14.0](https://crates.io/crates/cfb/0.14.0), [generic-array 0.14.7](https://crates.io/crates/generic-array/0.14.7), [http-body 1.1.0](https://crates.io/crates/http-body/1.1.0), [http-body-util 0.1.5](https://crates.io/crates/http-body-util/0.1.5), [hyper 1.13.1](https://crates.io/crates/hyper/1.13.1), [hyper-util 0.1.22](https://crates.io/crates/hyper-util/0.1.22), [infer 0.22.0](https://crates.io/crates/infer/0.22.0), [libsqlite3-sys 0.30.1](https://crates.io/crates/libsqlite3-sys/0.30.1), [mio 1.2.6](https://crates.io/crates/mio/1.2.6), [nix 0.32.0](https://crates.io/crates/nix/0.32.0), [objc2 0.6.5](https://crates.io/crates/objc2/0.6.5), [objc2-encode 4.1.0](https://crates.io/crates/objc2-encode/4.1.0), [objc2-foundation 0.3.2](https://crates.io/crates/objc2-foundation/0.3.2), [phf 0.14.0](https://crates.io/crates/phf/0.14.0), [phf_shared 0.14.0](https://crates.io/crates/phf_shared/0.14.0), [plist 1.11.0](https://crates.io/crates/plist/1.11.0), [quick-xml 0.42.0](https://crates.io/crates/quick-xml/0.42.0), [rfd 0.18.0](https://crates.io/crates/rfd/0.18.0), [rusqlite 0.32.1](https://crates.io/crates/rusqlite/0.32.1), [simd-adler32 0.3.10](https://crates.io/crates/simd-adler32/0.3.10), [slab 0.4.12](https://crates.io/crates/slab/0.4.12), [tokio 1.55.0](https://crates.io/crates/tokio/1.55.0), [tokio-util 0.7.20](https://crates.io/crates/tokio-util/0.7.20), [tower 0.5.3](https://crates.io/crates/tower/0.5.3), [tower-http 0.6.11](https://crates.io/crates/tower-http/0.6.11), [tower-layer 0.3.3](https://crates.io/crates/tower-layer/0.3.3), [tower-service 0.3.3](https://crates.io/crates/tower-service/0.3.3), [tracing 0.1.45](https://crates.io/crates/tracing/0.1.45), [tracing-core 0.1.37](https://crates.io/crates/tracing-core/0.1.37), [try-lock 0.2.5](https://crates.io/crates/try-lock/0.2.5), [urlpattern 0.6.0](https://crates.io/crates/urlpattern/0.6.0), [want 0.3.2](https://crates.io/crates/want/0.3.2), [winnow 0.7.15](https://crates.io/crates/winnow/0.7.15), [winnow 1.0.5](https://crates.io/crates/winnow/1.0.5), [zip 9.10.0](https://crates.io/crates/zip/9.10.0), [zmij 1.0.23](https://crates.io/crates/zmij/1.0.23) |
| MIT OR Apache-2.0 | 102 | [ahash 0.8.17](https://crates.io/crates/ahash/0.8.17), [anyhow 1.0.105](https://crates.io/crates/anyhow/1.0.105), [base64 0.22.1](https://crates.io/crates/base64/0.22.1), [base64 0.23.1](https://crates.io/crates/base64/0.23.1), [bitflags 2.13.2](https://crates.io/crates/bitflags/2.13.2), [block-buffer 0.10.4](https://crates.io/crates/block-buffer/0.10.4), [cfg-if 1.0.5](https://crates.io/crates/cfg-if/1.0.5), [cookie 0.18.4](https://crates.io/crates/cookie/0.18.4), [core-foundation 0.10.1](https://crates.io/crates/core-foundation/0.10.1), [core-foundation-sys 0.8.7](https://crates.io/crates/core-foundation-sys/0.8.7), [core-graphics 0.25.0](https://crates.io/crates/core-graphics/0.25.0), [core-graphics-types 0.2.0](https://crates.io/crates/core-graphics-types/0.2.0), [cpufeatures 0.2.17](https://crates.io/crates/cpufeatures/0.2.17), [crc32fast 1.5.6](https://crates.io/crates/crc32fast/1.5.6), [crossbeam-channel 0.5.17](https://crates.io/crates/crossbeam-channel/0.5.17), [crossbeam-utils 0.8.23](https://crates.io/crates/crossbeam-utils/0.8.23), [crypto-common 0.1.7](https://crates.io/crates/crypto-common/0.1.7), [deranged 0.5.9](https://crates.io/crates/deranged/0.5.9), [digest 0.10.7](https://crates.io/crates/digest/0.10.7), [dirs 7.0.0](https://crates.io/crates/dirs/7.0.0), [dirs-sys 0.5.0](https://crates.io/crates/dirs-sys/0.5.0), [embed_plist 1.2.2](https://crates.io/crates/embed_plist/1.2.2), [erased-serde 0.4.12](https://crates.io/crates/erased-serde/0.4.12), [errno 0.3.15](https://crates.io/crates/errno/0.3.15), [fallible-iterator 0.3.0](https://crates.io/crates/fallible-iterator/0.3.0), [fallible-streaming-iterator 0.1.9](https://crates.io/crates/fallible-streaming-iterator/0.1.9), [fdeflate 0.3.7](https://crates.io/crates/fdeflate/0.3.7), [flate2 1.1.11](https://crates.io/crates/flate2/1.1.11), [foreign-types 0.5.0](https://crates.io/crates/foreign-types/0.5.0), [foreign-types-shared 0.3.1](https://crates.io/crates/foreign-types-shared/0.3.1), [form_urlencoded 1.2.3](https://crates.io/crates/form_urlencoded/1.2.3), [fs2 0.4.3](https://crates.io/crates/fs2/0.4.3), [futures-channel 0.3.34](https://crates.io/crates/futures-channel/0.3.34), [futures-core 0.3.34](https://crates.io/crates/futures-core/0.3.34), [futures-sink 0.3.34](https://crates.io/crates/futures-sink/0.3.34), [futures-task 0.3.34](https://crates.io/crates/futures-task/0.3.34), [futures-util 0.3.34](https://crates.io/crates/futures-util/0.3.34), [getrandom 0.2.17](https://crates.io/crates/getrandom/0.2.17), [getrandom 0.3.4](https://crates.io/crates/getrandom/0.3.4), [getrandom 0.4.4](https://crates.io/crates/getrandom/0.4.4), [glob 0.3.4](https://crates.io/crates/glob/0.3.4), [hashbrown 0.14.5](https://crates.io/crates/hashbrown/0.14.5), [hashbrown 0.17.2](https://crates.io/crates/hashbrown/0.17.2), [hashlink 0.9.1](https://crates.io/crates/hashlink/0.9.1), [http 1.6.0](https://crates.io/crates/http/1.6.0), [httparse 1.10.1](https://crates.io/crates/httparse/1.10.1), [idna 1.1.0](https://crates.io/crates/idna/1.1.0), [ipnet 2.12.3](https://crates.io/crates/ipnet/2.12.3), [itoa 1.0.19](https://crates.io/crates/itoa/1.0.19), [json-patch 5.0.0](https://crates.io/crates/json-patch/5.0.0), [jsonptr 0.8.2](https://crates.io/crates/jsonptr/0.8.2), [keyboard-types 0.8.3](https://crates.io/crates/keyboard-types/0.8.3), [keyring 3.6.3](https://crates.io/crates/keyring/3.6.3), [libc 0.2.192](https://crates.io/crates/libc/0.2.192), [log 0.4.35](https://crates.io/crates/log/0.4.35), [mime 0.3.18](https://crates.io/crates/mime/0.3.18), [num-conv 0.2.2](https://crates.io/crates/num-conv/0.2.2), [once_cell 1.21.4](https://crates.io/crates/once_cell/1.21.4), [percent-encoding 2.3.2](https://crates.io/crates/percent-encoding/2.3.2), [png 0.18.1](https://crates.io/crates/png/0.18.1), [powerfmt 0.2.1](https://crates.io/crates/powerfmt/0.2.1), [regex 1.13.2](https://crates.io/crates/regex/1.13.2), [regex-automata 0.4.19](https://crates.io/crates/regex-automata/0.4.19), [regex-syntax 0.8.12](https://crates.io/crates/regex-syntax/0.8.12), [reqwest 0.12.28](https://crates.io/crates/reqwest/0.12.28), [rustls-pki-types 1.16.0](https://crates.io/crates/rustls-pki-types/1.16.0), [security-framework 3.7.0](https://crates.io/crates/security-framework/3.7.0), [security-framework-sys 2.17.0](https://crates.io/crates/security-framework-sys/2.17.0), [semver 1.0.28](https://crates.io/crates/semver/1.0.28), [serde 1.0.230](https://crates.io/crates/serde/1.0.230), [serde-untagged 0.1.9](https://crates.io/crates/serde-untagged/0.1.9), [serde_core 1.0.230](https://crates.io/crates/serde_core/1.0.230), [serde_json 1.0.157](https://crates.io/crates/serde_json/1.0.157), [serde_spanned 0.6.9](https://crates.io/crates/serde_spanned/0.6.9), [serde_spanned 1.1.3](https://crates.io/crates/serde_spanned/1.1.3), [serde_urlencoded 0.7.1](https://crates.io/crates/serde_urlencoded/0.7.1), [serde_with 3.25.0](https://crates.io/crates/serde_with/3.25.0), [serialize-to-javascript 0.1.2](https://crates.io/crates/serialize-to-javascript/0.1.2), [sha2 0.10.9](https://crates.io/crates/sha2/0.10.9), [signal-hook-registry 1.4.9](https://crates.io/crates/signal-hook-registry/1.4.9), [siphasher 1.0.6](https://crates.io/crates/siphasher/1.0.6), [smallvec 1.16.7](https://crates.io/crates/smallvec/1.16.7), [socket2 0.6.7](https://crates.io/crates/socket2/0.6.7), [stable_deref_trait 1.2.1](https://crates.io/crates/stable_deref_trait/1.2.1), [tempfile 3.27.0](https://crates.io/crates/tempfile/3.27.0), [thiserror 2.0.21](https://crates.io/crates/thiserror/2.0.21), [time 0.3.55](https://crates.io/crates/time/0.3.55), [time-core 0.1.9](https://crates.io/crates/time-core/0.1.9), [tokio-rustls 0.26.6](https://crates.io/crates/tokio-rustls/0.26.6), [toml 0.8.23](https://crates.io/crates/toml/0.8.23), [toml 1.2.3+spec-1.1.0](https://crates.io/crates/toml/1.2.3+spec-1.1.0), [toml_datetime 0.6.11](https://crates.io/crates/toml_datetime/0.6.11), [toml_datetime 1.1.3+spec-1.1.0](https://crates.io/crates/toml_datetime/1.1.3+spec-1.1.0), [toml_edit 0.22.27](https://crates.io/crates/toml_edit/0.22.27), [toml_parser 1.1.7+spec-1.1.0](https://crates.io/crates/toml_parser/1.1.7+spec-1.1.0), [toml_write 0.1.2](https://crates.io/crates/toml_write/0.1.2), [toml_writer 1.2.0+spec-1.1.0](https://crates.io/crates/toml_writer/1.2.0+spec-1.1.0), [typed-path 0.13.0](https://crates.io/crates/typed-path/0.13.0), [typeid 1.0.3](https://crates.io/crates/typeid/1.0.3), [typenum 1.20.1](https://crates.io/crates/typenum/1.20.1), [url 2.5.9](https://crates.io/crates/url/2.5.9), [web-time 1.1.0](https://crates.io/crates/web-time/1.1.0) |
| MIT OR Apache-2.0 OR Zlib | 1 | [raw-window-handle 0.6.2](https://crates.io/crates/raw-window-handle/0.6.2) |
| MIT OR Zlib OR Apache-2.0 | 2 | [miniz_oxide 0.8.9](https://crates.io/crates/miniz_oxide/0.8.9), [miniz_oxide 0.9.1](https://crates.io/crates/miniz_oxide/0.9.1) |
| MPL-2.0 | 1 | [option-ext 0.2.0](https://crates.io/crates/option-ext/0.2.0) |
| Unicode-3.0 | 15 | [icu_collections 2.4.0](https://crates.io/crates/icu_collections/2.4.0), [icu_locale_core 2.4.0](https://crates.io/crates/icu_locale_core/2.4.0), [icu_normalizer 2.4.0](https://crates.io/crates/icu_normalizer/2.4.0), [icu_normalizer_data 2.4.0](https://crates.io/crates/icu_normalizer_data/2.4.0), [icu_properties 2.4.0](https://crates.io/crates/icu_properties/2.4.0), [icu_properties_data 2.4.0](https://crates.io/crates/icu_properties_data/2.4.0), [icu_provider 2.4.0](https://crates.io/crates/icu_provider/2.4.0), [litemap 0.8.3](https://crates.io/crates/litemap/0.8.3), [potential_utf 0.1.6](https://crates.io/crates/potential_utf/0.1.6), [tinystr 0.8.5](https://crates.io/crates/tinystr/0.8.5), [writeable 0.6.4](https://crates.io/crates/writeable/0.6.4), [yoke 0.8.4](https://crates.io/crates/yoke/0.8.4), [zerofrom 0.1.8](https://crates.io/crates/zerofrom/0.1.8), [zerotrie 0.2.5](https://crates.io/crates/zerotrie/0.2.5), [zerovec 0.11.9](https://crates.io/crates/zerovec/0.11.9) |
| Unlicense OR MIT | 4 | [aho-corasick 1.1.5](https://crates.io/crates/aho-corasick/1.1.5), [memchr 2.8.4](https://crates.io/crates/memchr/2.8.4), [same-file 1.0.6](https://crates.io/crates/same-file/1.0.6), [walkdir 2.5.1](https://crates.io/crates/walkdir/2.5.1) |
| Zlib | 1 | [zlib-rs 0.6.10](https://crates.io/crates/zlib-rs/0.6.10) |
| Zlib OR Apache-2.0 OR MIT | 7 | [dispatch2 0.3.1](https://crates.io/crates/dispatch2/0.3.1), [objc2-app-kit 0.3.2](https://crates.io/crates/objc2-app-kit/0.3.2), [objc2-core-foundation 0.3.2](https://crates.io/crates/objc2-core-foundation/0.3.2), [objc2-exception-helper 0.1.1](https://crates.io/crates/objc2-exception-helper/0.1.1), [objc2-quartz-core 0.3.2](https://crates.io/crates/objc2-quartz-core/0.3.2), [objc2-uniform-type-identifiers 0.3.2](https://crates.io/crates/objc2-uniform-type-identifiers/0.3.2), [objc2-web-kit 0.3.2](https://crates.io/crates/objc2-web-kit/0.3.2) |

## License texts and attributions

For additional macOS dependencies offering the Apache License, Version 2.0, see [LICENSE](LICENSE).

### Objective-C bindings

`objc2`, `objc2-encode`, `block2` and `objc2-foundation` use the [MIT license](https://github.com/madsmtm/objc2/blob/d7d2fa23ceaa5e6096c923b081040e5d81b3b9df/LICENSE.md). Attribution to Mads Marquart and the objc2 contributors.

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

### nix

```text
The MIT License (MIT)

Copyright (c) 2015 Carl Lerche + nix-rust Authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

### simd-adler32

```text
MIT License

Copyright (c) [2021] [Marvin Countryman]

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### core-graphics

```text
Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
<LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
option. All files in the project carrying such notice may not be
copied, modified, or distributed except according to those terms.
```

### rustix

```text
Short version for non-lawyers:

`rustix` is triple-licensed under Apache 2.0 with the LLVM Exception,
Apache 2.0, and MIT terms.


Longer version:

Copyrights in the `rustix` project are retained by their contributors.
No copyright assignment is required to contribute to the `rustix`
project.

Some files include code derived from Rust's `libstd`; see the comments in
the code for details.

Except as otherwise noted (below and/or in individual files), `rustix`
is licensed under:

 - the Apache License, Version 2.0, with the LLVM Exception
   <LICENSE-Apache-2.0_WITH_LLVM-exception> or
   <http://llvm.org/foundation/relicensing/LICENSE.txt>
 - the Apache License, Version 2.0
   <LICENSE-APACHE> or
   <http://www.apache.org/licenses/LICENSE-2.0>,
 - or the MIT license
   <LICENSE-MIT> or
   <http://opensource.org/licenses/MIT>,

at your option.
```
