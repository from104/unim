# 음성 입력 Windows 이식·패키징 계획 (1차 시험판)

- 작성: 2026-12-01, 기준 브랜치 `from104/feat-voice-module` (`9757e77`)
- 요청: 기현님 "윈도우 쪽 패키징을 해서 회사 컴에서 시험하고 싶어." 회사 PC = Windows 11 + 내장 GPU.
- 상위 문서: `voice-input-plan.md`(§2·§5.6~§5.11), `docs/dev/architecture/IME_BEHAVIOR.md` §3.13, `docs/dev/windows/popup-renderer-design.md`
- 표기: **[확인]** = 코드에서 확인(file:line), **[미확인→Sx]** = spike Sx 에서 확정할 것.

---

## 0. 출발점 — 지금 Windows 쪽 구조 (사실)

| 항목 | 사실 | 근거 |
|---|---|---|
| 엔진 위치 | **DLL 안**. 호스트 앱 프로세스마다 `unim_tsf.dll` 이 엔진을 따로 가진다. 데몬 없음 | [확인] `crates/windows/unim-tsf/Cargo.toml` `unim = { path = ".." }` |
| 프로세스 사이 통신 | **명명 파이프** `\\.\pipe\unim-popup-win.<세션ID>`, 줄 단위 JSON(`WIRE_VERSION=1`), SDDL 이 AppContainer·Low-IL 쓰기 허용 | [확인] `crates/windows/unim-tsf/src/popup_ipc.rs:33-36`, `crates/windows/unim-popup-win/src/pipe_server.rs:1-6` |
| 허브 | `unim-popup-win.exe` = 세션당 1개, 로그인 때 HKLM Run 으로 상주 + TSF 가 없으면 띄움(AppContainer 면 생략) | [확인] `packaging/windows/wix/unim.wxs:260-283`, `popup_ipc.rs:1172-1340` |
| TSF 연결 시점 | **게으름** — worker 는 `Render`·`Hide`·`Toast` 명령을 받을 때만 연결한다. 팝업·토스트를 안 띄운 앱은 연결이 없다 | [확인] `popup_ipc.rs:434-570, 777, 1100-1140` |
| 32비트 호스트 | `unim_tsf32.dll` 도 MSI 에 실림. 설치 경로는 `RegGetValueW(HKLM\SOFTWARE\atit.org\UNIM)` 로 읽는데 WOW64 플래그가 없다 → 32비트 프로세스는 `WOW6432Node` 를 본다 | [확인] `unim.wxs:209`, `popup_ipc.rs:1161,1282-1290` |
| IMM32 | `unim-imm32` 는 MSI 에 안 실린다(진단용 빌드만) → **이번 이식 범위 밖** | [확인] `windows-msi.yml:108-112` |
| 역방향(렌더러→TSF) | 렌더러는 "owner"(마지막 render 를 보낸 연결)에게만 보낸다 → TSF reader → `RevChannel` → `PostMessageW(WM_UNIM_REV)` → TSF STA 스레드의 `rev_wnd_proc` → `rev_drain_and_apply` → `key_handler::apply_reverse_event` → `CompositionManager::insert_text`(RW edit session) | [확인] `crates/windows/unim-popup-win/src/main.rs:177-262`, `pipe_server.rs:442`, `crates/windows/unim-tsf/src/text_service.rs:2713-2960`, `composition.rs:691` |
| 모르는 cmd | 렌더러는 모르는 `cmd` 를 로그만 남기고 무시 → 새 cmd 추가는 하위 호환 | [확인] `crates/windows/unim-popup-win/src/main.rs:302` |
| 포커스 안 뺏는 창 | `WS_EX_NOACTIVATE\|TOPMOST\|TOOLWINDOW\|LAYERED`(+토스트는 `TRANSPARENT` 클릭 투과) | [확인] `crates/windows/unim-popup-win/src/window.rs:98`, `toast.rs:104-108` |
| 비밀번호 판정 | `input_scope::focus_is_password`(OnSetFocus), `context_is_password`(edit session) | [확인] `crates/windows/unim-tsf/src/input_scope.rs:29,90` |
| 엔진 음성 훅 | `set_voice_hotkeys`·`take_voice_toggle`·`set_voice_active`·`take_voice_stop`·`take_voice_interrupt` 모두 **호스트 옵트인**. TSF 는 안 켬 → Win+Shift+A 는 지금 앱으로 통과 | [확인] `crates/core/unim/src/input_engine/engine.rs:861-921`, IME_BEHAVIOR §3.13 |
| unim-voice 의 Linux 의존 | `unim-dbus`(커밋·신호음), `zbus`(서비스), 녹음 자식 프로세스(`pw-record` 등), 모델 경로 `/usr/share` | [확인] `crates/voice/unim-voice/Cargo.toml`, `serve.rs:23,287,322,414-418`, `capture.rs:103`, `model_path.rs:10-15` |
| transcribe-cpp-sys 의 Windows | MSVC 최적화 강제, MAX_PATH 회피 junction, `dynamic-backends`(=shared DLL + CPU ISA 변형 + 보수적 x86 바닥), `TRANSCRIBE_CMAKE_ARGS` 통과 | [확인] `~/.cargo/registry/.../transcribe-cpp-sys-0.4.1/bindings/rust/sys/build.rs:18-36,137-168,241-260,485-495` |
| MSI | WiX 3, 단일 Feature `Complete`, perMachine x64, unim-voice 미포함 | [확인] `unim.wxs:27-46,385-398` |
| CI | `windows-msi.yml` — push 는 main/develop/태그만, feat 는 **PR 로만**. PR 경로 필터에 `crates/voice/unim-voice/**` 없음. `-Dwarnings` | [확인] `.github/workflows/windows-msi.yml:1-48,108-119` |
| 로컬 VM | win11: CPU 6코어 host-passthrough, **비디오 virtio 3D 없음(Vulkan 불가)**, 소리 ich9+spice(실마이크 없음) | [확인] `virsh dumpxml win11` |

