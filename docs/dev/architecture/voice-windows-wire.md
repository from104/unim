# 음성 입력 Windows — 와이어 계약 (W1, 동결)

상태: 동결(2026-12-10). 이 문서와 코드(`voice_wire` 모듈)를 바꿀 일이 생기면 W1 담당에게 돌려보낸다.
상위 계획: `voice-windows-port-plan.md` §2.1, 범위는 Linux 와 똑같이 전부(작은 막대·마이크 버튼·끌기·톱니 패널·마이크 고르기·Esc 멈춤·키 입력 멈춤).

## 1. 원칙

- **같은 파이프, 같은 줄 JSON, `WIRE_VERSION = 1` 유지.** 새 메시지는 새 `cmd` 이름이라 옛 수신자는 "모르는 cmd 무시"(`main.rs` 의 `unknown cmd … ignored`, TSF `parse_and_push` 의 `non-evt cmd → ignore`)로 넘긴다. 음성 미설치·구버전 섞임에서도 회귀 0.
- **`WireMsg` 는 한 글자도 안 바꿨다.** 팝업·토스트 골든 줄과 `WireMsg` 필드 순서 시험이 그대로 통과한다. 새 메시지는 별도 봉투 `VoiceFrame{v,pid,seq,+VoiceMsg}`.
- **수신 방법**: 줄을 먼저 `WireMsg` 로 읽어 `cmd` 를 본다 → `voice_wire::is_voice_cmd(cmd)` 이면 같은 줄을 `VoiceFrame` 으로 다시 읽는다. 아니면 기존 처리.
- 모든 필드 `#[serde(default)]`, 모르는 필드는 무시. 필드 추가는 `default` + 이 문서 갱신 + `WIRE_VERSION` 유지.
- JSON 키 순서는 `v, pid, seq, cmd, …필드`(기존 팝업 봉투의 `v, cmd, pid, seq` 와 다름 — 파싱은 순서 무관).
- `pid` 는 로그용이다. **신원은 연결의 커널 pid 로만** 판단한다(§5).

## 2. 사본 위치 — 왜 이렇게 했나

| 위치 | 내용 |
|---|---|
| `crates/windows/unim-tsf/src/popup_ipc.rs` | `pub mod voice_wire` (TSF 가 씀) |
| `crates/windows/unim-popup-win/src/protocol.rs` | 같은 `pub mod voice_wire` (허브가 씀) + 시험 |
| `unim-voice` (W3) | **protocol.rs 의 `voice_wire` 모듈을 그대로 복사**해 자기 쪽 드리프트 시험을 둔다 |

- 드리프트 시험 `voice_wire_module_matches_tsf_copy` 가 두 사본의 `voice_wire` 블록을 주석 제외 텍스트로 비교한다. 음성 쪽은 W3 가 같은 방식(`include_str!("../../../windows/unim-popup-win/src/protocol.rs")`)으로 시험을 추가한다.
- 공유 crate 를 만들지 않은 까닭: ① 기존 규약이 "사본 두 벌 + 드리프트 시험"이라 같은 방식이 가장 덜 침습적, ② `unim-popup-win`(Win32 GUI 바이너리)에 의존시키면 unim-voice 가 불필요한 의존을 끌고 오고, 새 crate 는 workspace·MSI·CI 변경이 따른다, ③ 모듈은 serde 외 의존이 0 이라 복사 비용이 낮다. 사본이 셋이 되는 점이 불편해지면 그때 `unim-wire` crate 로 올린다(와이어 값은 안 바뀐다).
- `state`·`action`·`reason` 상수도 같은 모듈에 있다. 상태 문자열은 Linux `crates/voice/unim-voice/src/serve.rs` 와 같음을 시험이 확인한다.

## 3. 메시지 표

방향: T=TSF(포커스 앱 안), H=허브(`unim-popup-win.exe`), V=`unim-voice.exe --serve`.

