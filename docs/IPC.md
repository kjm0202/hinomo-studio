# IPC v1

Hinomo Studio는 **Stage** 시도마다 독립 **Engine** 서브프로세스를 시작한다. Rust는 실행 및 산출물 검증을 담당하며, Python Engine은 UTF-8 NDJSON(한 줄에 하나의 JSON 객체)으로 이벤트를 보낸다. 계약은 [IPC v1 JSON Schema](../contracts/ipc-v1.schema.json), Rust 타입(`hinomo-core::ipc`) 및 [Python SDK](../engines/sdk/hinomo_ipc.py)에 정의한다.

## 공통 메시지

| 필드 | 의미 |
|---|---|
| `protocol_version` | 문자열 `"1"` |
| `job_id` | Job의 고유 식별자 |
| `stage_id` | Job 내 Stage의 고유 식별자 |
| `attempt_id` | 해당 Stage 시도의 고유 식별자. 재시도에는 새 값을 사용한다. |
| `sequence` | 송신 방향별로 1부터 단조 증가하는 정수 |
| `type` | 명령 또는 이벤트 종류 |

식별자는 비어 있을 수 없다. 이벤트 수신자는 현재 Job·Stage·시도와 일치하지 않는 이벤트 및 이미 수신한 이하의 `sequence`를 폐기한다. 폐기된 이벤트는 현재 시도의 진행률과 상태를 변경하지 않는다.

## Rust → Python

| `type` | 추가 필드 | 동작 |
|---|---|---|
| `run` | `spec` | Stage 실행. 시도 번호, Engine ID, Source Media 경로, Clip Range, 출력 경로, Private Mode 및 Engine별 파라미터 전달 |
| `cancel` | 없음 | 동일 시도에 대한 협조적 취소 요청 |

```json
{"protocol_version":"1","job_id":"job-1","stage_id":"stage-1","attempt_id":"attempt-1","sequence":1,"type":"run","spec":{"engine_id":"watermark-lama","attempt":1,"source_media":"source.mp4","output_path":"checkpoint.mkv","clip_range":{"start_ms":1000,"end_ms":3000},"private_mode":false,"params":{}}}
```

`spec.clip_range`는 생략하거나 `null`이면 Source Media 전체를 사용한다. 시간 단위는 정수 밀리초이며 `end_ms > start_ms`여야 한다. 출력은 Rust가 할당한 시도별 작업 디렉터리에 기록한다. Source Media는 읽기 전용으로 유지한다. 첫 시도에서 카탈로그 기본 파라미터와 명시적 파라미터를 합성하며 명시적 값이 우선한다. 재시도 시 `spec.attempt`는 2이며 `params`에는 실제로 줄어든 타일·배치 값과 `backoff.before` 및 `backoff.after` 기록을 넣는다. 이 변경 기록은 해당 시도의 `AttemptReport`에도 보존한다.

### 업스케일링 출력 크기

TSPAN, SeedVR2 3B·7B, FlashVSR+의 `params.scale`은 최종 배율이며 `1.5`, `2`(기본값), `3`, `4`를 지원한다. 각 변은 가장 가까운 짝수 픽셀로 반올림하며 중간값은 올린다. `params.output_size`가 있으면 배율보다 우선한다.

```json
{"output_size":{"width":1920,"height":1080}}
```

가로와 세로는 원본의 각 변의 4배 이하인 양의 짝수여야 한다. 엔진은 매 입력에서 두 변을 모두 충족하는 2배 또는 4배를 선택한다. 명시한 TSPAN 가중치도 이 배율과 일치해야 한다. 타일 합성과 색상 보정이 끝난 RGB 프레임을 저장하기 전에 목표 크기가 더 작을 때만 OpenCV `INTER_LANCZOS4`를 적용한다. 미리보기, 체크포인트와 모의 실행도 같은 규칙을 따른다. 유효하지 않은 크기는 `INVALID_INPUT`으로 거부한다.

## Python → Rust

