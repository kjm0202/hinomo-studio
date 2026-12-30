# Hinomo Studio 테스트 인벤토리

Windows Rust 테스트는 352건이다. 기본 `cargo test --workspace --locked`는 348건을 선택하고 4건을 무시한다. 하드웨어가 없는 환경에서는 아래 CI 필터를 사용한다.

| 대상 | GPU 없는 CI 필수 | NVENC·AMF 공통 | AMF 전용 | 명시적 실행 필요 | 합계 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `crates/core` | 27 | 0 | 0 | 0 | 27 |
| `crates/media` | 17 | 3 | 1 | 0 | 21 |
| `crates/runtime` | 225 | 8 | 0 | 2 | 235 |
| `apps/desktop/src-tauri` | 56 | 11 | 0 | 2 | 69 |
| 합계 | 325 | 22 | 1 | 4 | 352 |

## CI 실행 계약

1. [verify-core](../.github/workflows/ci.yml)는 `windows-latest`에서 `HINOMO_STRICT_TESTS=1`로 실행한다. Rust 외에 [npm test](../apps/desktop/package.json) 54건, Python SDK 46건, mock 독립 실행 8개 시나리오, 라이선스 목록, GPU 보고서 형식과 합성 자료 생성을 검사한다. Python 테스트 중 2건은 PyTorch, 1건은 ROCm과 로컬 ProPainterX 소스·가중치가 있어야 실행된다.
2. [GPU 검증 스크립트](../scripts/run-gpu-verification.ps1)의 `-ListNvencTests`와 `-ListAmfTests`가 반환하는 전체 이름의 합집합을 `--exact --skip`으로 제외한다. `#[ignore]` 4건은 필터에 넣지 않고 실제 무시된 이름을 확인한다.
3. `workflow_dispatch`에서 `run_gpu_e2e=true`와 러너에 맞는 `gpu_backend`를 선택한다. `cuda`는 `-RunNvencSuite`와 `-RunRealLama`, `rocm`은 `-RunAmfSuite`와 `-RunRealLamaRocm`을 실행한다. [GPU 검증 절차](GPU-VERIFICATION.md)에 따라 인코딩과 추론 결과를 따로 기록한다.

### 하드웨어 인코딩 테스트 23건의 위치

| 대상 | 건수 | 목록에서 식별하는 범위 |
| --- | ---: | --- |
| 데스크톱 `lib.rs` | 1 | 비동기 런타임 외부 스레드의 M1 제출·취소·완료 |
| 데스크톱 `runtime/tests.rs` | 9 | 진행 이벤트, 다단계 순서, 재개 2건, 하드웨어 기본값, 재시작 코덱, 작업 순서, M3b 자막 병합, M4 제출 |
| `ipc_contract_characterization` | 1 | 프라이빗 완료·취소 원본. 별도 Windows 소프트웨어 HEVC 검사도 같은 단언을 실행한다. |
| `ffmpeg_roundtrip` | 4 | AMF 전용 H.264·HEVC 왕복 1건과 공통 3건. 오디오 패킷, 구간 추출, 소프트 자막 병합 모두 최종 HEVC 인코딩 포함 |
| `m2_pipeline_integration` | 1 | FFV1에서 최종 영상으로 변환. 미리보기 2건은 CI 필수 |
| `m3a_multistage_integration` | 5 | 전체 |
| `m3b_subtitle_translation_integration` | 1 | 병렬 번역·이중 SRT·소프트 자막 병합. 나머지 5건은 CI 필수 |
| `m4_diffusion_integration` | 1 | 다단계 재개·큐. 자원 한도와 재시도 2건은 CI 필수 |

### 의존성과 누락 감지