| cmd | 방향 | 필드 | 언제 |
|---|---|---|---|
| `focus` | T→H | `hwnd`(최상위 창), `password`, `doc`(문서 식별값 — `ITfDocumentMgr` 포인터와 포커스 자식 창을 섞은 값, 없으면 0. 0.5.0 추가, `#[serde(default)]`) | OnSetFocus (음성 설치 시에만) · 재포커스 없이 비밀번호 여부가 바뀔 때(같은 `doc`) |
| `blur` | T→H | `ime_off`·`ime_on`(선택, 참일 때만 실림) | 포커스가 문서 없음으로 갈 때. `ime_off`=전경 창이 그 스레드 것인 채로 `Deactivate`(입력기 전환) — 허브는 보낸 프로세스가 전경 주인인지(`ime_signal_owner_ok`, 포커스 주인의 `ime_off` 는 예외) 본 뒤 300ms 유예 뒤 듣기를 버리고(`key_interrupt` 와 무관) 작은 막대를 숨긴다. `ime_on`=문서 없는 전경 창에서 `ActivateEx` — 숨긴 막대를 되살린다(`focus` 도 되살린다). 두 표시는 연결이 없으면 허브가 떠 있을 때 연결해서 보낸다(기동은 안 함). 옛 허브는 모르는 필드를 무시한다 |
| `commit_ack` | T→H, H→V | `id`, `committed`, `reason` | `commit_text` 처리 직후. H→V 는 T 응답 전달 또는 허브가 직접 거절/시간 초과 |
| `voice_stop` | T→H | — | 듣는 중 Esc(`take_voice_stop`) |
| `voice_interrupt` | T→H | — | 듣는 중 본문·커서 키(`take_voice_interrupt`) |
| `commit_text` | H→T | `id`, `text` | `voice_commit` 을 받고 게이트를 통과했을 때, 마지막 `focus` 의 연결에만 |
| `voice_active` | H→T | `active` | 음성 상태가 바뀔 때와 `focus` 를 받은 직후(포커스 연결에만) |
| `hello` | V→H | `role:"voice"`, `version`(앱 버전 문자열) | 연결 직후 한 번 |
| `voice_state` | V→H | `state` = `loading`·`idle`·`listening`·`processing` | 상태 변화, 그리고 `hello` 직후 현재 상태 |
| `voice_level` | V→H | `level`(0~1), `speaking` | 듣는 중 약 0.1초마다 (D-Bus `Level`) |
| `voice_result` | V→H | `text`, `committed` | 구간 처리 끝 (D-Bus `Result`) |
| `voice_unrecognized` | V→H | — | 알아듣지 못함 (D-Bus `Unrecognized`) |
| `voice_model_missing` | V→H | — | 켜 달라는데 모델 없음 (D-Bus `ModelMissing`) |
| `voice_error` | V→H | `kind`, `message` | 마이크를 열지 못함. `kind` = `mic_permission`·`mic_busy`·`mic_missing`·`mic_other`(모르는 값은 `mic_other` 로 취급), `message` = 로그용 한 줄. Linux D-Bus 에는 대응 신호 없음. 옛 허브는 모르는 `cmd` 라 무시 |
| `voice_commit` | V→H | `id`, `text` | 구간 인식 끝, 입력 요청. `id` 는 음성이 올리는 번호 |
| `hotkey_status` | V→H | `ok:[combo]`, `failed:[{combo,code}]` | 시작·설정 다시 읽기 후 단축키 등록 결과. `code`=GetLastError(1409=이미 등록됨), 파싱 실패 0 |
| `voice_cmd` | H→V | `action` = `toggle`·`start`·`stop`·`cancel`·`interrupt` | 막대 마이크 버튼(`toggle`), Esc(`stop`), 키 입력 멈춤(`interrupt`) |
| `reload_config` | H→V | — | 톱니 패널·설정 앱이 설정을 바꾼 직후(2초 mtime 확인의 보강) |
| `voice_gate` | H→V | `ready` | 받아쓴 글을 넣을 칸이 있는가(커밋 게이트와 같은 판정, 없음은 300ms 늦춤). `hello` 직후와 바뀔 때. 거짓이면 V 는 꺼진·모델 읽는 중 상태의 전역 단축키를 켜기로 넘기지 않는다. 연결이 끊기면 V 는 참으로 돌린다 |
| `hotkey_blocked` | V→H | — | 넣을 칸이 없어 단축키 켜기를 무시함 — H 가 "입력할 칸이 없어요" 안내 |

- `voice_cmd` 의 하위 명령 필드 이름은 `action` 이다(`cmd` 는 봉투 태그와 겹쳐 쓸 수 없음).
- `interrupt` = Linux 의 `Cancel` 호출과 같다(이미 커밋된 글은 두고 인식·처리 중인 마지막 구간만 버림, 끈다). `cancel` 은 명시적 취소, `stop` 은 마지막 구간을 인식해 커밋하고 끈다. 의미는 D-Bus `Toggle/Start/Stop/Cancel` 과 같다.
- `reason`: 성공이면 `""`, 실패는 `password`·`stale`·`edit_failed`·`no_context`(TSF), `no_focus`·`timeout`(허브).
- **마이크 고르기·음량·신호음·연산 장치**는 와이어를 쓰지 않는다. 허브(막대 톱니 패널)가 WASAPI 장치 목록을 직접 읽고 설정 파일(`engine.voice.*`)에 쓴 뒤 `reload_config` 를 보낸다. 설정 앱도 같은 파일을 쓴다.
- `open_settings`(모델 없음 클릭)는 허브 안에서 처리한다 — 와이어 없음.
- `voice_active.active` 는 Linux `voice_client::is_active()` 와 같은 규칙: `listening`·`processing` 이 참, `loading`·`idle` 은 거짓. 허브가 `voice_stop` 을 음성에 넘기는 즉시 `STOPPING` 으로 보고 다음 `listening` 까지 거짓으로 보낸다(끈 직후 Esc 가 앱에서 먹히지 않게). 음성 연결이 끊기면 거짓.