| `type` | 추가 필드 | 의미 |
|---|---|---|
| `ready` | 없음 | `run` 수신 및 초기화 시작 가능 |
| `progress` | `report.completed`, `report.total`, `report.message`(선택) | 작업 진행도. `0 <= completed <= total`, `total > 0` |
| `heartbeat` | 없음 | 실행 생존 확인 |
| `warning` | `message` | 복원·진행에 대한 복구 가능한 경고 |
| `result` | `artifact_path` | 해당 시도의 산출물 후보 경로 |
| `error` | `code`, `message` | Stage 오류 |
| `cancelled` | 없음 | 협조적 취소 완료 |

표준 `error.code`는 `OOM`, `INVALID_INPUT`, `MODEL_MISSING`, `UNSUPPORTED`, `ENGINE_CRASH`다. `OOM`은 첫 시도에서 실제 타일 또는 배치를 축소할 수 있을 때만 새 `attempt_id`로 한 번 재시도한다. 축소할 파라미터가 없거나 두 번째 시도가 실패하면 Stage 실패를 확정한다.

```json
{"protocol_version":"1","job_id":"job-1","stage_id":"stage-1","attempt_id":"attempt-1","sequence":1,"type":"ready"}
{"protocol_version":"1","job_id":"job-1","stage_id":"stage-1","attempt_id":"attempt-1","sequence":2,"type":"progress","report":{"completed":25,"total":100,"message":null}}
{"protocol_version":"1","job_id":"job-1","stage_id":"stage-1","attempt_id":"attempt-1","sequence":3,"type":"result","artifact_path":"checkpoint.mkv"}
```

## 채널 격리 및 수명주기

- Python SDK는 Engine 진입 즉시 OS fd 0(`stdin`)을 `os.dup(0)`으로 `_command_fd`에 복제한 뒤 fd 0(및 Windows `STD_INPUT_HANDLE`)을 `os.devnull`로 전환해 하위 라이브러리의 명령 파이프 소비를 차단한다(Windows에서는 `_command_fd`에 `os.O_BINARY` 적용). 동시에 OS fd 1을 `os.dup(1)`으로 복제해 전용 이벤트 스트림으로 사용하고 `os.dup2(2, 1)`와 `sys.stdout = sys.stderr`로 Python과 네이티브 라이브러리의 일반 출력은 stderr에 연결한다(Windows의 표준 출력 핸들도 stderr로 지정). 명령은 백그라운드 스레드가 `_command_fd`에서 읽는다.
- Rust supervisor는 NDJSON 이벤트 파이프와 stderr를 독립적으로 상시 드레인한다. 일반 임시 파일을 이벤트 채널로 사용하지 않는다.
- **3중 완료 게이트**는 유효한 현재 시도 `result` 수신, 프로세스 exit 0, Rust 산출물 검증이다. M1의 기본 `NonEmptyFile`은 할당 경로 내부의 비어 있지 않은 일반 파일을 검사한다. `Media` 검증을 지정한 Stage는 제한 시간 내 FFprobe 미디어 메타데이터까지 일치해야 한다. 세 조건 모두 통과해야 Checkpoint 또는 Output Artifact를 확정한다.
- 취소 시 `cancel`을 송신하고 유예 시간을 둔다. 협조적으로 종료하지 않으면 관리 대상 자식 프로세스 트리 전체를 강제 종료한다. 트리 종료를 확인한 뒤 Stage 결과를 확정하며, 후속 GPU 작업이 실제 시작할 때 해당 작업의 요구 VRAM으로 제한 시간 내 가용 메모리를 확인한다. 등록된 GPU Engine에는 카탈로그의 `min_vram_mb`와 작업 요구량 중 큰 값을 강제 적용하고 Stage 및 자원 유형을 검증한다. 마지막 Stage의 완료 후에는 VRAM을 다시 조회하지 않는다. 늦게 도착한 폐기된 `attempt_id`의 이벤트는 무시한다.
- 일반 Job 등록 시 Source Media의 파일 크기와 스트리밍 SHA-256을 저장한다. 재개 시 지문을 검증하며, 불일치하거나 이전 지문이 없는 Job은 `SourceChanged` 오류로 재개를 거부하고 기존 Checkpoint를 보존한다. 새로운 Source Media는 새 Job으로 등록한다.
- 원격 번역을 영상 분기와 병렬 실행하되, 같은 Job의 로컬 번역 및 폴백은 영상 분기 전체가 완료된 뒤 GPU 실행 대기열에서 실행한다. 활성화된 영상 분기, 자막 분기 및 로컬 폴백 큐가 모두 종료되면 Job을 `Completed`로 전이하고 Checkpoint 정리 및 완료 후 동작을 실행한다. 일반 Job은 완료 또는 취소 상태와 `cleanup_pending`을 함께 커밋한다. 작업 폴더 삭제 실패 시 완료 상태와 완료 후 동작을 유지하고 다음 시작에서 소유 경로를 검증해 삭제를 재시도한다.