**결론**: Windows 에는 "데몬 = 마지막 포커스 컨텍스트로 커밋" 이 없다. 그 역할을 **popup-win(세션 허브) + 포커스를 가진 TSF 인스턴스**가 나눠 맡는다. 받아쓴 글 넣기는 이미 있는 "팝업 클릭 → 역방향 → edit session" 길을 그대로 탄다.

---

## 1. 1차 시험판 범위

목표: 회사 PC 에서 **단축키로 켜고 말하면 포커스된 칸(UNIM 이 켜진 TSF 앱)에 글이 들어간다.** 시험 대상 모델을 직접 고를 수 있다.

| 기능 | 1차 | 미룸(2차) | 까닭 |
|---|---|---|---|
| unim-voice.exe (Vulkan+CPU 자동) | **넣음** | | 핵심 |
| 마이크 캡처(WASAPI, 시스템 기본 마이크) | **넣음** | 마이크 고르기 | 기본 마이크면 시험 충분 |
| 단축키 켜기/끄기, 쉼 자동 구간 커밋·오래 조용하면 저절로 끔 | **넣음** | | Linux 와 같은 상태기계 재사용 |
| TSF 커밋 + 비밀번호 차단 + 포커스 게이트 | **넣음** | | 핵심 |
| 받아쓴 글 앞 자동 띄어쓰기 | **넣음**(같은 edit session 에서 커서 앞 1글자 읽기) | | 구음장애 파인튠은 끝 공백이 없어 실사용에 필요 |
| 신호음(시작·끝) | **넣음** | | `PlaySoundW` 메모리 WAV, 작음 |
| 큰 막대(듣는 중·인식 중·결과·실패, 클릭 투과) | **넣음** | | 상태를 모르면 시험 불가 |
| 늘 떠 있는 작은 막대·마이크 버튼·끌어 옮기기·톱니 패널 | | 미룸 | 클릭 받는 창 + 포커스 불변식 검증이 따로 큼 |
| Esc = 중지, 키 입력 → 멈춤(§5.11) | | 미룸 | TSF 에 `set_voice_active` 공급(허브 상태 구독) 필요 |
| 모델 받기 동의창(§5.9)·카탈로그(§5.10) | | 미룸 | Linux 도 미구현. 1차는 스크립트 |
| 모델 파일 직접 지정 | **넣음** (`engine.voice.model`, 결정 D3) | | 기현님 파인튠 시험 필수 |
| 연산 장치 설정(`engine.voice.backend`) | 값 읽기만(설정 파일) | 설정 앱 UI | 키는 이미 있음(`crates/core/unim/src/config.rs:791`) |
| UNIM 이 아닌 입력기·비 TSF 앱으로 넣기(SendInput 대체) | | 미룸 | 비밀번호 판정 불가, 한글 조합과 충돌 |
| 부분 결과 preedit | | 미룸 | Linux 도 2차 |

---

## 2. Windows 구조

```
[Ctrl+Alt+Space] ─RegisterHotKey─▶ unim-voice.exe --serve   (로그인 시 상주, 모델은 첫 토글에 로드)
                                 │ WASAPI 마이크 → 16kHz mono → VAD → transcribe(Vulkan|CPU)
                                 │ 파이프 클라이언트 (role=voice)
                                 ▼
                 unim-popup-win.exe (세션 허브, 이미 상주)
                   ├─ 음성 막대 렌더 (voice_state / voice_level / voice_result)
                   ├─ 포커스 주인 추적 (TSF 가 보낸 focus)
                   └─ voice_commit → 포커스 주인 연결로 역방향 commit_text
                                 ▼
                 unim_tsf.dll (포커스 가진 앱 안, STA 스레드)
                   WM_UNIM_REV → 게이트(비밀번호·낡은 포커스) → 조합 확정 → 띄어쓰기 판단
                   → InsertTextAtSelection (RW edit session) → commit_ack
```

- **별도 파이프를 새로 파지 않는다**: TSF 가 이미 popup-win 에 붙는 유일한 길이고, 막대도 popup-win 이 그린다(Linux 의 "unim-voice 상태 SoT, 렌더러는 환경별" 원칙 §5.6 과 같음). 와이어는 **새 cmd 추가 + `WIRE_VERSION` 1 유지**(모르는 cmd 무시가 확인됨). 사본 두 벌(`popup_ipc.rs` ↔ `protocol.rs`)과 드리프트 시험(`popup_ipc.rs:1489-1505`)을 함께 고친다.
- **unim-voice 는 누가 띄우나**: 음성 MSI 가 HKLM Run `UnimVoice` = `"[VOICEDIR]unim-voice.exe" --serve` 를 둔다(보통 무결성, 사용자 세션 — 마이크·모델 접근 가능). TSF·popup-win 이 띄우지 않는다(AppContainer·Low-IL 호스트에서 띄우면 마이크·`%LOCALAPPDATA%` 접근이 막힘). 모델은 첫 토글 때 올리고 계속 둔다(Linux 와 같음, 상주 메모리 증가는 첫 사용 후부터).

### 2.1 파이프 메시지 (새로 추가)

| 방향 | cmd / evt | 필드 | 언제 |
|---|---|---|---|
| TSF → 허브 | `focus` | `pid`, `hwnd`(최상위), `password` | OnSetFocus (음성 모듈 설치 시에만, 아래 §3.4) |
| TSF → 허브 | `blur` | `pid` | 포커스가 문서 없음으로 갈 때 |
| TSF → 허브 | `commit_ack` | `id`, `committed`, `reason`(`password`·`stale`·`edit_failed`·`no_context`) | commit_text 처리 직후 |
| voice → 허브 | `hello` | `role:"voice"`, `version` | 연결 직후 (버전 다르면 허브가 로그+토스트) |
| voice → 허브 | `voice_state` / `voice_level` / `voice_result` / `voice_unrecognized` | Linux D-Bus 시그널과 같은 값 | 상태 변화 |
| voice → 허브 | `voice_commit` | `id`, `text` | 구간 인식 끝 |
| 허브 → TSF (역) | `commit_text` | `id`, `text` | voice_commit 을 받으면 포커스 주인에게 |
| 허브 → voice (역) | `commit_ack` | 위와 같음 | TSF 응답 전달, **1.5초 안에 없으면 `committed=false, reason=timeout`** |