## 4. 흐름

### 4.1 토글 → 듣기 → 커밋 → ack

```
단축키/마이크버튼     V                    H                         T(포커스 앱)
   │ RegisterHotKey──▶│                    │                          │
   │                  │ voice_state{listening}──▶│ ──voice_active{true}──▶│ (set_voice_active)
   │                  │ voice_level…(0.1s)──────▶│ 막대 갱신
   │  (말함, 쉼 2초)  │ voice_commit{id,text}──▶│ 게이트: GetForegroundWindow()==마지막 focus.hwnd
   │                  │                    │ ──commit_text{id,text}──▶│ 게이트(문맥·낡음·비밀번호)→삽입
   │                  │                    │◀──commit_ack{id,true,""}──│
   │                  │◀──commit_ack{id,true,""}──│
   │                  │ voice_result{text,committed:true}──▶│ 막대 "입력됨"
```

- `commit_ack` 가 1.5초 안에 없으면 허브가 `commit_ack{committed:false, reason:"timeout"}` 을 음성에 보낸다. 재시도하지 않는다(중복 입력 방지).
- 음성은 `commit_ack` 결과로 `voice_result.committed` 를 정한다.

### 4.2 포커스 변경

```
T(새 앱)──focus{hwnd,password:false}──▶H   (연결의 커널 pid 를 포커스 주인으로 기록, 이전 주인 대체)
H──voice_active{현재 상태}──▶T            (듣는 중이면 새 앱의 엔진이 Esc/키 멈춤을 켠다)
T(이전 앱)──blur──▶H                      (주인이면 기록 해제)
H──voice_active{false}──▶T(이전 앱)       (보낼 수 있으면. 못 보내도 무해: 그 엔진은 다시 focus 때 갱신)
```

### 4.3 비밀번호 칸

```
T──focus{hwnd,password:true}──▶H          (허브: 막대 "비밀번호 칸" 표시, 커밋 거절 준비)
V──voice_commit──▶H ──commit_ack{false,"password"}──▶V   (허브는 password=true 면 commit_text 를 보내지 않음)
```
- `focus.password` 는 빠른 거절용 캐시일 뿐이다. TSF 는 `commit_text` 를 받을 때 READ 세션으로 **다시 검사**하고 걸리면 `commit_ack{false,"password"}`.

### 4.4 Esc 멈춤

```
T(엔진: voice_active=true, 맨 Esc → 소비 + take_voice_stop)──voice_stop──▶H
H──voice_cmd{action:"stop"}──▶V     (+ 허브가 STOPPING 처리해 voice_active{false} 를 T 에 보냄)
V: 마지막 구간 인식 → voice_commit → … (4.1) → voice_state{idle}
```

### 4.5 키 입력 멈춤 (`engine.voice.key_interrupt = stop`)

```
T(엔진: 본문·커서 키가 평소대로 처리됨 + take_voice_interrupt)──voice_interrupt──▶H
H──voice_cmd{action:"interrupt"}──▶V   (V: Cancel 과 같음 — 진행 중 구간 버림, 끔)
H──voice_active{false}──▶T
```

### 4.6 모델 없음 막대 클릭

```
(단축키/버튼) V: 모델 없음 → voice_model_missing──▶H
H: 막대 "모델 없음 — 눌러서 설정" 표시 (voice_state 는 idle 유지)
사용자 클릭 → 허브가 설정 앱을 음성 카드로 연다(허브 내부 처리, 와이어 없음)
```

### 4.6.1 마이크 열기 실패

```
(단축키/버튼) V: 마이크 열기 실패 → voice_error{kind,message}──▶H;  V: idle 로 돌아감(voice_state)
H: 큰 막대를 주황 안내 모양으로 6초, 두 줄 글(kind 별). mic_permission 만 클릭 가능 →
   `ms-settings:privacy-microphone` 을 ShellExecute(막대는 포커스를 받지 않음). 나머지는 클릭 투과.
```

### 4.7 단축키 등록 실패 토스트

```
V 시작/reload_config → RegisterHotKey 결과 ──hotkey_status{ok:[…],failed:[{combo,code}]}──▶H
H: failed 가 비어 있지 않으면 토스트(기존 toast 창 재사용, 본문에 combo·원인). 같은 failed 반복 시 3초 중복 억제는 토스트 기존 규칙.
```