- Python 3.12에 `av`, `opencv-python-headless`, `numpy`, `pillow`(`PIL`), `jsonschema`를 설치하고 `HINOMO_PYTHON`을 해당 실행 파일로 설정한다. PATH에 Python, FFmpeg, FFprobe가 필요하다. CI에서 실행 파일과 import를 확인한다. 데스크톱의 FFmpeg·LaMa 의존성 검사와 생성 영상 검사는 `HINOMO_STRICT_TESTS`가 `1` 또는 대소문자를 구분하지 않는 `true`일 때 누락된 의존성을 실패로 처리한다. 모델 누락 검사용 `kukkiri`는 없어야 하고 `HINOMO_PROPAINTERX_DIR`은 설정하지 않는다.
- [공통 의존성 검사](../crates/runtime/tests/video_dependencies/mod.rs), [왕복 검사](../crates/media/tests/ffmpeg_roundtrip.rs)와 [생성 영상 검사](../crates/media/tests/artifact_verification.rs)는 엄격 모드에서 도구 누락 시 실패한다. CI는 `cargo test --workspace --locked -- --list`의 전체 이름과 통과·무시·이관 목록을 대조한다. 하드웨어 검증에서는 인코더별로 통과 이름, 집계, 필터 수와 실제 출력 인코더를 확인한다. 누락, 건너뛰기 메시지 또는 Cargo 오류가 있으면 실패한다.
- [original_archives](../crates/runtime/src/installer.rs#L2134)는 `HINOMO_TEST_ARCHIVES`가 없으면 본문을 실행하지 않는다. CI에서 [고정 버전 소스](../crates/runtime/src/installer/sources.rs)의 ZIP 2개(`<revision>.zip`)와 [가중치 목록](../engines/sdk/upscale_weights.json)의 ProPainter 파일 3개를 임시 폴더에 받아 이 변수를 지정한다. 로컬 재현에도 동일한 원본 자료가 필요하다. 이 검사는 설치 자료의 무결성을 확인하며 모델 추론을 실행하지 않는다.
- [생성기](../scripts/generate-test-fixtures.py)는 기본 영상 10개와 `manifest.json`을 만든다. 4K와 장시간 영상은 선택 사항이다. 선택된 영상이나 `manifest.json`이 이미 있으면 파일을 쓰기 전에 충돌 목록을 출력하고 종료한다. 해당 파일들을 교체할 때만 `--force`를 지정한다. `artifact_verification`은 그중 8종을 별도로 생성해 [verify.rs](../crates/media/src/verify.rs)의 디코딩, 스트림, 동기화, 검은 화면, 자막 및 도구 오류 처리를 확인한다. 추가 6건은 FFmpeg로 짧은 검정 영상, 저프레임률, 단속적 검정, 공백으로 나뉜 SRT, MP4 내장 자막, A/V 종료 시각 편차를 검사한다. 이 6건은 Python 없이 실행할 수 있다. 생성기를 호출하는 2건은 `HINOMO_PYTHON`을 우선 사용하며, 그중 1건은 충돌 시 기존 영상과 manifest의 SHA-256 보존과 강제 재생성을 확인한다.
- 로컬에서 CI와 같은 필터를 실행하려면 저장소 루트에서 다음 명령을 사용한다.

```powershell
$env:HINOMO_STRICT_TESTS = '1'
$nvenc = @(& ./scripts/run-gpu-verification.ps1 -ListNvencTests)
$amf = @(& ./scripts/run-gpu-verification.ps1 -ListAmfTests)
$hardware = @(($nvenc + $amf) | Sort-Object -Unique)
$skip = foreach ($name in $hardware) { '--skip'; $name }
cargo test --workspace --locked -- --exact --show-output @skip
```

## 모델 실행 범위

| 경로 | 실행 내용 |
| --- | --- |
| `mock_engine.py` | M1의 프로세스·IPC·재시도·취소, M2의 활성 작업 대기, M4의 메모리 한계와 재시도 정책에 사용한다. 독립 실행은 `success`, `noise_and_flood`, `oom_once`, `crash`, `stale_attempt`, `bad_artifact`, `slow_stage`, 협력 취소를 확인한다. `hang_cancel`은 Rust에서 검사한다. |
| `dry_run_inpaint`, `dry_run_restore`, `dry_run_upscale`, `dry_run_stt` | Python 어댑터에서 합성 입력과 대체 결과로 영상·자막·진행률·취소·재개를 검증한다. M2는 LaMa, M3a는 LaMa·Kukkiri·TSPAN, M3b는 Kotoba와 번역 대역, M4는 DiffuEraser·Kukkiri LTX·SeedVR2를 사용한다. |
| SDK unittest | 탐지 데이터는 `dry_run`과 대역을 사용한다. 다운로드는 가짜 응답을 쓰고 ProPainterX 합성은 `run_cli`를 대체한 뒤 OpenCV로 검사한다. `dry_run=false`인 모델 누락·오프라인 검사도 오류 경로에서 끝난다. |
| 실 GPU E2E | [LaMa CUDA·ROCm](../apps/desktop/src-tauri/tests/m2_e2e_real_lama.rs) 각 1건은 실제 설치·가중치·추론과 네트워크가 필요하다. [DXGI](../crates/runtime/src/supervisor/radeon_windows.rs) 1건과 [ProPainterX](../crates/runtime/tests/watermark_propainterx_smoke.rs) 1건은 지원 장치에서 별도로 실행한다. |

## 테스트별 분류

단위는 개별 계산·파싱·상태 전이, 계약은 형식·정책·호출 경계 검증이다. 통합은 외부 프로세스, 파일, 데이터베이스 또는 여러 구성 요소를 함께 실행한다. Rust와 Node는 테스트별로 파일 링크를 선언 줄에 연결했다. Rust 테스트 이름은 모듈 경로를 제외한 함수명이다.

### `apps/desktop/src-tauri/src/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [lib.rs](../apps/desktop/src-tauri/src/lib.rs#L854) | 통합 | 1 | `m1_submit_job_runs_cancels_and_completes_from_non_tokio_thread` |
| [lib.rs](../apps/desktop/src-tauri/src/lib.rs#L1025) | 계약 | 1 | `pending_and_failed_startup_reject_runtime_commands` |
| [operations.rs](../apps/desktop/src-tauri/src/operations.rs#L321) | 단위 | 1 | `completion_and_cancellation_commit_once` |
| [operations.rs](../apps/desktop/src-tauri/src/operations.rs#L390) | 단위 | 1 | `list_active_restores_running_and_cancelling_snapshots` |
| [operations.rs](../apps/desktop/src-tauri/src/operations.rs#L364) | 단위 | 1 | `preview_reserves_all_engines_and_gpu` |
| [operations.rs](../apps/desktop/src-tauri/src/operations.rs#L344) | 단위 | 1 | `revisions_advance_and_cancellation_rejects_late_progress` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1918) | 통합 | 1 | `cancel_during_first_preview_frame_stops_further_extractions` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L59) | 단위 | 1 | `data_override_wins_over_portable_file` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L71) | 단위 | 1 | `portable_file_selects_data_beside_exe` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L82) | 단위 | 1 | `missing_or_directory_marker_uses_default_data_dir` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L99) | 단위 | 1 | `finds_engines_beside_exe` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2210) | 단위 | 1 | `detect_hardware_tier_returns_presets_and_safe_fallback` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L4328) | 단위 | 1 | `m4_detect_hardware_tier_returns_all_nine_video_engine_presets` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L120) | 계약 | 1 | `lists_thirteen_engines_and_registers_byob_sdk` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L613) | 계약 | 1 | `private_startup_removes_unverifiable_prepared_and_changed_sources` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L643) | 계약 | 1 | `private_rejects_missing_codec_and_blocks_unfinished_compound_parts` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L950) | 계약 | 1 | `private_recovery_is_anonymous_owned_exclusive_and_discardable` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1413) | 계약 | 1 | `private_approval_is_origin_bound_and_consumed_once` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1469) | 계약 | 1 | `power_checks_current_queue_success_and_global_activity` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1502) | 계약 | 1 | `countdown_delivery_failure_releases_reservation_without_executing` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1550) | 계약 | 1 | `power_guard_and_countdown_events` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1623) | 계약 | 1 | `propainter_auto_requires_targets_or_manual_mask` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1665) | 계약 | 1 | `audit_major_ocr_requires_explicit_text_targets` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1696) | 계약 | 1 | `audit_major_preview_and_job_share_tier_params` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1759) | 계약 | 1 | `saved_models_apply_to_preview_and_job_without_changing_the_command` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1811) | 계약 | 1 | `new_stage_params_and_checkpoint_defaults` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3482) | 계약 | 1 | `m3b_translation_profile_and_keyring_secret_isolation_crud` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3602) | 계약 | 1 | `m3b_term_dictionary_crud` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3980) | 계약 | 1 | `m3b_major2_and_minor1_cow_keyring_swap_rollback_and_origin_guard` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L4375) | 계약 | 1 | `m4_build_stage_specs_validates_diffusion_engines_and_4n_plus_1_batch_size` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L171) | 통합 | 1 | `probe_and_frame_extraction_return_png_data_url_without_disk_cache` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L296) | 통합 | 1 | `major_1_cancel_job_terminates_engine_and_reports_cancelled_with_zero_outputs` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L387) | 통합 | 1 | `major_3_progress_events_drain_before_terminal_state_and_never_revert` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L517) | 통합 | 1 | `portable_engine_uses_same_tspan_weights_as_app` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L686) | 통합 | 1 | `private_startup_uses_managed_tools_despite_broken_path_ffprobe` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L733) | 통합 | 1 | `private_startup_preserves_video_when_path_probes_disagree` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L888) | 통합 | 1 | `private_startup_without_ffprobe_preserves_merged_video` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1006) | 통합 | 1 | `private_new_job_keeps_original_metadata_on_encoder_failure` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1015) | 통합 | 1 | `private_compound_retry_preserves_contract_and_uses_original_folder` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1234) | 통합 | 1 | `private_resume_forwards_checkpoint_and_cleans_after_publication` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1240) | 통합 | 1 | `private_missing_audio_retains_restored_video_for_encode_only_retry` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1871) | 통합 | 1 | `preview_and_supervisor_use_updated_tools_without_path` |
| [tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L1974) | 통합 | 1 | `preview_and_job_use_the_same_requested_upscale_output` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2034) | 통합 | 1 | `preview_applies_clip_once_and_runs_both_stages` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2262) | 통합 | 1 | `multistage_submit_job_runs_default_and_custom_stage_orders` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2472) | 통합 | 1 | `resume_job_skips_completed_stage_one_and_drains_progress` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2476) | 통합 | 1 | `resume_reuses_nvenc_checkpoint` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2752) | 통합 | 1 | `major_1_app_runtime_concurrent_double_resume_prevents_state_corruption_and_keeps_cancel_working` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2947) | 통합 | 1 | `minor_1_hardware_tier_presets_apply_when_stage_params_omitted` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3074) | 통합 | 1 | `minor_2_restart_resume_preserves_original_nvenc_codec` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3282) | 통합 | 1 | `minor_4_list_jobs_preserves_deterministic_newest_first_order` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3636) | 통합 | 1 | `m3b_submit_job_video_stt_dual_translation_soft_mux_and_untranslated_warning` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L3830) | 통합 | 1 | `m3b_submit_job_private_mode_blocks_remote_without_approval` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L4151) | 통합 | 1 | `m3b_major1_app_runtime_resume_rejects_video_plus_subtitle_job_and_preserves_checkpoint` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L4566) | 통합 | 1 | `m4_submit_job_dry_run_e2e_diffueraser_ltx_seedvr2` |
| [runtime/tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L4702) | 계약 | 1 | `update_reservation_excludes_work_and_power` |
| [tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2101) | 통합 | 1 | `startup_has_one_deadline_even_if_the_driver_never_answers` |
| [tests.rs](../apps/desktop/src-tauri/src/runtime/tests.rs#L2124) | 통합 | 1 | `late_device_and_replaced_ffmpeg_refresh_the_job_backends` |

### `apps/desktop/src-tauri/tests/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L68) | 계약 | 1 | `submit_and_preview_accept_desktop_payloads` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L122) | 계약 | 1 | `legacy_install_upgrades_to_v2_and_survives_failed_source_refresh` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L242) | 계약 | 1 | `recovery_lists_only_anonymous_progress_and_discards_only_the_session` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L297) | 계약 | 1 | `private_ipc_contract_with_software_hevc` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L291) | NVENC·AMF | 1 | `private_completion_and_cancellation_keep_summary_events_and_storage_anonymous` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L426) | 통합 | 1 | `preview_forwards_download_and_cancels_the_entire_tree` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L530) | 통합 | 1 | `active_install_blocks_clear_and_cancels_before_provisioning` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L559) | 통합 | 1 | `clear_removes_only_managed_weights_and_reports_bytes` |
| [ipc_contract_characterization.rs](../apps/desktop/src-tauri/tests/ipc_contract_characterization.rs#L595) | 통합 | 1 | `open_folder_rejects_unknown_missing_and_injected_targets` |
| [m2_e2e_real_lama.rs](../apps/desktop/src-tauri/tests/m2_e2e_real_lama.rs#L121) | 실 GPU E2E | 1 | `m2_wave3_real_lama_cuda_vertical_e2e` |
| [m2_e2e_real_lama.rs](../apps/desktop/src-tauri/tests/m2_e2e_real_lama.rs#L482) | 실 GPU E2E | 1 | `m2_wave3_real_lama_rocm_vertical_e2e` |

### `apps/desktop/src/lib/__tests__/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L7) | 단위 | 1 | `Only an available app release shows the banner` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L20) | 단위 | 1 | `App version labels preserve a single prefix and empty versions` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L26) | 단위 | 1 | `Browser preview keeps app update actions local` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L34) | 단위 | 1 | `Private manual results stay session-only after returning to normal mode` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L48) | 단위 | 1 | `Current version survives an interrupted initial update check` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L55) | 계약 | 1 | `Portable replacement never offers manual installation after a security failure` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L68) | 단위 | 1 | `Startup recovery survives up-to-date and unavailable release reports` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L82) | 단위 | 1 | `Rechecking an app release disables actions without reporting active work` |
| [appUpdate.test.ts](../apps/desktop/src/lib/__tests__/appUpdate.test.ts#L93) | 단위 | 1 | `A dismissed release keeps its progress and failure banner until acknowledged` |
| [engineNavigation.test.ts](../apps/desktop/src/lib/__tests__/engineNavigation.test.ts#L9) | 단위 | 1 | `navigation preserves the last category without reopening an install dialog` |
| [engineNavigation.test.ts](../apps/desktop/src/lib/__tests__/engineNavigation.test.ts#L16) | 단위 | 1 | `context opens the selected engine category or translation profiles` |
| [engineNavigation.test.ts](../apps/desktop/src/lib/__tests__/engineNavigation.test.ts#L21) | 단위 | 1 | `installation prompts select only missing active engines and omit STT for previews` |
| [engineNavigation.test.ts](../apps/desktop/src/lib/__tests__/engineNavigation.test.ts#L29) | 단위 | 1 | `trial video stages skip the model download prompt` |
| [engineNavigation.test.ts](../apps/desktop/src/lib/__tests__/engineNavigation.test.ts#L37) | 단위 | 1 | `all three languages provide the install prompt and actions` |
| [operationState.test.ts](../apps/desktop/src/lib/__tests__/operationState.test.ts#L13) | 단위 | 1 | `late snapshots preserve newer events and restore independent operations` |
| [operationState.test.ts](../apps/desktop/src/lib/__tests__/operationState.test.ts#L23) | 단위 | 1 | `terminal operations cannot be revived by a delayed snapshot or event` |
| [operationState.test.ts](../apps/desktop/src/lib/__tests__/operationState.test.ts#L33) | 단위 | 1 | `equal revisions cannot undo cancellation` |
| [operationState.test.ts](../apps/desktop/src/lib/__tests__/operationState.test.ts#L39) | 단위 | 1 | `metrics distinguish unknown, zero and estimates` |
| [privateRecovery.test.ts](../apps/desktop/src/lib/__tests__/privateRecovery.test.ts#L15) | 단위 | 1 | `Recovery details expose only progress, size and model` |
| [privateRecovery.test.ts](../apps/desktop/src/lib/__tests__/privateRecovery.test.ts#L22) | 계약 | 1 | `Browser recovery has no sessions and does not echo the output folder` |
| [privateRecovery.test.ts](../apps/desktop/src/lib/__tests__/privateRecovery.test.ts#L30) | 계약 | 1 | `Recovery IPC never sends a hidden destination when sameAsSource is enabled` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L53) | 단위 | 1 | `Timecode round trip, bounds and invalid input` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L107) | 단위 | 1 | `Same-as-source handles drive roots and nested paths` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L114) | 단위 | 1 | `Hardware matrix uses total VRAM, RAM, goal and detection` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L193) | 단위 | 1 | `interrupted is inactive and standalone resume starts queue tracking` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L201) | 단위 | 1 | `unknown duration and out-of-bounds clips cannot silently truncate` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L308) | 단위 | 1 | `Optional SDK counts stay separate, including when registered` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L318) | 단위 | 1 | `Changing source ownership preserves the independently chosen model folder` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L42) | 계약 | 1 | `All languages cover every message` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L169) | 계약 | 1 | `private recovery policy names both actions in every locale` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L177) | 계약 | 1 | `private approval is limited to one selected file` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L184) | 계약 | 1 | `approval is bound to the normalized profile origin` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L208) | 계약 | 1 | `auto and florence2 require a target or prompt without a manual mask` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L219) | 계약 | 1 | `OCR rejects empty targets and omits stale visual prompts` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L230) | 계약 | 1 | `ProPainterX applies hardware recommendations including crop padding` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L328) | 계약 | 1 | `Engine setup and update notices distinguish optional and unverified features` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L339) | 계약 | 1 | `Private mode is synchronized by the app even when engine settings are unmounted` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L350) | 계약 | 1 | `Install dialog and cards show the effective source and lock environment overrides` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L67) | 통합 | 1 | `Preferences survive reload and reject corrupt storage` |
| [upscaleOutput.test.ts](../apps/desktop/src/lib/__tests__/upscaleOutput.test.ts#L8) | 단위 | 1 | `multipliers keep per-file sizing and expose the native AI pass` |
| [upscaleOutput.test.ts](../apps/desktop/src/lib/__tests__/upscaleOutput.test.ts#L24) | 단위 | 1 | `custom dimensions select the smallest model covering both axes` |
| [upscaleOutput.test.ts](../apps/desktop/src/lib/__tests__/upscaleOutput.test.ts#L40) | 단위 | 1 | `editing either dimension preserves the source aspect ratio until unlocked` |
| [upscaleOutput.test.ts](../apps/desktop/src/lib/__tests__/upscaleOutput.test.ts#L47) | 단위 | 1 | `invalid, incomplete and oversized custom resolutions surface a validation error` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L241) | 통합 | 1 | `private output edits and picker results never reach saved preferences` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L275) | 통합 | 1 | `queue power requires a live subscription and displays a cancellable reservation without a tick` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L297) | 통합 | 1 | `a late power response cannot revive an already cancelled countdown` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L366) | 통합 | 1 | `SeedVR2 installation stays locked until the saved paths reach the catalog` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L397) | 통합 | 1 | `A failed catalog refresh keeps installation blocked until a successful retry` |
| [utilities.test.ts](../apps/desktop/src/lib/__tests__/utilities.test.ts#L28) | 단위 | 1 | `SeedVR2 uses the offload floor only for eligible output dimensions and settings` |

### `apps/desktop/tests/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [jobState.test.mjs](../apps/desktop/tests/jobState.test.mjs#L52) | 단위 | 1 | `terminal event arriving before submit_job invoke resolve is never reverted to running` |
| [jobState.test.mjs](../apps/desktop/tests/jobState.test.mjs#L68) | 단위 | 1 | `fast failure arriving before resume_job invoke resolve stays failed and resumable` |
| [jobState.test.mjs](../apps/desktop/tests/jobState.test.mjs#L113) | 단위 | 1 | `advanced running progress arriving before invoke resolve is not rewound to queued` |
| [jobState.test.mjs](../apps/desktop/tests/jobState.test.mjs#L134) | 단위 | 1 | `higher run_generation from explicit resume cleanly transitions failed -> running` |
| [jobState.test.mjs](../apps/desktop/tests/jobState.test.mjs#L176) | 단위 | 1 | `untranslated_count is preserved when terminal event arrives before late invoke summary` |

### `crates/core/src/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [domain.rs](../crates/core/src/domain.rs#L733) | 단위 | 1 | `default_stage_order_and_user_reordering` |
| [domain.rs](../crates/core/src/domain.rs#L765) | 단위 | 1 | `hardware_tier_uses_available_memory` |
| [domain.rs](../crates/core/src/domain.rs#L779) | 단위 | 1 | `oom_retries_once_and_preserves_seedvr2_batch_constraint` |
| [domain.rs](../crates/core/src/domain.rs#L808) | 단위 | 1 | `oom_cannot_retry_without_a_real_reduction` |
| [domain.rs](../crates/core/src/domain.rs#L827) | 단위 | 1 | `mask_regions_cannot_overflow` |
| [domain.rs](../crates/core/src/domain.rs#L848) | 단위 | 1 | `hardware_tier_recommended_params_cover_v1_engines` |
| [domain.rs](../crates/core/src/domain.rs#L982) | 단위 | 1 | `diffusion_oom_backoff_policies_reduce_and_stop_at_floor` |
| [domain.rs](../crates/core/src/domain.rs#L1062) | 단위 | 1 | `tspan_oom_backoff_halves_tile_size_with_minimum_floor` |
| [domain.rs](../crates/core/src/domain.rs#L750) | 계약 | 1 | `clip_and_preview_ranges_are_validated_even_when_deserialized` |
| [domain.rs](../crates/core/src/domain.rs#L834) | 계약 | 1 | `checkpoint_modes_round_trip` |
| [domain.rs](../crates/core/src/domain.rs#L952) | 단위 | 1 | `seed7b_oom_swaps_before_reducing_tiles_and_stops_at_the_floor` |
| [ipc.rs](../crates/core/src/ipc.rs#L211) | 계약 | 1 | `command_and_event_use_flat_v1_envelopes` |
| [ipc.rs](../crates/core/src/ipc.rs#L226) | 계약 | 1 | `invalid_version_sequence_and_progress_are_rejected` |
| [ipc.rs](../crates/core/src/ipc.rs#L240) | 계약 | 1 | `stale_attempt_and_duplicate_sequence_do_not_advance_filter` |
| [ipc.rs](../crates/core/src/ipc.rs#L256) | 계약 | 1 | `completion_requires_all_three_gates` |
| [job.rs](../crates/core/src/job.rs#L154) | 단위 | 1 | `completion_waits_for_video_subtitles_and_every_local_fallback` |
| [job.rs](../crates/core/src/job.rs#L171) | 단위 | 1 | `video_only_job_does_not_wait_for_disabled_subtitles` |
| [job.rs](../crates/core/src/job.rs#L180) | 단위 | 1 | `terminal_jobs_cannot_complete_from_late_branch_events` |
| [translation.rs](../crates/core/src/translation.rs#L392) | 단위 | 1 | `overlapping_context_is_not_part_of_the_unique_translation_lines` |
| [translation.rs](../crates/core/src/translation.rs#L411) | 단위 | 1 | `dictionary_preserves_terms_and_escapes_newlines` |
| [translation.rs](../crates/core/src/translation.rs#L425) | 단위 | 1 | `classifier_distinguishes_valid_refusal_empty_malformed_and_suspicious_outputs` |
| [translation.rs](../crates/core/src/translation.rs#L581) | 단위 | 1 | `dual_subtitle_combines_lines_and_deduplicates_identical_text` |
| [translation.rs](../crates/core/src/translation.rs#L453) | 계약 | 1 | `remote_failure_falls_back_locally_and_double_failure_keeps_original` |
| [translation.rs](../crates/core/src/translation.rs#L476) | 계약 | 1 | `private_mode_blocks_remote_unless_session_is_explicitly_approved` |
| [translation.rs](../crates/core/src/translation.rs#L522) | 계약 | 1 | `srt_format_and_parse_roundtrip_with_boundaries_and_multiline_text` |
| [translation.rs](../crates/core/src/translation.rs#L564) | 계약 | 1 | `srt_parser_rejects_invalid_timecodes_and_ranges` |
| [translation.rs](../crates/core/src/translation.rs#L639) | 계약 | 1 | `stt_track_json_parser_validates_flat_engine_schema` |

### `crates/media/src/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [lib.rs](../crates/media/src/lib.rs#L1070) | 단위 | 1 | `ffprobe_parser_preserves_fractional_fps_and_audio` |
| [lib.rs](../crates/media/src/lib.rs#L1086) | 계약 | 1 | `clip_checkpoint_and_preview_use_lossless_encoding_without_overwriting` |
| [lib.rs](../crates/media/src/lib.rs#L1120) | 계약 | 1 | `final_encode_uses_the_selected_nvenc_codec_and_audio_passthrough` |
| [lib.rs](../crates/media/src/lib.rs#L1190) | 계약 | 1 | `final_encode_with_audio_and_frame_extract_commands_protect_sources` |
| [lib.rs](../crates/media/src/lib.rs#L1365) | 계약 | 1 | `discovery_rejects_wrong_empty_and_hanging_versions` |
| [lib.rs](../crates/media/src/lib.rs#L1382) | 계약 | 1 | `discovery_rejects_versionless_for_both_tools` |
| [lib.rs](../crates/media/src/lib.rs#L1440) | 계약 | 1 | `pair_in_dir_and_bin_dir_detect_local_tools` |
| [lib.rs](../crates/media/src/lib.rs#L1404) | 통합 | 1 | `discovery_skips_broken_path_and_bundled_pairs` |
| [lib.rs](../crates/media/src/lib.rs#L1139) | 계약 | 1 | `final_encode_supports_amd_amf_backend_and_cqp_args` |

### `crates/media/tests/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L129) | 통합 | 1 | `short_black_clip_counts_all_frames` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L135) | 통합 | 1 | `low_fps_black_clip_includes_last_frame` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L140) | 통합 | 1 | `intermittent_black_frames_accumulate_across_short_runs` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L150) | 통합 | 1 | `whitespace_separates_srt_cues_without_rejecting_overlap` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L178) | 통합 | 1 | `mp4_with_mov_text_verifies_embedded_subtitles` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L217) | 통합 | 1 | `av_end_drift_can_exceed_limit_with_valid_start_and_duration` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L245) | 통합 | 1 | `fixture_generator_preserves_existing_files_unless_forced` |
| [artifact_verification.rs](../crates/media/tests/artifact_verification.rs#L293) | 통합 | 1 | `deep_verification_of_generated_media` |
| [ffmpeg_roundtrip.rs](../crates/media/tests/ffmpeg_roundtrip.rs#L71) | 통합 | 1 | `ffv1_checkpoint_and_nvenc_output_preserve_the_audio_packets` |
| [ffmpeg_roundtrip.rs](../crates/media/tests/ffmpeg_roundtrip.rs#L155) | 통합 | 1 | `probe_frame_extraction_and_clip_range_audio_mux_work_end_to_end` |
| [ffmpeg_roundtrip.rs](../crates/media/tests/ffmpeg_roundtrip.rs#L241) | 통합 | 1 | `soft_mux_srt_into_mp4_and_mkv_preserves_audio_and_subtitle_streams` |
| [ffmpeg_roundtrip.rs](../crates/media/tests/ffmpeg_roundtrip.rs#L358) | AMF | 1 | `h264_amf_and_hevc_amf_hardware_encode_roundtrip` |

### `crates/runtime/src/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [catalog.rs](../crates/runtime/src/catalog.rs#L173) | 계약 | 1 | `builtin_catalog_contains_all_thirteen_v1_engines` |
| [catalog.rs](../crates/runtime/src/catalog.rs#L378) | 계약 | 1 | `rejects_duplicate_invalid_and_incomplete_entries` |
| [catalog.rs](../crates/runtime/src/catalog.rs#L393) | 계약 | 1 | `rejects_blank_engine_id_before_gpu_execution` |
| [catalog.rs](../crates/runtime/src/catalog.rs#L405) | 계약 | 1 | `gpu_requirement_validates_resource_kind_and_positive_minimum` |
| [catalog.rs](../crates/runtime/src/catalog.rs#L445) | 계약 | 1 | `allows_official_rocm_https_indexes_and_rejects_untrusted_urls` |
| [ffmpeg.rs](../crates/runtime/src/ffmpeg.rs#L491) | 단위 | 1 | `parses_btbn_checksums_manifest` |
| [ffmpeg.rs](../crates/runtime/src/ffmpeg.rs#L504) | 계약 | 1 | `invalid_staged_pair_preserves_existing_files` |
| [ffmpeg.rs](../crates/runtime/src/ffmpeg.rs#L521) | 계약 | 1 | `failed_second_move_restores_both_files` |
| [ffmpeg.rs](../crates/runtime/src/ffmpeg.rs#L536) | 계약 | 1 | `rejects_linked_install_directory` |
| [ffmpeg.rs](../crates/runtime/src/ffmpeg.rs#L557) | 계약 | 1 | `detect_status_handles_missing_custom_tools` |
| [installer.rs](../crates/runtime/src/installer.rs#L2580) | 단위 | 1 | `checksum_parsing_and_hashing` |
| [installer.rs](../crates/runtime/src/installer.rs#L1790) | 계약 | 1 | `rejects_unaccepted_license_and_invalid_ids_before_any_side_effect` |
| [installer.rs](../crates/runtime/src/installer.rs#L1822) | 계약 | 1 | `byob_engines_register_a_sdk_folder_instead_of_installing_python` |
| [installer.rs](../crates/runtime/src/installer.rs#L2024) | 계약 | 1 | `uninstall_refuses_links_and_leaves_their_targets_intact` |
| [installer.rs](../crates/runtime/src/installer.rs#L2056) | 계약 | 1 | `minor_1_linked_envs_root_refuses_lock_file_creation` |
| [installer.rs](../crates/runtime/src/installer.rs#L2073) | 계약 | 1 | `audit_major_tspan_rejects_corrupt_default_and_checks_valid_digest` |
| [installer.rs](../crates/runtime/src/installer.rs#L2097) | 계약 | 1 | `flash_weights_require_complete_verified_set` |
| [installer.rs](../crates/runtime/src/installer.rs#L2292) | 계약 | 1 | `overlap_rejected_on_save_and_launch` |
| [installer.rs](../crates/runtime/src/installer.rs#L2386) | 계약 | 1 | `diffueraser_ready_only_for_safetensors_without_code` |
| [installer.rs](../crates/runtime/src/installer.rs#L2401) | 계약 | 1 | `legacy_source_matches_install_view_and_can_return_to_default` |
| [installer.rs](../crates/runtime/src/installer.rs#L2432) | 계약 | 1 | `seed_sources_share_a_root_but_not_custom_models` |
| [installer.rs](../crates/runtime/src/installer.rs#L2465) | 계약 | 1 | `source_junction_is_rejected` |
| [installer.rs](../crates/runtime/src/installer.rs#L2482) | 계약 | 1 | `propainter_checkout_requires_all_three_weights` |
| [installer.rs](../crates/runtime/src/installer.rs#L2520) | 계약 | 1 | `ensure_uv_prefers_path_then_downloads_once_and_cleans_failed_downloads` |
| [installer.rs](../crates/runtime/src/installer.rs#L2560) | 계약 | 1 | `uv_asset_names_cover_supported_platforms_only` |
| [installer.rs](../crates/runtime/src/installer.rs#L2595) | 계약 | 1 | `kukkiri_cuda_runtime_dll_copies_and_verifies_sha256` |
| [installer.rs](../crates/runtime/src/installer.rs#L2624) | 계약 | 1 | `kukkiri_cuda_runtime_dll_skips_without_pynvvideocodec_and_errors_without_source` |
| [installer.rs](../crates/runtime/src/installer.rs#L2660) | 계약 | 1 | `kukkiri_cuda_runtime_dll_rejects_links_and_path_escape` |
| [installer.rs](../crates/runtime/src/installer.rs#L1873) | 통합 | 1 | `install_status_resolve_and_uninstall_with_mock_uv` |
| [installer.rs](../crates/runtime/src/installer.rs#L1977) | 통합 | 1 | `install_without_lock_file_uses_pyproject_and_pytorch_index` |
| [installer.rs](../crates/runtime/src/installer.rs#L2001) | 통합 | 1 | `failed_install_rolls_back_and_a_stale_partial_directory_is_replaced` |
| [installer.rs](../crates/runtime/src/installer.rs#L2134) | 통합 | 1 | `original_archives` |
| [installer.rs](../crates/runtime/src/installer.rs#L2227) | 통합 | 1 | `legacy_venv_and_external_checkout_survive_source_setup` |
| [installer.rs](../crates/runtime/src/installer.rs#L2501) | 통합 | 1 | `resolve_requires_an_entrypoint_in_catalog_and_on_disk` |
| [installer.rs](../crates/runtime/src/installer.rs#L2712) | 통합 | 1 | `kukkiri_install_runs_windows_cuda_dll_post_install_hook` |
| [installer.rs](../crates/runtime/src/installer.rs#L2797) | 통합 | 1 | `install_parses_hinomo_extra_indexes_and_runs_two_step_no_deps_pip_install` |
| [installer.rs](../crates/runtime/src/installer.rs#L2360) | 통합 | 1 | `diffueraser_requires_reinstall_when_pipeline_dependencies_change` |
| [installer.rs](../crates/runtime/src/installer.rs#L2901) | 계약 | 1 | `bundled_hip_info_is_scoped_to_managed_rocm_and_respects_visibility` |
| [installer.rs](../crates/runtime/src/installer.rs#L2944) | 통합 | 1 | `rocm_and_cuda_environments_coexist_without_reusing_each_others_wheels` |
| [installer.rs](../crates/runtime/src/installer.rs#L2982) | 통합 | 1 | `rocm_provisioning_bypasses_lock_rewrites_torch_and_strips_nvidia_deps` |
| [installer.rs](../crates/runtime/src/installer.rs#L3095) | 통합 | 1 | `rocm_kukkiri_ltx_provisioning_installs_rocm_torchaudio_nodeps` |

### `crates/runtime/src/installer/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [progress.rs](../crates/runtime/src/installer/progress.rs#L411) | 통합 | 1 | `cancellation_joins_source_worker_before_retry` |
| [progress.rs](../crates/runtime/src/installer/progress.rs#L450) | 단위 | 1 | `file_progress_uses_only_reported_sizes` |
| [progress.rs](../crates/runtime/src/installer/progress.rs#L439) | 단위 | 1 | `simple_progress_is_wire_compatible` |
| [progress.rs](../crates/runtime/src/installer/progress.rs#L499) | 통합 | 1 | `cancel_silent_uv_tree_and_retry_with_cache` |
| [weights.rs](../crates/runtime/src/installer/weights.rs#L887) | 계약 | 1 | `manifest_cleanup_preserves_unrelated_files_and_counts_only_removed_bytes` |
| [weights.rs](../crates/runtime/src/installer/weights.rs#L945) | 계약 | 1 | `manual_diffueraser_is_never_deletable` |
| [weights.rs](../crates/runtime/src/installer/weights.rs#L965) | 계약 | 1 | `unrelated_and_incomplete_snapshots_cannot_prove_readiness` |
| [weights.rs](../crates/runtime/src/installer/weights.rs#L844) | 계약 | 1 | `custom_model_is_readable_but_never_managed` |
| [weights.rs](../crates/runtime/src/installer/weights.rs#L990) | 계약 | 1 | `folder_requires_catalog_and_real_directory` |
| [weights.rs](../crates/runtime/src/installer/weights.rs#L712) | 계약 | 1 | `hf_discovery_ownership_and_deletion` |
| [sources.rs](../crates/runtime/src/installer/sources.rs#L687) | 계약 | 1 | `pinned_sources_and_zip_slip` |
| [sources.rs](../crates/runtime/src/installer/sources.rs#L729) | 계약 | 1 | `path_priority_and_portability` |

### `crates/runtime/src/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [lib.rs](../crates/runtime/src/lib.rs#L15) | 통합 | 1 | `background_children_have_no_console_window` |
| [pipeline.rs](../crates/runtime/src/pipeline.rs#L1466) | 단위 | 1 | `minor_2_mask_regions_enforce_normalized_fit_bounds` |
| [pipeline.rs](../crates/runtime/src/pipeline.rs#L1417) | 계약 | 1 | `upscale_output_survives_defaults_and_constrains_the_checkpoint` |
| [pipeline.rs](../crates/runtime/src/pipeline.rs#L1451) | 계약 | 1 | `stt_devices_round_trip_to_both_adapters` |
| [power.rs](../crates/runtime/src/power.rs#L164) | 단위 | 1 | `countdown_executes_once_at_zero` |
| [power.rs](../crates/runtime/src/power.rs#L181) | 단위 | 1 | `cancellation_including_zero_prevents_execution` |
| [power.rs](../crates/runtime/src/power.rs#L133) | 계약 | 1 | `sleep_uses_native_boolean_abi_and_reports_os_error` |
| [power.rs](../crates/runtime/src/power.rs#L147) | 계약 | 1 | `platform_commands` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L867) | 통합 | 1 | `recovery_sharing_violation_preserves_video_until_probe_succeeds` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L890) | 통합 | 1 | `recovery_audio_only_is_confirmed_invalid` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L956) | 통합 | 1 | `coexistence_standalone_empty_job` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L961) | 통합 | 1 | `coexistence_standalone_corrupt_job` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L966) | 통합 | 1 | `coexistence_standalone_missing_parts` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L971) | 통합 | 1 | `coexistence_missing_final_empty_job` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L976) | 통합 | 1 | `coexistence_missing_final_corrupt_job` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L981) | 통합 | 1 | `coexistence_missing_final_missing_parts` |
| [privacy.rs](../crates/runtime/src/privacy.rs#L986) | 통합 | 1 | `recovery_missing_final_keeps_lower_stage_blocked` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L4) | 계약 | 1 | `private_subtitle_names_do_not_identify_the_source` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L13) | 계약 | 1 | `final_major_02_forced_wait_io_error_blocks_gpu` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L40) | 계약 | 1 | `major_m3_resume_does_not_release_unconfirmed_engine_tree` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L193) | 계약 | 1 | `major_2_preview_sample_rejected_when_gpu_gate_blocked` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L212) | 계약 | 1 | `major_2_preview_tree_termination_blocks_scheduler_gpu_gate` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L253) | 계약 | 1 | `progress_forwarder_continues_after_broadcast_lag` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L297) | 단위 | 1 | `confirmed_lease_drop_allows_next_gpu_job` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L313) | 통합 | 1 | `uncertain_lease_blocks_gpu_but_completes_cpu_subtitles` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L379) | 통합 | 1 | `failed_attempt_cleans_only_owned_files_and_uncertain_preview_is_preserved` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L433) | 통합 | 1 | `restored_gpu_wait_cancellation_discards_private_video_and_preserves_source` |
| [scheduler/tests.rs](../crates/runtime/src/scheduler/tests.rs#L514) | 단위 | 1 | `encoder_checks_vram_only_on_resume_and_confirms_recovery` |
| [tests.rs](../crates/runtime/src/scheduler/tests.rs#L91) | 통합 | 1 | `seedvr2_native_failure_survives_scheduler_cleanup_and_retries_only_once` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L130) | 통합 | 1 | `missing_output_uses_existing_ancestor_without_creating_it` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L142) | 단위 | 1 | `shared_volume_is_measured_once_and_requires_one_full_floor` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L156) | 단위 | 1 | `subtitles_for_large_input_need_only_the_fixed_floor` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L162) | 단위 | 1 | `unknown_volume_space_never_blocks_execution` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L173) | 단위 | 1 | `exhausted_volumes_block_subtitles_and_video` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L179) | 단위 | 1 | `separate_volumes_require_full_floor_in_both_directions` |
| [scheduler/disk.rs](../crates/runtime/src/scheduler/disk.rs#L195) | 단위 | 1 | `failed_space_probe_is_reused_only_on_the_same_volume` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L2001) | 계약 | 1 | `private_progress_only_exposes_known_stage_labels` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1801) | 단위 | 1 | `catalog_margin_only_applies_to_matching_radeon_capacity` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1838) | 계약 | 1 | `radeon_catalog_preflight_checks_free_memory_and_preserves_strict_requests` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1950) | 단위 | 1 | `parse_hip_info_prefers_discrete_gpu_over_igpu` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1966) | 단위 | 1 | `parse_hip_info_falls_back_to_igpu_when_only_igpu_exists` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1983) | 단위 | 1 | `memory_samples_match_the_hip_card_and_preserve_zero_free` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1858) | 단위 | 1 | `seed7b_uses_the_same_adapter_for_admission_and_block_swap` |
| [supervisor.rs](../crates/runtime/src/supervisor.rs#L1899) | 단위 | 1 | `seed7b_keeps_safe_floors_for_unknown_media_and_reports_the_last_reading` |
| [supervisor/seedvr2.rs](../crates/runtime/src/supervisor/seedvr2.rs#L99) | 단위 | 1 | `only_real_fp8_single_frame_gpu_requests_are_eligible` |
| [supervisor/seedvr2.rs](../crates/runtime/src/supervisor/seedvr2.rs#L118) | 단위 | 1 | `offload_never_undoes_tighter_settings_and_clamps_overlap` |
| [radeon_windows.rs](../crates/runtime/src/supervisor/radeon_windows.rs#L147) | 단위 | 1 | `rx_names_select_specific_wheels_without_guessing_unknown_architectures` |
| [radeon_windows.rs](../crates/runtime/src/supervisor/radeon_windows.rs#L173) | 실 GPU E2E | 1 | `real_dxgi_without_rocm_tools` |
| [translate.rs](../crates/runtime/src/translate.rs#L340) | 계약 | 1 | `major_m6_transport_rejects_insecure_remote_before_credentials` |
| [updates.rs](../crates/runtime/src/updates.rs#L717) | 계약 | 1 | `app_semver_order_and_safe_release_urls` |
| [updates.rs](../crates/runtime/src/updates.rs#L767) | 계약 | 1 | `app_release_filters_and_summary` |
| [updates.rs](../crates/runtime/src/updates.rs#L801) | 계약 | 1 | `app_ttl_etag_offline_and_dismissal` |
| [updates.rs](../crates/runtime/src/updates.rs#L872) | 계약 | 1 | `app_private_checks_never_persist` |
| [updates.rs](../crates/runtime/src/updates.rs#L917) | 계약 | 1 | `app_cache_reads_legacy_engine_state` |
| [updates.rs](../crates/runtime/src/updates.rs#L931) | 계약 | 1 | `app_pending_dismiss_cannot_persist_across_private_transition` |
| [updates.rs](../crates/runtime/src/updates.rs#L961) | 계약 | 1 | `private_transition_after_sync_prevents_cache_persist` |
| [updates.rs](../crates/runtime/src/updates.rs#L1002) | 계약 | 1 | `private_transition_cancels_before_second_repository` |
| [updates.rs](../crates/runtime/src/updates.rs#L1050) | 계약 | 1 | `privacy_ttl_etag_dismiss_and_failure` |

### `crates/runtime/src/portable/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [download.rs](../crates/runtime/src/portable/download.rs#L92) | 계약 | 1 | `restrict_every_release_redirect` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L44) | 계약 | 1 | `signed_bytes_key_and_version_floor` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L79) | 통합 | 1 | `zip_policy_rejects_unsafe_names_and_collisions` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L111) | 통합 | 1 | `zip_hash_attributes_and_contents_are_bound_to_manifest` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L132) | 통합 | 1 | `user_modifications_and_new_path_collisions_block` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L152) | 통합 | 1 | `windows_junction_is_not_a_distribution_directory` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L172) | 계약 | 1 | `private_and_development_builds_cannot_apply` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L184) | 통합 | 1 | `windows_health_commit_rollback_partial_and_hung_child` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L312) | 통합 | 1 | `windows_parent_handoff_verifies_staged_release_before_exit` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L443) | 통합 | 1 | `interrupted_install_never_starts_mixed_adapters` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L518) | 통합 | 1 | `interrupted_restore_requires_signed_order_backup_and_ownership` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L605) | 통합 | 1 | `pending_health_requires_helper_target_and_commit` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L691) | 통합 | 1 | `moved_install_blocks_incomplete_updates_and_accepts_verified_completion` |
| [tests.rs](../crates/runtime/src/portable/tests.rs#L792) | 통합 | 1 | `pending_marker_must_match_the_journal_and_never_replace_user_files` |

### `crates/runtime/tests/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L104) | 통합 | 1 | `m1_noise_and_flood` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L123) | 통합 | 1 | `final_minor_02_blank_engine_id_rejected_before_spawn` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L193) | 통합 | 1 | `m1_hang_cancel_kills_child_and_grandchild` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L239) | 통합 | 1 | `m1_crash_and_bad_artifact_reject_completion` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L284) | 통합 | 1 | `m1_stale_attempt_is_discarded` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L464) | 통합 | 1 | `m1_oom_backoff_failure_and_next_job` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L618) | 통합 | 1 | `m1_private_mode_and_translation_fallback` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L835) | 통합 | 1 | `m2_other_job_final_output_under_old_workspace_survives_root_change` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L888) | 통합 | 1 | `m2_unfinished_job_output_directory_under_old_workspace_blocks_cleanup` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L910) | 통합 | 1 | `m2_source_media_under_old_workspace_blocks_cleanup` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L938) | 통합 | 1 | `final_major_01_locked_normal_checkpoint_preserves_completion_and_recovers` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1096) | 통합 | 1 | `final_major_01_cleanup_migration_and_workspace_ownership` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1189) | 통합 | 1 | `final_major_01_locked_private_checkpoint_is_cleaned_after_restart` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1402) | 통합 | 1 | `m1_parallel_translation_barrier_and_fallback_fairness` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1526) | 통합 | 1 | `m1_vram_recovery_is_bounded` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1630) | 통합 | 1 | `major_m1_private_cleanup_cannot_delete_general_checkpoints` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1705) | 통합 | 1 | `major_m2_replaced_source_cannot_resume_old_checkpoint` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1808) | 통합 | 1 | `major_m3_local_timeout_resume_recovers_gpu` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L1974) | 통합 | 1 | `final_major_m1_managed_roots_reject_source_and_output_collisions` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L2140) | 통합 | 1 | `final_major_m2_video_branch_finishes_before_local_timeout` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L2157) | 통합 | 1 | `final_major_m3_catalog_gpu_minimum_cannot_be_bypassed` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L2261) | 통합 | 1 | `major_m4_completed_last_stage_does_not_require_next_gpu_query` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L2392) | 통합 | 1 | `major_m5_missing_oom_params_not_retried_without_reduction` |
| [m1_integration.rs](../crates/runtime/tests/m1_integration.rs#L2498) | 통합 | 1 | `major_m6_remote_requires_https_and_length_not_accepted` |
| [m2_pipeline_integration.rs](../crates/runtime/tests/m2_pipeline_integration.rs#L129) | 통합 | 1 | `lama_ffv1_to_nvenc_with_clip_range_audio_and_private_mode` |
| [m2_pipeline_integration.rs](../crates/runtime/tests/m2_pipeline_integration.rs#L248) | 통합 | 1 | `preview_sample_generates_before_after_pngs_and_cleans_private_workspace` |
| [m2_pipeline_integration.rs](../crates/runtime/tests/m2_pipeline_integration.rs#L304) | 통합 | 1 | `major_2_preview_sample_serializes_behind_active_gpu_job` |
| [m3a_multistage_integration.rs](../crates/runtime/tests/m3a_multistage_integration.rs#L191) | 통합 | 1 | `default_three_stage_pipeline_with_clip_range_audio_and_cleanup` |
| [m3a_multistage_integration.rs](../crates/runtime/tests/m3a_multistage_integration.rs#L310) | 통합 | 1 | `custom_stage_order_executes_in_specified_order` |
| [m3a_multistage_integration.rs](../crates/runtime/tests/m3a_multistage_integration.rs#L421) | 통합 | 1 | `interrupted_stage_two_resumes_without_reexecuting_stage_one` |
| [m3a_multistage_integration.rs](../crates/runtime/tests/m3a_multistage_integration.rs#L652) | 통합 | 1 | `hardware_tier_detection_presets_and_tspan_oom_tile_backoff` |
| [m3a_multistage_integration.rs](../crates/runtime/tests/m3a_multistage_integration.rs#L803) | 통합 | 1 | `major_1_scheduler_concurrent_double_resume_allows_only_one_and_preserves_completion` |
| [m3b_subtitle_translation_integration.rs](../crates/runtime/tests/m3b_subtitle_translation_integration.rs#L245) | 통합 | 1 | `m3b_parallel_remote_local_fallback_dual_srt_and_soft_mux` |
| [m3b_subtitle_translation_integration.rs](../crates/runtime/tests/m3b_subtitle_translation_integration.rs#L425) | 통합 | 1 | `m3b_double_failure_keeps_original_and_reports_untranslated_warning` |
| [m3b_subtitle_translation_integration.rs](../crates/runtime/tests/m3b_subtitle_translation_integration.rs#L515) | 통합 | 1 | `m3b_private_mode_blocks_unapproved_remote_and_cleans_workspace` |
| [m3b_subtitle_translation_integration.rs](../crates/runtime/tests/m3b_subtitle_translation_integration.rs#L635) | 통합 | 1 | `m3b_persistence_crud_for_term_dictionary_and_translation_profile` |
| [m3b_subtitle_translation_integration.rs](../crates/runtime/tests/m3b_subtitle_translation_integration.rs#L762) | 통합 | 1 | `characterization_current_behavior_video_plus_subtitle_resume_preserves_checkpoint` |
| [m3b_subtitle_translation_integration.rs](../crates/runtime/tests/m3b_subtitle_translation_integration.rs#L908) | 통합 | 1 | `m3b_minor3_minor4_unique_srt_filenames_and_source_lang_on_total_failure` |
| [m4_diffusion_integration.rs](../crates/runtime/tests/m4_diffusion_integration.rs#L199) | 계약 | 1 | `oom_backoff_relaxes_all_three_diffusion_engines_and_blocks_floor_retry` |
| [m4_diffusion_integration.rs](../crates/runtime/tests/m4_diffusion_integration.rs#L566) | 계약 | 1 | `vram_recovery_guards_enforce_catalog_minimums_for_diffusion_engines` |
| [m4_diffusion_integration.rs](../crates/runtime/tests/m4_diffusion_integration.rs#L653) | 통합 | 1 | `diffusion_three_stage_chaining_checkpoint_resume_and_queue_stability` |
| [m4_diffusion_integration.rs](../crates/runtime/tests/m4_diffusion_integration.rs#L414) | 통합 | 1 | `seed7b_resume_reuses_checkpoint_and_backs_off_from_the_actual_swap_count` |
| [m4_diffusion_integration.rs](../crates/runtime/tests/m4_diffusion_integration.rs#L496) | 통합 | 1 | `seed7b_preview_retries_with_small_tiles_and_cleans_up_at_the_floor` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L400) | 계약 | 1 | `catalog_defaults_match_kukkiri_ltx_engine` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L164) | 통합 | 1 | `invalid_payloads_are_rejected_with_invalid_input` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L226) | 통합 | 1 | `dry_run_restore_executes_three_staged_passes_for_ffv1_and_mp4` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L268) | 통합 | 1 | `dry_run_restore_honours_clip_range_and_single_mode` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L303) | 통합 | 1 | `cancel_stops_staged_restore_and_removes_partial_output` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L352) | 통합 | 1 | `non_dry_run_without_kukkiri_reports_model_missing` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L422) | 통합 | 1 | `ltx_skip_check_is_parsed_and_skipped_output_reports_invalid_input` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L527) | 통합 | 1 | `ltx_ffv1_mkv_triggers_nvdec_transcode_and_prepares_h264_mp4` |
| [mosaic_kukkiri_ltx_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_ltx_smoke.rs#L585) | 통합 | 1 | `ltx_rocm_invokes_hinomo_device_shim_without_pynvvideocodec` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L355) | 계약 | 1 | `catalog_defaults_match_kukkiri_engine` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L158) | 통합 | 1 | `invalid_payloads_are_rejected_with_invalid_input` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L205) | 통합 | 1 | `dry_run_restore_writes_lossless_and_h264_outputs_with_progress` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L241) | 통합 | 1 | `dry_run_restore_honours_clip_range` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L263) | 통합 | 1 | `cancel_stops_the_frame_loop_and_removes_the_partial_output` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L312) | 통합 | 1 | `non_dry_run_without_kukkiri_reports_model_missing` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L373) | 통합 | 1 | `skip_check_is_parsed_and_skipped_output_reports_invalid_input` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L454) | 통합 | 1 | `ffv1_mkv_triggers_nvdec_transcode_and_prepares_h264_mp4` |
| [mosaic_kukkiri_smoke.rs](../crates/runtime/tests/mosaic_kukkiri_smoke.rs#L512) | 계약 | 1 | `rocm_and_medium_sensitivity_are_supported_without_pynvvideocodec` |
| [stt_kotoba_smoke.rs](../crates/runtime/tests/stt_kotoba_smoke.rs#L358) | 계약 | 1 | `catalog_defaults_match_kotoba_whisper_contract` |
| [stt_kotoba_smoke.rs](../crates/runtime/tests/stt_kotoba_smoke.rs#L141) | 통합 | 1 | `invalid_payloads_are_rejected_with_invalid_input` |
| [stt_kotoba_smoke.rs](../crates/runtime/tests/stt_kotoba_smoke.rs#L206) | 통합 | 1 | `dry_run_outputs_subtitle_track_json_with_progress` |
| [stt_kotoba_smoke.rs](../crates/runtime/tests/stt_kotoba_smoke.rs#L252) | 통합 | 1 | `dry_run_honours_clip_range` |
| [stt_kotoba_smoke.rs](../crates/runtime/tests/stt_kotoba_smoke.rs#L280) | 통합 | 1 | `cancel_stops_dry_run_and_removes_partial_output` |
| [stt_kotoba_smoke.rs](../crates/runtime/tests/stt_kotoba_smoke.rs#L327) | 통합 | 1 | `non_dry_run_reports_model_missing_or_unsupported_when_uninstalled` |
| [stt_whisperx_smoke.rs](../crates/runtime/tests/stt_whisperx_smoke.rs#L354) | 계약 | 1 | `catalog_defaults_match_whisperx_contract` |
| [stt_whisperx_smoke.rs](../crates/runtime/tests/stt_whisperx_smoke.rs#L141) | 통합 | 1 | `invalid_payloads_including_bad_vad_method_are_rejected` |
| [stt_whisperx_smoke.rs](../crates/runtime/tests/stt_whisperx_smoke.rs#L202) | 통합 | 1 | `dry_run_outputs_subtitle_track_json_with_silero_vad_and_progress` |
| [stt_whisperx_smoke.rs](../crates/runtime/tests/stt_whisperx_smoke.rs#L248) | 통합 | 1 | `dry_run_honours_clip_range` |
| [stt_whisperx_smoke.rs](../crates/runtime/tests/stt_whisperx_smoke.rs#L276) | 통합 | 1 | `cancel_stops_dry_run_and_removes_partial_output` |
| [stt_whisperx_smoke.rs](../crates/runtime/tests/stt_whisperx_smoke.rs#L323) | 통합 | 1 | `non_dry_run_reports_model_missing_or_unsupported_when_uninstalled` |
| [upscale_flashvsr_smoke.rs](../crates/runtime/tests/upscale_flashvsr_smoke.rs#L86) | 통합 | 1 | `dry_run_emits_progress_and_result_with_decodable_video` |
| [upscale_flashvsr_smoke.rs](../crates/runtime/tests/upscale_flashvsr_smoke.rs#L158) | 통합 | 1 | `invalid_options_and_offline_missing_models_fail_before_native_imports` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L528) | 계약 | 1 | `catalog_defaults_match_seedvr2_3b_and_7b_engines` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L173) | 통합 | 1 | `rejects_non_4n_plus_1_batch_size_and_invalid_params` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L348) | 통합 | 1 | `dry_run_upscale_3b_and_7b_write_exact_output_sizes` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L399) | 통합 | 1 | `dry_run_upscale_honours_clip_range` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L427) | 통합 | 1 | `cancel_stops_batch_loop_and_removes_partial_output` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L477) | 통합 | 1 | `missing_or_corrupt_weights_are_rejected_before_imports` |
| [upscale_seedvr2_smoke.rs](../crates/runtime/tests/upscale_seedvr2_smoke.rs#L293) | 통합 | 1 | `native_worker_exit_restarts_once_in_a_clean_directory` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L472) | 계약 | 1 | `catalog_defaults_match_tspan_engine` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L162) | 통합 | 1 | `invalid_payloads_are_rejected_with_invalid_input` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L238) | 통합 | 1 | `dry_run_upscale_writes_exact_2x_and_4x_ffv1_and_mp4_with_progress` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L279) | 통합 | 1 | `lanczos_resizes_the_whole_native_frame_and_never_enlarges_it` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L362) | 통합 | 1 | `dry_run_upscale_honours_clip_range` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L383) | 통합 | 1 | `cancel_stops_the_frame_loop_and_removes_the_partial_output` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L432) | 통합 | 1 | `missing_model_weights_reports_model_missing` |
| [upscale_tspan_smoke.rs](../crates/runtime/tests/upscale_tspan_smoke.rs#L491) | 통합 | 1 | `default_weight_download_respects_private_mode_and_allow_download_false` |
| [v121_lifecycle_regressions.rs](../crates/runtime/tests/v121_lifecycle_regressions.rs#L124) | 통합 | 1 | `duplicate_result_and_nonzero_exit_never_commit_a_checkpoint` |
| [v121_lifecycle_regressions.rs](../crates/runtime/tests/v121_lifecycle_regressions.rs#L161) | 통합 | 1 | `retired_results_before_and_after_current_result_never_replace_it` |
| [v121_lifecycle_regressions.rs](../crates/runtime/tests/v121_lifecycle_regressions.rs#L192) | 통합 | 1 | `private_partial_write_is_removed_on_crash_and_cancel` |
| [v121_lifecycle_regressions.rs](../crates/runtime/tests/v121_lifecycle_regressions.rs#L243) | 통합 | 1 | `characterization_current_behavior_video_failure_cancels_pending_translation` |
| [watermark_diffueraser_smoke.rs](../crates/runtime/tests/watermark_diffueraser_smoke.rs#L405) | 계약 | 1 | `catalog_defaults_match_diffueraser_engine` |
| [watermark_diffueraser_smoke.rs](../crates/runtime/tests/watermark_diffueraser_smoke.rs#L167) | 통합 | 1 | `invalid_payloads_are_rejected_with_invalid_input` |
| [watermark_diffueraser_smoke.rs](../crates/runtime/tests/watermark_diffueraser_smoke.rs#L253) | 통합 | 1 | `dry_run_inpaint_writes_ffv1_and_mp4_with_chunk_progress` |
| [watermark_diffueraser_smoke.rs](../crates/runtime/tests/watermark_diffueraser_smoke.rs#L296) | 통합 | 1 | `dry_run_inpaint_honours_clip_range` |
| [watermark_diffueraser_smoke.rs](../crates/runtime/tests/watermark_diffueraser_smoke.rs#L318) | 통합 | 1 | `cancel_stops_chunk_loop_and_removes_partial_output` |
| [watermark_diffueraser_smoke.rs](../crates/runtime/tests/watermark_diffueraser_smoke.rs#L367) | 통합 | 1 | `non_dry_run_reports_model_missing_or_unsupported` |
| [watermark_lama_smoke.rs](../crates/runtime/tests/watermark_lama_smoke.rs#L347) | 계약 | 1 | `params_helper_builds_catalog_defaults` |
| [watermark_lama_smoke.rs](../crates/runtime/tests/watermark_lama_smoke.rs#L125) | 통합 | 1 | `invalid_payloads_are_rejected_with_invalid_input` |
| [watermark_lama_smoke.rs](../crates/runtime/tests/watermark_lama_smoke.rs#L227) | 통합 | 1 | `dry_run_pipeline_writes_lossless_and_h264_outputs_with_progress` |
| [watermark_lama_smoke.rs](../crates/runtime/tests/watermark_lama_smoke.rs#L276) | 통합 | 1 | `dry_run_honours_clip_range` |
| [watermark_lama_smoke.rs](../crates/runtime/tests/watermark_lama_smoke.rs#L298) | 통합 | 1 | `cancel_stops_the_frame_loop_and_removes_the_partial_output` |
| [watermark_propainterx_smoke.rs](../crates/runtime/tests/watermark_propainterx_smoke.rs#L179) | 통합 | 1 | `invalid_input_and_offline_guards_precede_video_decode` |
| [watermark_propainterx_smoke.rs](../crates/runtime/tests/watermark_propainterx_smoke.rs#L254) | 통합 | 1 | `dry_run_inpaint_writes_ffv1_and_mp4_with_chunk_progress` |
| [watermark_propainterx_smoke.rs](../crates/runtime/tests/watermark_propainterx_smoke.rs#L370) | 통합 | 1 | `dry_run_inpaint_honours_clip_range` |
| [watermark_propainterx_smoke.rs](../crates/runtime/tests/watermark_propainterx_smoke.rs#L398) | 통합 | 1 | `cancel_stops_chunk_loop_and_removes_partial_output` |
| [watermark_propainterx_smoke.rs](../crates/runtime/tests/watermark_propainterx_smoke.rs#L298) | 실 GPU E2E | 1 | `real_rocm_reuses_models_across_a_full_chunk_and_a_short_tail` |

### `engines/sdk/`

| 파일 | 계층 | 건수 | 테스트 |
| --- | --- | ---: | --- |
| [test_cli_progress.py](../engines/sdk/test_cli_progress.py#L93) | 단위 | 2 | `test_check_and_health_are_not_progress`, `test_download_does_not_pin_remaster` |
| [test_cli_progress.py](../engines/sdk/test_cli_progress.py#L18) | 단위 | 5 | `test_cr_before_eof`, `test_mixed_boundaries_and_final_fragment`, `test_long_line_is_bounded_and_next_line_survives`, `test_huggingface_file_and_ansi`, `test_fetching_files` |
| [test_cli_progress.py](../engines/sdk/test_cli_progress.py#L66) | 단위 | 4 | `test_urllib_and_unknown_total`, `test_inference_and_noise`, `test_path_and_private_filename`, `test_throttle` |
| [test_cli_progress.py](../engines/sdk/test_cli_progress.py#L119) | 계약 | 2 | `test_private_drain_preserves_tail_and_inference`, `test_cancelled_drain_keeps_diagnostics` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L29) | 단위 | 1 | `test_seedvr2_temporal_convolution_matches_conv3d` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L52) | 계약 | 1 | `test_seedvr2_windows_hip_allocator_and_gfx1030_compute_dtype` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L75) | 단위 | 1 | `test_is_rocm_detects_hip_version` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L81) | 계약 | 1 | `test_select_torch_device_modes` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L96) | 단위 | 1 | `test_is_gpu_oom_detects_cuda_and_hip` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L106) | 단위 | 1 | `test_supports_int_mm_probes_and_handles_runtime_error` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L135) | 계약 | 1 | `test_patch_kukkiri_ltx_int8_linear_noop_on_cuda_or_when_int_mm_supported` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L156) | 단위 | 1 | `test_patched_int8_linear_matches_fp32_reference` |
| [test_hinomo_device.py](../engines/sdk/test_hinomo_device.py#L208) | 단위 | 1 | `test_run_kukkiri_cli_selects_discrete_gpu_before_importing_torch` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L20) | 단위 | 5 | `test_bounds`, `test_text_priority_and_final_preservation`, `test_threshold_inclusive_and_clear_after_expansion`, `test_motion_until_keep_zone`, `test_interpolation_matches_once_by_distance_and_iou` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L135) | 단위 | 1 | `test_dry_run_and_disabled` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L30) | 계약 | 5 | `test_invalid_options`, `test_auto_requires_targets_or_manual_mask`, `test_ocr_requires_explicit_targets_and_excludes_subtitles`, `test_visual_prompt_cannot_fall_back_to_unrestricted_ocr`, `test_missing_model_before_heavy_import` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L151) | 계약 | 5 | `test_unsupported_and_auto_fallback`, `test_easyocr_download_guard`, `test_florence_tasks`, `test_diffueraser_rejects_executable_models_without_importing_them`, `test_seed_source_override_never_falls_back` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L313) | 계약 | 2 | `test_auto_download_preserves_overlapping_source_weights`, `test_verified_download_and_offline` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L447) | 통합 | 1 | `test_cli_mask_and_compositing` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L224) | 단위 | 1 | `test_diffueraser_selects_fp16_only_when_default_weights_are_absent` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L239) | 계약 | 1 | `test_sd_inpaint_preserves_shape_and_bounds` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L246) | 계약 | 1 | `test_filtered_inpaint_keeps_original_pixels_and_warns_once` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L374) | 실 GPU E2E | 1 | `test_managed_propainter_optimized_tensors` |
| [test_watermark_detect.py](../engines/sdk/test_watermark_detect.py#L429) | 계약 | 1 | `test_propainter_constructors_reuse_only_matching_weights_and_settings` |

### `tests/fixtures/`

| 파일 | 계층 | 실행 단위 | 검사 |
| --- | --- | --- | --- |
| [mock_engine.py](../tests/fixtures/mock_engine.py#L175) | 계약 | 독립 실행 1회 | NDJSON 이벤트 순서, 시도 ID, 표준 오류 분리, 3 MiB 출력, 실패 및 취소 |
| [lama_video_tool.py](../tests/fixtures/lama_video_tool.py) | 통합 보조 | 영상 생성·검증 도구 | Rust 테스트에서 호출하는 입력 및 결과 검사 도구 |