허브의 포커스 게이트: `voice_commit` 때 `GetForegroundWindow()` 가 마지막 `focus` 의 `hwnd` 와 같아야 보낸다. TSF 는 `hwnd` 를 기존 `current_foreground_hwnd()`(`popup_ipc.rs:595`)로 구해 보내고, 허브는 **HWND 만 비교한다**(pid 비교는 UWP 처럼 프레임 창과 입력 프로세스가 다른 호스트를 잘못 거부하므로 쓰지 않는다 — UWP 동작은 [미확인→S3]). 다르면 바로 `commit_ack(false, "no_focus")` → 막대 "입력칸을 눌러 주세요"(Linux 와 같은 문구). 재시도하지 않는다(중복 입력 방지).

**파이프 보안 (필수)**: 파이프 SDDL 은 Everyone·AppContainer·Low-IL 쓰기를 허용한다(`popup_ipc.rs:36`). 그대로 두면 아무 샌드박스 프로세스나 `voice_commit` 으로 포커스된 앱에 글을 치거나, 가짜 `focus` 로 받아쓴 말을 가로챌 수 있다. 그래서:
- 허브는 연결마다 커널이 확인해 주는 pid(`GetNamedPipeClientProcessId`, 이미 `pipe_server.rs:289-291` 에서 구함)로 **`hello{role:"voice"}` 를 보낸 쪽이 설치 폴더의 `unim-voice.exe` 이고 보통 무결성 이상인지** 확인한다(`QueryFullProcessImageNameW` + 토큰 무결성). 아니면 그 연결의 voice 명령은 모두 버리고 로그.
- `commit_ack` 와 `focus` 의 주인은 메시지 안의 `pid` 필드가 아니라 **연결의 커널 pid** 로 기록한다. `commit_text` 는 마지막 `focus` 를 보낸 **연결**에게만 보낸다.
- 이 검증이 S2 에서 구현이 어렵다고 판명되면, 음성 전용으로 SDDL 을 좁힌 별도 파이프(보통 무결성 이상 쓰기만)를 두는 안으로 바꾼다.

---

## 3. 구성요소별 설계

### 3.1 unim-voice Windows 빌드

| 항목 | 설계 | 상태 |
|---|---|---|
| 툴체인 | MSVC(`x86_64-pc-windows-msvc`), GHA `windows-2022` | transcribe-cpp-sys 가 MSVC 경로를 명시 지원 [확인] |
| 백엔드 포장 | **`dynamic-backends` 기능 사용 권장**: `transcribe.dll` + `ggml-cpu-*.dll`(ISA 변형) + `ggml-vulkan.dll` 을 exe 옆에 둔다 | build.rs `stage_windows_dlls` [확인] |
| 왜 정적 빌드가 아닌가 | ① 정적 빌드는 `GGML_NATIVE` 가 기본 ON 으로 **CI 러너 CPU 에 맞춰 컴파일** → 회사 PC 에서 잘못된 명령(SIGILL) 위험 ② Vulkan 을 정적으로 묶으면 `vulkan-1.dll` 이 **실행 시작 의존**이 되어 Vulkan 런타임 없는 PC(=로컬 VM)에서 exe 가 아예 안 뜰 수 있음 | ① [확인] CMakeLists 159-177 ② [미확인→S1] |
| 대안 | 정적 + `TRANSCRIBE_CMAKE_ARGS=-DTRANSCRIBE_X86_CONSERVATIVE=ON` + Vulkan 지연 로드(`/DELAYLOAD:vulkan-1.dll`) | S1 이 dynamic 에서 막히면 |
| Cargo | `crates/voice/unim-voice/Cargo.toml` features 에 `dynamic-backends = ["transcribe-cpp/dynamic-backends"]` 추가(안전 크레이트가 `["shared", "transcribe-cpp-sys/dynamic-backends"]` 로 넘김 [확인] `transcribe-cpp-0.4.1/Cargo.toml`). **S0 에서는 먼저 지금 의존성 그대로 MSVC 빌드를 시도한다** — `unim-dbus` 는 이미 `WIN_CRATES`(`Makefile:519`)라 Windows 에서 컴파일된다. 막히는 것만 가른다. `unim-dbus`·`zbus`·`tokio` 는 `[target.'cfg(unix)'.dependencies]` 로, Windows 전용 `windows`·`cpal` 은 `[target.'cfg(windows)'.dependencies]` | 버전 고정 `=0.4.1` 두 크레이트 유지(§5.2) |
| Vulkan SDK in CI | LunarG SDK 설치 단계(버전 고정, `glslc` 포함, 캐시) → `VULKAN_SDK` 설정. 공개 액션(`humbletim/setup-vulkan-sdk` 류) 또는 공식 설치기 무인 설치 중 택1 | [미확인→S1] 소요 시간·캐시 크기 |
| 빌드 시간 | ggml Vulkan 셰이더 생성이 커서 **본 MSI 작업과 다른 job** 으로 분리 | |
| 경고 | `-Dwarnings` — Linux 전용 코드는 `cfg` 로 가르고, 안 쓰는 항목은 `cfg_attr(not(..), allow(dead_code))` (메모리: MSI CI 3계층 실패 이력) | |

### 3.2 unim-voice 소스 나누기 (Linux 동작 불변)