### 4.8 허브가 음성을 띄우고 연결을 맞이함

```
H: CreateProcess(unim-voice.exe --serve) → 자식 pid 기억
V──hello{role:"voice",version}──▶H   (연결의 커널 pid == 자식 pid 일 때만 voice 로 인정)
V──voice_state{현재}──▶H             (허브가 막대·voice_active 를 초기화)
H──(필요 시)reload_config──▶V
```

## 5. 파이프 보안 (필수 — 구현 단계가 지켜야 할 규칙)

파이프 SDDL 은 Everyone·AppContainer·Low-IL 쓰기를 허용하므로(`PIPE_SDDL`) 메시지 안의 값은 신뢰하지 않는다.

1. **voice 역할**: `hello{role:"voice"}` 는 연결의 커널 pid(`GetNamedPipeClientProcessId`)가 **허브가 띄운 자식 pid** 와 같을 때만 인정한다. 손으로 띄운 디버그 실행은 `QueryFullProcessImageNameW` 가 `<VoiceDir>\unim-voice.exe` 와 같고 보통 무결성 이상일 때만 인정한다. 인정 못 받은 연결의 `voice_*`·`hotkey_status`·`hello` 는 모두 버리고 로그만 남긴다. 한 번에 voice 연결은 하나.
2. **focus/ack 의 주인**은 메시지 안의 `pid` 가 아니라 **연결의 커널 pid** 로 기록한다. `commit_text`·`voice_active` 는 마지막 `focus` 를 보낸 **연결**에게만 보낸다. `commit_ack`·`voice_stop`·`voice_interrupt` 는 그 포커스 주인 연결에서 온 것만 인정한다(남의 연결이 보낸 것은 버림).
3. **커밋 게이트(허브)**: `voice_commit` 때 `GetForegroundWindow()` 가 마지막 `focus.hwnd` 와 **같을 때만** `commit_text` 를 보낸다. HWND 만 비교한다(UWP 처럼 프레임 창과 입력 프로세스가 다른 호스트를 pid 비교로 잘못 거부하지 않도록). 다르면 즉시 `commit_ack{false,"no_focus"}`. `focus.password=true` 면 `commit_ack{false,"password"}`.
4. **커밋 게이트(TSF)**: `commit_text` 는 그 전에 `focus` 를 보낸 적이 있는 연결로만 받는다(현재 reader 가 허브 연결). 문맥 없음 `no_context`, 낡은 포커스 `stale`, 비밀번호 `password`(READ 세션 재검사), 삽입 실패 `edit_failed`.
5. **voice → 포커스 앱 한 방향 통제**: `commit_text`·`voice_active` 는 허브만 만든다. 음성이 허브를 거치지 않고 TSF 에 직접 쓰는 길은 없다.
6. 한 줄 최대 `MAX_LINE_BYTES`(1 MiB) 기존 한도 그대로. `commit_text.text` 가 너무 길면(허브 판단으로 4096자 초과) 거절 `edit_failed` 가 아닌 로그만 — 구현 단계 재량.
7. 이 검증이 구현에서 어렵다고 판명되면 음성 전용·SDDL 을 좁힌 별도 파이프로 바꾼다(와이어 값은 그대로).

## 6. 구현 단계별 맡을 곳

| 단계 | 쓰는 것 |
|---|---|
| W3 음성 exe | V 쪽 송신(`hello`·`voice_*`·`hotkey_status`·`voice_commit`·`hotkey_blocked`)·수신(`commit_ack`·`voice_cmd`·`reload_config`·`voice_gate`), `voice_wire` 복사 + 드리프트 시험 |
| W4/W9 허브·막대 | H 쪽 전부(연결 신원·focus 기록·게이트·ack 시간 초과·`voice_active` 중계·토스트) |
| W5/W10 TSF | `focus`·`blur`·`commit_ack`·`voice_stop`·`voice_interrupt` 송신, `commit_text`·`voice_active` 수신(`rev_drain` 에서 팝업 stale 판정보다 앞에서 분기), 엔진 훅 3종 |
| W6 설정 | 설정 파일만 씀. `reload_config` 는 허브가 보낸다(설정 앱은 와이어 불필요) |

## 7. 열린 질문

- `hello.version` 이 허브 버전과 다를 때 정책(로그+토스트 vs 거부)은 W4 가 정한다 — 와이어는 문자열만 제공.
- `voice_level` 빈도(약 10Hz)는 허브 막대가 소화 가능한지 W9 에서 확인, 필요하면 V 가 간격을 늘린다(와이어 변경 없음).