## Private Mode

Private Mode에서는 stderr와 경로가 포함될 수 있는 이벤트를 영속 로그, DB, 실행 이력에 기록하지 않는다. supervisor는 stderr를 계속 드레인하되 이를 폐기한다. 일반 작업 루트와 Private Mode 루트는 서로 동일하거나 중첩될 수 없다. Source Media와 출력 경로는 기존 상위 경로까지 정규화하고 두 관리 루트와의 동일·상위·하위 관계를 Job 시작 전에 거부한다. 난수 작업 디렉터리의 `.hinomo-private-session` 소유 표식과 기존 `.active` 잠금을 확인한 후 비활성 디렉터리만 정리한다. Preview Sample 및 중간 산출물은 완료/취소 시 정리하며, 내부 데이터 삭제가 실패하면 소유 표식과 잠금 파일을 보존하고 잠금 핸들을 해제하여 다음 시작 시 다시 정리할 수 있게 한다. 원격 자막 번역은 기본 차단하며 Job별 경고 확인 후 세션 한정 명시적 승인이 있어야 한다. 로컬 번역 실패를 원격으로 자동 폴백하지 않는다.

데스크톱의 비공개 원격 번역은 파일별로 제출한다. `subtitle.approve_private_remote`가 참이면 `approved_private_remote_origin`은 선택한 프로필의 정규화된 HTTPS 출처와 일치해야 한다. `private_remote_approval_id`는 승인 시 생성한 일회용 UUID이며 같은 앱 세션에서 재사용할 수 없다. 미리보기와 본작업은 동일한 `hardware_tier` 및 단계별 옵션을 전달한다.

원격 번역에는 HTTPS를 사용하며 HTTP는 검증된 루프백 주소에만 허용한다. `finish_reason="length"`인 응답은 잘림 오류로 처리한다. 로컬 HTTP 번역 타임아웃은 요청 Future를 폐기한 뒤 GPU 실행을 차단한다. OpenAI 호환 서버의 내부 추론 종료는 일반 HTTP 응답만으로 확인할 수 없으므로, 호출자가 해당 서버의 추론 종료를 확인한 뒤 `resume()`을 호출한다. 후속 GPU 작업은 자체 요구 VRAM에 대한 제한 시간 내 조회를 통과해야 실행된다. Engine 프로세스 트리 종료를 확인하지 못한 차단 상태는 `resume()`으로 해제할 수 없다.

M1 runtime은 직렬화 계약과 순수 정책에 따라 프로세스 트리 감독, 독립 드레인, 제한 시간 내 VRAM 회복 확인, 영속화 및 Private Mode 실행·정리를 수행한다. Windows에서는 Job Object로 Engine 트리를 관리하고 취소 유예가 끝나면 `taskkill /T /F` 및 Job Object 종료를 사용한다. Unix에서는 독립 프로세스 그룹을 종료한다. 정상 모드의 stderr는 메모리 링버퍼에 제한하며, Private Mode에서는 내용 전체를 폐기하고 진단 이벤트에서 경로를 마스킹한다.

## 개발용 모의 Engine

```sh
python tests/fixtures/mock_engine.py
```

기본 실행은 NDJSON 및 fd 격리 스모크 테스트다. Rust supervisor 통합에서는 `python tests/fixtures/mock_engine.py --serve`를 실행하고 `spec.params.mode`로 `success`, `noise_and_flood`, `oom_once`, `crash`, `hang_cancel`, `stale_attempt`, `bad_artifact`, `slow_stage`를 지정한다. `slow_stage`의 `duration_ms`는 선택 필드이며 기본값은 `1000`이다. `oom_once`의 두 번째 시도에는 `backoff` 파라미터가 필요하다.