| 파일 | 변경 |
|---|---|
| `crates/voice/unim-voice/src/serve.rs:175-435` | 상태기계(`start`·`stop`·`on_audio`·`process`)는 그대로 두고 **바깥 두 접점만 트레잇으로**: `Transport`(명령 받기·상태/레벨/결과 알리기)와 `Committer`(`commit(text) -> Result<bool>`, 지금 `serve.rs:414`). Linux = 기존 zbus 구현을 `serve_dbus.rs` 로 옮김, Windows = `serve_pipe.rs`(popup-win 파이프 클라이언트, `commit_ack` 를 `id` 로 기다림, 1.5초 제한) |
| `crates/voice/unim-voice/src/capture.rs` | `Capture` 를 트레잇화. Linux = 지금 자식 프로세스 구현. Windows = `capture_wasapi.rs`(cpal, 공유 모드, 장치 기본 형식 → 모노 다운믹스 → 16 kHz 리샘플). 시험용 가짜 마이크 `UNIM_VOICE_CAPTURE_WAV=<경로>`(Linux `UNIM_VOICE_CAPTURE_CMD` 대응) |
| `crates/voice/unim-voice/src/audio.rs` | 리샘플러 추가(48k→16k 는 1/3 FIR 데시메이션, 그 밖의 비율은 선형 또는 `rubato` — 결정은 구현 때, 정확도는 녹음 파일 CER 로 확인) |
| 신호음 `serve.rs:287,322` | `beep` 모듈로 감싸 Linux = `unim_dbus::beep::announce_voice`, Windows = 같은 두 음(G5→D6, 80 ms)을 메모리 WAV 로 만들어 `PlaySoundW(SND_MEMORY\|SND_ASYNC)`. 시작음은 마이크 열기 **전**에 끝나게(§3.13 규약 유지) |
| `crates/voice/unim-voice/src/model_path.rs:10-15` | Windows 탐색 경로 = `%LOCALAPPDATA%\unim\models\`(`dirs::data_local_dir`, 로밍 안 되게) → 설치 폴더 `models\`. 순서: `--model` > `engine.voice.model`(D3) > 탐색 |
| 단축키 | Windows 전용 `hotkey.rs`: `engine.voice.toggle_keys` 를 코어 `parse_atf_hotkey` 로 읽어 `RegisterHotKey(MOD_CONTROL\|MOD_ALT\|MOD_NOREPEAT, VK_SPACE)` 등으로 변환. 실패(1409 이미 등록)면 로그 + 허브 토스트 "단축키를 쓸 수 없음" |
| `crates/voice/unim-voice/src/main.rs:203` | `--wav` 모드의 커밋 클라이언트도 `cfg(unix)` 로. Windows `--wav` 는 인식 결과를 표준 출력에만(S0 탐침용) |
| 로그 | `%TEMP%\unim-voice.log`(popup-win 로그와 같은 방식) |

### 3.3 마이크

- **cpal(WASAPI 공유 모드)** 권장 — 시스템 빌드 의존 없음(windows 크레이트만), Linux 는 지금 자식 프로세스 방식을 그대로 둔다.
- 녹음 중일 때만 연다(§2.2 원칙). 연 직후 장치 오류·형식 실패는 `error` 상태 + 막대 "마이크를 열 수 없음".
- **Windows 개인정보 설정** "데스크톱 앱이 마이크에 액세스" 가 꺼져 있으면 무음(오류 없이 0 신호)일 수 있다 → 레벨이 3초간 완전 0 이면 막대에 "마이크 권한 확인" 안내. 회사 PC 그룹 정책으로 막혔을 수 있음 [미확인→S0].

### 3.4 TSF — 받아쓴 글을 포커스된 칸에 넣기 (가장 어려운 부분)

**A. 포커스 알리기 (`focus`)**
- 지금은 팝업을 연 적 없는 앱은 파이프 연결이 없다 → 받아쓴 글을 받을 길이 없다. **음성 모듈이 설치된 PC 에서만**(HKLM `SOFTWARE\atit.org\UNIM\Voice` 존재, 프로세스 시작 시 1회 읽어 캐시) OnSetFocus 에서 `focus{pid,hwnd,password}` 를 `try_send` 한다. worker 가 필요하면 연결한다(기존 비차단 불변식 그대로: IME 스레드는 `try_send` 만).
- 32비트 DLL 도 같은 변경을 받는다. `Voice` 키는 32비트 프로세스가 `WOW6432Node` 를 보므로, 읽을 때 `RRF_SUBKEY_WOW6464KEY` 를 주거나 음성 MSI 가 두 보기 모두에 쓴다(기존 `InstallDir` 읽기와 같은 함정 — 그쪽도 32비트에서 실제로 읽히는지 함께 확인).
- 음성 모듈이 없으면 동작이 지금과 비트 단위로 같아야 한다(회귀 0 의 기준).
- 변경 위치: `crates/windows/unim-tsf/src/popup_ipc.rs:365-590`(`Cmd::Focus` 추가·`PopupClient::send_focus`), OnSetFocus 처리부(`text_service.rs` 의 ITfThreadMgrEventSink 구현 — 포커스 비밀번호 판정 `input_scope.rs:29` 결과 재사용).

**B. 받기 (`commit_text`)** — 팝업 클릭과 같은 길
1. reader 가 `RevEvent::CommitText{id,text}` 로 파싱(`popup_ipc.rs:186` enum, `protocol.rs:141` 사본) → `RevChannel` → `WM_UNIM_REV`.
2. `rev_drain_and_apply`(`text_service.rs:2917`) → `key_handler::apply_reverse_event`(`key_handler.rs:1517`). 이 함수는 **맨 앞에서 팝업용 stale 판정**(`last_owner/last_seq`, 1537 부근)으로 이벤트를 버린다 → `CommitText` 는 **그 판정보다 앞에서 따로 분기**해야 한다(팝업 render 와 무관). 별도 함수 `apply_voice_commit` 로 두는 것을 권장.
3. 게이트 (하나라도 걸리면 넣지 않고 `commit_ack(false, reason)`):
   - 문맥 없음: `last_context` 가 `None` 이면 `no_context`(팝업 경로는 이때 조용히 버린다 — `key_handler.rs:1663-1667`. 음성은 ack 로 알린다).
   - 낡은 포커스: `ITfThreadMgr::GetFocus()` 의 문서와 `last_context` 의 문서가 다르면 `stale`.
   - 비밀번호/PIN: `context_is_password(ctx, ec)`(`input_scope.rs:90`, READ 세션) → `password`. 팝업 클릭 경로에는 이 검사가 없다(한자 팝업은 비밀번호 칸에서 안 뜨므로) — **음성은 새로 넣는다**. OnSetFocus 캐시만 믿지 않는다(Linux §2.1 필수 조건 1 과 같은 강도).
4. 조합 확정: 팝업 클릭 경로는 남은 조합을 `end_composition` 으로 끝내기만 한다(`key_handler.rs:1654-1656`) — 팝업이 조합 글자를 이미 소비했기 때문. 음성은 조합 중 글자("한")를 **살려서** 확정해야 하므로 키 경로의 `commit_for_passthrough`(`text_service.rs:355-385`) 순서를 그대로 쓴다: 영문 보유면 `confirm_english_hold` → 조합 있으면 `end_composition_with_text(preedit)` → 조합 없이 preedit 만 있으면(오버레이 폴백) `insert_text(preedit)` → 오버레이 창 숨김 → `engine.remove_preedit()` → ATF 키 버퍼 비움. 이 함수는 `TextService` 메서드라 rev 창에서 못 부른다 → 필요한 것(`composition_mgr`·`preedit_window`·`atf_state`, 모두 `RevWndContext` 에 있음)을 인자로 받는 **자유 함수로 추출**해 두 곳이 같이 쓴다. Linux 에서 겪은 "조합창이 남아 다시 커밋" 류 결함(§5.3)을 막는 핵심 단계.
5. 띄어쓰기: 커서 앞 1글자는 TSF 가 이미 쓰는 `ReadSelectionEditSession`(`composition.rs:1606`, `key_handler.rs:448-459` 에서 `engine.set_surrounding_text` 로 공급)으로 읽고, 코어 `char_before_cursor`(`crates/core/unim/src/input_engine/surrounding.rs:191`)로 판단한다. 4단계에서 조합을 확정했으면 그 마지막 글자가 커서 앞 글자다(Linux 규칙과 같음). 규칙 본체는 지금 `unim-dbus` 의 `service.rs::voice_leading_space` 에 있으니 **코어(`crates/core/unim/src/`)의 순수 함수로 옮겨** 데몬과 TSF 가 공유한다(코어에 플랫폼 의존 없음 — AGENTS.md 준수).
6. 삽입: `CompositionManager::insert_text`(`composition.rs:691-700`)는 지금 `TF_ES_READWRITE|TF_ES_SYNC` 한 번만 요청하고 결과를 `note_edit_result` 로 기록만 한다(비동기 재시도 없음). 팝업 클릭이 이 길로 동작하므로 1차는 **그대로 쓰고**, 실패(`edit_failed`)를 ack 로 돌려준다. 실패가 S3 에서 실제로 나오는 호스트가 있으면 그때 `TF_ES_ASYNC` 재요청 + DoEditSession 안에서 ack 를 추가한다.
7. 조합 미지원 호스트(`composition_unsupported`)·`fallback_pending`·`suppress_cuas_learn`: 팝업 클릭은 이 값을 넘겨받아 Enter 와 같은 확정 경로를 탄다(`key_handler.rs:1625` 부근). 음성의 4단계도 이 호스트에서 같은 폴백을 타야 하는지는 [미확인→S3] — Windows Terminal·CUAS 앱(카톡·한컴)에서 실측 후 결정.
8. `commit_ack(true)`.

**C. 호스트별 예상 (전부 [미확인→S3] — VM 시험 목록)**

| 호스트 | 예상 | 대비 |
|---|---|---|
| 메모장·워드패드·Office | 정상 | 기준 앱 |
| Chrome/Edge | `InsertTextAtSelection` 은 정상 예상. (SetText 캐럿 뒤 미반영 이슈는 ATF 치환 경로 얘기) | 실패 시 `synth_input`(대상③ 방식) 재사용 검토 |
| 카카오톡·한컴 | CUAS 경유 | `composition_unsupported` 호스트는 기존 폴백 경로 확인 |
| Windows Terminal·콘솔 | 조합 미지원 호스트 | 같은 폴백. 안 되면 1차 "미지원" 명시 |
| 관리자 권한 앱 | 높은 무결성 TSF → 보통 무결성 파이프 연결은 가능 예상 | 안 되면 미지원 명시 |
| UNIM 이 아닌 입력기 활성 | 포커스 알림 없음 → `no_focus` | 막대 "UNIM 입력기에서만 동작" |

### 3.5 단축키

- **Win+H 는 OS 소유 — 건드리지 않는다**(§5 결정 그대로).
- **Win+Shift+A 는 Windows 11 기본 단축키다** — "Windows 팁에 포커스 주기"(Microsoft 지원 문서 *Keyboard shortcuts in Windows*, 2026-12-01 조회). 팁이 있을 때만 동작하지만 OS 가 쥔 조합이라 `RegisterHotKey` 가 실패하거나 OS 동작과 겹칠 수 있다. → **Windows 기본값은 `Ctrl+Alt+Space` 를 제안**(같은 문서에 할당 없음. 앱별 충돌은 S0·S5 에서 확인). 구현은 `VoiceConfig::default` 의 `toggle_keys` 를 `cfg!(windows)` 로 가른다(플랫폼 API 의존이 아닌 상수 선택이라 코어 규칙 위반 아님) — 결정 D4.
- 방식: **unim-voice 의 `RegisterHotKey`(전역)** — UNIM 이 아닌 앱에 포커스가 있어도 켜고 끌 수 있고, TSF 키 처리(엔진 훅)를 건드리지 않는다. 엔진 `set_voice_hotkeys` 는 Windows 에서 계속 꺼 둔다(이중 처리 방지). 키 반복은 `MOD_NOREPEAT` 로 막는다. 저수준 키보드 훅은 쓰지 않는다(Defender·보안 제품 반응).

### 3.6 막대

- **popup-win 에 `voice_bar.rs`** 추가 — `toast.rs` 의 창(NOACTIVATE·TOPMOST·TOOLWINDOW·LAYERED·TRANSPARENT 클릭 투과, D2D)을 본뜬다. 1차는 클릭을 받지 않으므로 포커스 불변식이 토스트와 같은 수준으로 보장된다.
- 모양·색·문구는 Linux 6상태(대기 파랑·말함 빨강·인식 노랑·입력 초록·실패 주황, 결과 1.8초, 28자, 폭 460 px)와 같게 — POPUP_SPEC §12.3.1 표에 "Windows = popup-win voice_bar" 행 추가(명세 변경이라 **기현님 승인 대상**).
- 위치: 전경 창이 있는 모니터의 아래 가운데, DPI 반영(팝업의 DPI 하드코딩 잔여 이슈를 따라가지 않게 `GetDpiForMonitor` 사용).
- unim-voice 연결이 끊기면 숨김(Linux "이름이 사라지면 숨김" 대응).

### 3.7 모델

- MSI 에 넣지 않는다(886 MB).
- 1차 받기: 음성 MSI 에 PowerShell 스크립트 `get-voice-model.ps1` 동봉 — 기본 모델(§5.9 의 URL·크기·SHA-256 고정)을 `%LOCALAPPDATA%\unim\models\` 에 `.part` 로 받고 체크섬 확인 뒤 이름 바꿈. 시작 메뉴 바로가기 "음성 모델 받기". 동의창은 2차(§5.9).
- **구음장애 파인튠**(`whisper-turbo-ko-dys-Q8_0.gguf`, gofu 에서 직접 변환): MIT + **AI-Hub 약관** 이라 재배포 가능 여부가 불분명 → 공개 URL·저장소·릴리스 자산에 두지 않는다. 기현님이 직접 회사 PC 로 복사하고 `engine.voice.model` 에 경로를 적는다.
- 모델이 없으면 상태 `no-model` + 막대 "음성 모델이 없어요 — 시작 메뉴 '음성 모델 받기'".

### 3.8 패키징

> **0.5.2 에서 바뀜**: 별도 음성 MSI 를 없애고 본 MSI 에 넣었다(D1 번복, 기현님 결정 2026-12-23). `unim-voice.wxs` 는 `unim.wxs` 와 함께 링크되는 조각이고, 본 MSI 가 옛 음성 MSI 를 지운다. 모델이 없으면 허브가 음성 프로세스를 띄우지 않는다. 아래 표는 당시 설계다.

| 항목 | 설계 |
|---|---|
| 형태 | **별도 MSI** `unim-voice-<ver>-x64.msi` (§5.7 의 두 안 중 권장 — 결정 D1). 본 MSI 의 Feature 로 넣으면 본 MSI 가 ggml DLL 만큼 커지고 빌드가 Vulkan SDK 에 묶인다 |
| WiX | 새 `packaging/windows/wix/unim-voice.wxs`: 자체 `UpgradeCode`(새 GUID), perMachine x64, `[ProgramFiles64Folder]UNIM\voice\` 에 exe + DLL + 스크립트. 컴포넌트 GUID 는 **리터럴**(gen-guids.sh 는 TSF GUID 만 생성). XML 주석에 `--` 금지(CNDL0104) |
| 레지스트리 | HKLM Run `UnimVoice`, HKLM `SOFTWARE\atit.org\UNIM\Voice` (`InstallDir`, `Version`) — TSF 가 이것으로 포커스 알림을 켬 |
| 설치 조건 | 본 UNIM 설치(`SOFTWARE\atit.org\UNIM\InstallDir`) 확인 `LaunchCondition`. 버전이 다르면 경고만(허브 `hello` 에서 다시 확인) |
| 본 MSI 도 바뀐다 | TSF(포커스 알림·commit_text)·popup-win(허브·막대)이 바뀌므로 **본 MSI 도 새로 설치**해야 한다. 설치 후 상주 앱(Chrome·카톡 등)은 **다시 시작**해야 새 DLL 을 쓴다 |
| CI | `windows-msi.yml` 에 `voice-msi` job 추가(또는 별도 워크플로) — Vulkan SDK 설치·캐시, `cargo build --release -p unim-voice --features vulkan,dynamic-backends --locked`, 산출물 검사(exe+DLL), candle/light, Defender 스캔 게이트(`tools/ci/verify-msi.ps1 -Phase scan`) 재사용. PR 경로 필터에 `crates/voice/unim-voice/**` 추가 |
| 서명 | 없음(재단 반려 이력). 회사 PC 는 2026-09 에 `unim_tsf.dll` 이 Bearfoos 오탐 격리된 이력 → 새 exe/DLL 도 같은 위험. VERSIONINFO 는 `crates/dev/build-support/version_rc.rs` 로 unim-voice.exe 에도 임베드 |

---

## 4. 단계 (각 단계 끝 = 기현님 확인 지점)

| 단계 | 내용 | 검증 | 규모(대략) |
|---|---|---|---|
| **S0 탐침** | unim-voice 를 Windows 에서 **`--wav`·`--list-devices` 만** 되게(`cfg` 분리 최소분 + `dynamic-backends`) → CI 아티팩트 zip(exe+DLL). 회사 PC 에서 압축 풀고 실행 | ① 로컬 VM: zip 실행이 **Vulkan 없이도 뜨는지**·CPU 로 FLEURS 공개 표본 인식·처리 시간 ② 회사 PC: `--list-devices` 로 iGPU Vulkan 잡히는지, 같은 표본 처리 시간(Vulkan/CPU), Defender 반응, 마이크 권한 정책 ③ `RegisterHotKey(Ctrl+Alt+Space)` 성공 여부(작은 시험 옵션 `--probe-hotkey`) | 코드 ~100~200줄(지금 의존성 그대로 먼저) + CI job. 1~2일. **가장 위험한 단계 — 여기서 막히면 계획 재검토** |

> **S0 구현됨(미검증 — CI 첫 실행 대기)**: `--wav`·`--list-devices`·`--probe-hotkey` (`cfg` 분리, `dynamic-backends`), `.github/workflows/windows-voice.yml` → 아티팩트 `unim-voice-windows-probe-<sha>.zip`(사용법은 zip 안 README.txt = `tools/ci/voice-probe-README.txt`).

| **S1 voice 본체** | 캡처(cpal+리샘플)·신호음·단축키·모델 경로·`engine.voice.model`(D3)·`Transport/Committer` 분리·파이프 클라이언트 | Linux: `cargo test --workspace`, L3 `voice-serve-e2e` 회귀 0(Linux 동작 불변). Windows: `--wav` CER 가 Linux 와 같은지(같은 표본), VM 에서 `UNIM_VOICE_CAPTURE_WAV` 로 serve 루프 | ~900~1200줄 |
| **S2 허브·막대** | popup-win: `hello`·`focus`/`blur` 추적·포커스 게이트·`voice_commit` 중계·`commit_ack` 타임아웃·`voice_bar.rs` | VM: 가짜 마이크로 막대 상태 전이 스크린샷(`virsh screenshot`), `unim-popup-win.log` 의 중계 기록. **unim-voice.exe 가 아닌 프로세스(시험용 PowerShell 파이프 클라이언트)의 `voice_commit` 이 거부되는지**. 팝업·토스트 회귀 없음 | ~600~900줄 |
| **S3 TSF 커밋** | §3.4 A·B, 와이어 사본 두 벌 + 드리프트 시험, 띄어쓰기 규칙 코어 이동 | VM: 메모장·Chrome·Word·카톡·Windows Terminal 에서 넣기, **비밀번호 칸 거부**, 조합 중("한") 음성 커밋 → 조합 확정 후 이어짐, 다른 창으로 포커스 옮긴 뒤 커밋 거부. 음성 모듈 **미설치** 상태에서 기존 동작 회귀 0. 로컬: `RUSTFLAGS=-Dwarnings cargo check --target x86_64-pc-windows-gnu --all-targets --locked -p unim -p unim-tsf -p unim-popup-win`(unim-voice 는 mingw 에서 transcribe-cpp-sys CMake 빌드가 돌아 [미확인] — 로컬 gnu 검사에서 빼고 MSVC CI 로만 본다) | ~300~500줄. 가장 섬세 |
| **S4 패키징** | `unim-voice.wxs`, CI job, 모델 스크립트, 시작 메뉴 | CI 그린(PR), VM 에 본 MSI → 음성 MSI 순서 설치·제거·재설치, Run 키 기동, 제거 후 Run 키 없음 | ~300줄(wxs+yml+ps1) |
| **S5 회사 PC** | 기현님 직접: 본 MSI 갱신 → 음성 MSI → 모델 받기/복사 → 앱 재시작 → 실발화 | 체크리스트(아래) | — |

**VM 시험 방법** (메모리 `reference_windows_vm_access`): `qemu-agent-command win11 guest-exec` 로 `msiexec /i … /qn` 설치, 사용자 세션 앱은 예약 작업(Interactive) 으로 띄움, 단축키는 `virsh send-key win11 KEY_LEFTMETA KEY_LEFTSHIFT KEY_A`, 화면은 `virsh screenshot`, 로그는 `%TEMP%\unim-tsf.log`(UNIM_DEBUG_LOG=1)·`unim-popup-win.log`·`unim-voice.log`. **가짜 마이크는 공개 FLEURS 표본만** — 기현님 육성 녹음은 VM·CI 로 옮기지 않는다(§0 개인정보). VM 은 Vulkan 이 없으므로 **CPU 경로와 "Vulkan 런타임 없음" 만** 검증되고, iGPU Vulkan 은 회사 PC 에서만 확인된다. 시험 전 대상 앱 재시작(옛 DLL), 한영은 F2.

**회사 PC 체크리스트(S5)**: 막대가 포커스를 안 뺏는가 · 단축키 켜기/끄기 · 쉼 2초 구간 커밋 · 띄어쓰기 · 비밀번호 칸 거부 · Vulkan/CPU 중 무엇으로 돌았나(로그) · 첫 로드 시간(셰이더 예열) · 메모장/Chrome/카톡/한컴 · Defender 격리 여부.

---

## 5. 위험과 미리 확인할 것

| # | 위험 | 영향 | 확인·대책 |
|---|---|---|---|
| R1 | **iGPU Vulkan 이 ggml 에서 깨지거나 느림**(Intel/AMD 드라이버 편차) | 회사 PC 에서 GPU 못 씀 → CPU 로 말한 길이의 0.6~1배 이상 | S0 에서 회사 PC 실측. 안 되면 `engine.voice.backend: cpu` + 작은 양자화(q5/q4) 비교 |
| R2 | **배포 바이너리의 CPU 명령 집합 / `vulkan-1.dll` 시작 의존** | 회사 PC·VM 에서 exe 가 뜨지 않음(SIGILL·DLL 없음) | `dynamic-backends` 로 해소 예상, S0 의 VM 실행이 판정 |
| R3 | **TSF 삽입이 호스트별로 실패**(동기 세션 거부·Chrome·콘솔·CUAS) | 일부 앱에 글이 안 들어감 | S3 호스트 표, ASYNC 재요청, 안 되는 호스트는 1차 "미지원" 명시 |
| R4 | Defender 오탐(무서명 새 exe/DLL, 마이크 사용) | 회사 PC 에서 격리 | S0 에서 먼저 반응 확인. 예외 경로 등록은 회사 PC 시스템 설정 변경이라 기현님 판단 |
| R5 | 회사 PC 마이크 개인정보 정책·그룹 정책 | 무음 녹음 | S0 확인, 막대 안내 |
| R6 | 단축키 충돌(Win+Shift+A 는 OS 할당 확인됨, 대안 `Ctrl+Alt+Space` 도 회사 앱과 겹칠 수 있음) | 단축키 무동작 | Windows 기본값 분리(D4), S0 `RegisterHotKey` 결과, 실패 시 토스트 |
| R10 | 공유 파이프로 남이 글을 치거나 받아쓴 말을 가로챔 | 보안 | §2.1 "파이프 보안" — 커널 pid·실행 파일 경로·무결성 확인, 안 되면 음성 전용 파이프 |
| R7 | CI: Vulkan SDK 설치 시간·feat 브랜치는 PR 로만 실행 | 반복 속도 저하 | SDK 캐시, 초안 PR(D5) |
| R8 | 포커스 알림 추가로 모든 TSF 앱이 popup-win 에 연결 | 연결 수 증가, popup-win 부하 | 음성 모듈 설치 시에만 켬, 연결은 worker·비차단 유지, popup-win 은 이미 `PIPE_UNLIMITED_INSTANCES` |
| R9 | 와이어 사본 두 벌 드리프트 | 조용한 파싱 실패 | 기존 드리프트 시험에 새 cmd 골든 줄 추가 |

---

## 6. 기현님 결정 사항

| # | 질문 | 추천 |
|---|---|---|
| D1 | 음성 모듈 형태: 별도 MSI vs 본 MSI 의 기본 꺼진 Feature | **별도 MSI** (Linux 별도 패키지와 대칭, 본 MSI 를 Vulkan 빌드에서 떼어 둠) |
| D2 | 1차 범위: 큰 막대만(클릭 투과) + 단축키, 작은 막대·톱니·Esc·키 멈춤·동의창은 2차 | **그대로** |
| D3 | 모델 고르기: 설정 키 `engine.voice.model`(경로, 빈 값=기본) 정식 추가 — 엔진·GTK 설정·Slint 설정·CLI·D-Bus `GetConfig/SetConfig` 동기화, Linux 의 서비스 파일 `--model` 도 대체 | **정식 키 추가** (임시 인자는 회사 PC 에서 HKLM Run 을 고쳐야 해 불편) |
| D4 | Windows 기본 단축키 — Win+Shift+A 는 OS 할당(Windows 팁 포커스) | **Windows 만 `Ctrl+Alt+Space`**(Linux 는 Super+Shift+A 유지). 다른 키를 원하시면 지정 |
| D5 | CI 실행: feat 브랜치는 PR 로만 MSI 가 빌드됨 → push + 초안 PR 허락 | **S0 부터 초안 PR**(push·PR 은 승인 후) |
| D6 | 막대 명세(POPUP_SPEC §12.3.1)에 Windows 행 추가 | **추가** (명세 변경 승인) |
| D7 | 회사 PC 에서 Defender 예외 경로 등록 여부 | 격리되면 그때 결정(미리 등록 안 함) |

---

## 7. 변경 파일 목록 (구현자용)

| 파일 | 변경 |
|---|---|
| `crates/voice/unim-voice/Cargo.toml` | 대상별 의존성 분리, `dynamic-backends` 기능, `windows`·`cpal` |
| `crates/voice/unim-voice/src/serve.rs` (+`serve_dbus.rs`, `serve_pipe.rs`) | `Transport`·`Committer` 분리(§3.2) |
| `crates/voice/unim-voice/src/capture.rs` (+`capture_wasapi.rs`), `audio.rs` | 캡처 트레잇·리샘플 |
| `crates/voice/unim-voice/src/model_path.rs`, `main.rs` | Windows 경로·`engine.voice.model`·`cfg(unix)` 커밋 |
| `crates/voice/unim-voice/src/hotkey.rs`, `beep.rs` (신규) | Windows 단축키·신호음 |
| `crates/voice/unim-voice/build.rs` (신규) | VERSIONINFO 임베드(`crates/dev/build-support/version_rc.rs`) |
| `crates/core/unim/src/config.rs:777-809` | `VoiceConfig.model` (D3), `toggle_keys` 기본값 Windows 분기 (D4) |
| `crates/windows/unim-popup-win/src/pipe_server.rs:289-300` | 연결별 커널 pid·실행 파일 경로·무결성 기록(파이프 보안 §2.1) |
| `crates/core/unim/src/` 새 순수 함수 | `voice_leading_space` 규칙을 `unim-dbus` 에서 코어로 이동 |
| `unim-settings-gtk`·`unim-settings`(Slint)·`unim-cli` ConfigKey·`unim-dbus` Get/SetConfig | `voice_model` 동기화 (D3) |
| `crates/windows/unim-popup-win/src/protocol.rs`, `main.rs:243-305`, `pipe_server.rs:398-470`, `voice_bar.rs`(신규) | 허브·막대 |
| `crates/windows/unim-tsf/src/popup_ipc.rs:33-590`, `text_service.rs`(OnSetFocus·`rev_drain_and_apply` 2917), `key_handler.rs`(`apply_reverse_event`), `composition.rs:691` | 포커스 알림·commit_text |
| `packaging/windows/wix/unim-voice.wxs`, `installer/voice/get-voice-model.ps1` (신규) | 음성 MSI·모델 스크립트 |
| `.github/workflows/windows-msi.yml` | `voice-msi` job, 경로 필터 `crates/voice/unim-voice/**` |
| `Makefile:519` `WIN_CRATES` | **바꾸지 않는다**(mingw 에서 transcribe-cpp-sys CMake 빌드 미검증 — 넣으면 `make check-windows` 가 깨질 수 있음) |
| 문서: `docs/dev/architecture/IME_BEHAVIOR.md` §3.13("Windows: 미구현" 갱신), `voice-input-plan.md` §5.7, `POPUP_SPEC.md` §12.3.1 | 구현 후 갱신 |
