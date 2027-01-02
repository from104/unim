# 한글 입력기(IME) 동작 명세

UNIM의 모든 프론트엔드(GTK3, GTK4, Qt5, Qt6, XIM, Wayland, GNOME Extension)가 준수해야 하는 한글 입력 동작 규격.

---

## 1. 조합(Composition) 기본 동작

### 1.1 조합 중 텍스트 표시 (Preedit)
- 한글 조합 중인 글자는 **preedit**(조합 문자열)로 표시
- preedit은 커서 위치에 인라인으로 표시 (앱이 지원하는 경우)
- 앱이 인라인 preedit을 지원하지 않으면 **오버레이 팝업**으로 표시

### 1.2 조합 확정 (Commit)
- 조합이 완료되면 확정된 텍스트를 앱에 **commit**
- commit 후 preedit은 클리어

---

## 2. 포커스 동작

### 2.1 포커스 획득 (Focus In)
- 새로운 텍스트 필드에 포커스 획득 시 입력 컨텍스트를 활성화
- DBus `FocusIn(windowId)` 호출

### 2.2 포커스 상실 (Focus Out)
- **조합 중이면 즉시 commit** (조합 중이던 글자를 확정)
- preedit 클리어
- **팝업(한자/특수문자)이 열려있으면 닫기** + 해당 모드 취소
- DBus `FocusOut()` 호출 → **반환된 commit 텍스트만** 앱에 전달
  - 데몬은 `CommitText` 시그널을 **별도로 발송하지 않는다** —
    시그널은 context-scoped가 아니어서 다른 InputContext에서
    이중 커밋이 발생한다 (gedit의 "늘늘" 재현). (552b5bd)

### 2.3 클릭으로 커서 이동
- 같은 텍스트 필드 내에서 다른 위치를 클릭하면 포커스 이동과 동일하게 처리
- 조합 중이면 commit 후 커서 이동

---

## 3. 키 분류별 동작

### 3.1 문자 키 (한글/영문)
- 한글 모드: 한글 조합 로직에 따라 preedit 업데이트 또는 commit
- 영문 모드: 그대로 앱에 전달 (바이패스)
- **Space 키 특례(영문 모드)**: 한국어 모드와 동일하게 `committed()` 경로로
  처리한다 (`consumed=true`, `commit=" "`). `not_consumed`를 반환해선 안 된다.
  이전에는 영문 Space가 `not_consumed`를 돌려주어 GTK IM 모듈이 간헐적으로
  공백을 떨어뜨렸다 (gedit 재현). (552b5bd)

### 3.2 수정자 키 (Modifier)
- `Shift`, `Ctrl`, `Alt`, `Super`, `Meta`, `Hyper`, `CapsLock`, `NumLock`, `ScrollLock`
- **단독 입력 시 무시** (소비하지 않음)
- 조합 상태에 영향 없음

### 3.3 Ctrl/Alt/Super 조합
- `Ctrl+C`, `Alt+F4`, `Super+L` 등
- **조합 중이면 commit 후 바이패스**
- IME가 소비하지 않음 → 시스템/앱 단축키로 전달

### 3.4 네비게이션 키
- `←` `→` `↑` `↓`, `Home`, `End`, `Page Up`, `Page Down`, `Insert`, `Delete`
- **조합 중이면 commit 후 바이패스**
- 키 자체는 앱에 전달되어 커서 이동 등 원래 동작 수행

### 3.5 Enter / KP Enter
- **조합 중이면 commit 후 바이패스**
- Enter 키 자체는 앱에 전달 (줄바꿈)
- 이중 커밋 방지: processKey를 거치지 않고 직접 flush

### 3.6 Escape
- **조합 중이면 commit 후 바이패스**
- 팝업이 열려있으면 팝업 닫기 + 모드 취소
- **`auto_english.enabled=true` 이고 `Escape`가 trigger_keys에 포함되면**:
  조합 커밋 → **영문 모드로 영구 전환** → ESC 키 앱에 passthrough (vi 호환).
  한영키로 수동 전환 전까지 영문 유지. (§3.11 참조)

### 3.7 Tab / Shift+Tab
- **조합 중이면 commit 후 바이패스**
- 앱에 전달 (포커스 이동)

### 3.8 한영전환 키 (Toggle)
- `Hangul`, `Shift+Space` 등 (설정 가능)
- 한글↔영문 모드 전환
- **조합 중이면 commit 후 전환**

### 3.9 한자키 (Hanja)
- `F9`, `Hangul_Hanja` 등 (설정 가능)
- 조합 중이거나 직전 커밋된 문자에 대해 한자 후보 팝업 표시
- 한자 후보가 없으면 특수문자 후보 폴백

### 3.10 BackSpace
- 조합 중이면 조합 문자의 마지막 자모 삭제
- 조합 중이 아니면 앱에 전달 (일반 백스페이스)
- **AutoTypeFix 역방향(reverse) 교정 직후의 BS**: reverse 교정은
  `clear_preedit=true`로 처리되어 후속 사용자 BS가 IM 모듈 단에서 소화되고
  `engine_worker`에는 전달되지 않는다. 따라서 Blacklist 롤백 관측은
  reverse 쪽에서만 **BS-OR-모드전환** 게이트를 사용한다. (§9.2 참조)

### 3.11 자동 영문 모드 전환 (Auto-English-Mode)

vi/vim 명령 모드 진입(`Esc`), CLI 도구의 슬래시 명령(`/`) 등을
한글 모드에서도 자연스럽게 사용하기 위한 **opt-in** 기능. 기본 비활성.

- **설정**: `engine.auto_english.{enabled, trigger_keys}` (기본 비활성).
- **기본 trigger_keys**: `Escape`, `Slash`.
  - 필요 시 사용자가 `"ShiftSemicolon"`(`:`), `"ShiftSlash"`(`?`) 같은
    Shift 조합 가상 이름을 추가하여 자신만의 트리거를 확장할 수 있다
    (`"Shift<KeyName>"` 규약). 기본값에서 `:`가 제외된 것은 한글 문장의
    구두점과 충돌하기 쉽기 때문.
- **한글 모드 + 트리거 키 입력 시 동작**:
  1. 조합 중이면 preedit commit (§1.2 동일).
  2. 카테고리를 **영문으로 영구 전환** (사용자가 한/영 전환 키로 수동 전환 전까지 유지).
  3. 트리거 키가 문자를 생성하면(`/` 등) → commit buffer에 문자 push + `committed()`.
  4. 트리거 키가 제어 키면(`Escape`, `Tab`, `Enter`) → `committed_passthrough()`.
- **영문 모드에서는 no-op**: 기존 §3.5–§3.7 동작만 수행하고 전환 로직은 실행되지 않는다.
- **상호작용**:
  - **팝업 활성 상태**에서는 팝업 키 처리가 우선 (§4.1–§4.2). auto_english 훅은
    `process_korean_key` 내부에 있으므로 팝업 키를 훔치지 않는다.
  - **비밀번호 필드**(`content_purpose`)는 이미 영문 강제 전환되어 훅이 영향 없음.
  - **한/영 전환 키(`toggle_keys`)**가 `trigger_keys`와 겹치면 `press_key` 상단의
    toggle 분기가 먼저 매칭되어 toggle 동작이 우선한다.
  - **AutoTypeFix**: 트리거 키는 비알파벳이라 `RecentCorrection` 키 버퍼와 독립.
    자동 전환으로 발생한 모드 변경은 `engine_worker`가 `is_mode_switch=true`로 관측하므로
    pending Blacklist 엔트리가 있으면 §9.2의 규칙대로 관측된다. 실무상 영향은 미미.

### 3.12 AutoTypeFix 토글 단축키 (opt-in)

지정한 단일 키로 자동 오타 교정을 즉시 켜고 끄는 **opt-in** 기능. 설정
`engine.auto_typefix.{toggle_enabled_keys, toggle_forward_keys, toggle_reverse_keys}`
(각각 `Vec<String>`, 기본 빈 목록). `toggle_keys`와 동일하게 **수정자 조합 없는
단일 비수정자 키 이름**만 지원한다.

- **매칭 위치**: `press_key`의 toggle 분기 직후, 한자 분기 이전. toggle 분기와
  동일한 shortcut_combo 가드(Ctrl/Super/비자기 Alt 동반 시 미소비)를 적용한다.
- **드레인 패턴 (ABI 보존)**: `InputResult`는 `#[repr(C)]`로 C-API에 노출되므로
  필드를 추가하면 ABI가 깨진다. 대신 매칭 시 엔진 내부 `pending_atf_toggle`에
  `AtfToggleKind`를 세팅하고 `consumed()`만 반환한다. 호스트(Linux=`engine_worker`,
  Windows=`text_service`)가 `press_key` 직후 `take_atf_toggle()`로 1회 드레인하여
  config 플래그를 반전하고 `save_to_default_path()` 한다. 팝업 통지의
  `popup_pending_action` 드레인 패턴과 동형이다.
- **소비 정렬 (Windows 필수)**: TSF `OnTestKeyDown`/IMM32 `should_consume`는
  `is_toggle_key` 선례대로 `is_atf_hotkey()`도 소비로 판정해야 한다. 누락하면 프런트가
  키를 소비하지 않아 `press_key`가 호출조차 되지 않고 핫키가 죽는다.
- **통지**: Linux는 `EngineResponse`에 실은 토글 결과로 `service`가 `config_changed`
  시그널을 방출(GUI/확장 동기). Windows는 mtime 폴링(`maybe_reload_config`)으로 타 앱
  전파 + `lang_bar` 차등 비프(`toggle_announce_beep` 존중).
- **의미론**: `enabled`가 마스터 게이트. forward/reverse 토글은 각 방향 플래그만
  반전하며, 실제 교정은 `enabled`가 켜졌을 때만 발동한다(현행 시멘틱 유지).

### 3.13 음성 입력 토글 단축키 (Linux·Windows)

단축키 하나로 음성 입력(`org.atit.unim.Voice` 서비스)을 켜고 끈다. 설정
`engine.voice.toggle_keys`(`Vec<String>`, **기본값은 모든 플랫폼 `["Ctrl+Shift+Insert"]`**(2026-12-12 Linux 도 Windows 와 통일, `crates/core/unim/src/config.rs`), CLI/D-Bus 키
`voice_toggle_keys`, GUI 「음성 입력」 페이지). 표기·**수정자 정확 일치** 규약은 §3.12
ATF 토글 단축키와 같다(`InputEngine::parse_atf_hotkey` 공유 — Enter 의 정식 이름은 `Enter`,
`Return` 아님. 수정자는 정확 일치라 Ctrl+Shift+Insert 만 매칭하고
Insert·Shift+Insert(붙여넣기)·Ctrl+Insert(복사)·Ctrl+Alt+Shift+Insert 는 통과한다). 비우면 단축키를 쓰지 않는다. 구설정(필드 부재)은 기본값으로 로드된다.

- **매칭 위치**: 입력 모드(한글/영문)와 무관하게 **항상 키를 소비**한다(앱에 전달 안 됨).
  수정자 조합 표기(기본값 포함)는 **팝업 분기보다 먼저** 본다 — 팝업이 모르는 키를 닫고
  재처리하거나 글자 키를 입력으로 돌려 Ctrl+Shift+Insert 같은 조합이 새 버리기 때문이다(팝업은
  그대로 열려 있고 키만 소비). 수정자 없는 표기는 팝업 키와 겹칠 수 있어 종전처럼 팝업이 우선하며,
  ATF 핫키 분기 바로 뒤·Ctrl/Alt/Super 단축키 가드 앞에서 매칭한다.
- **호스트 옵트인**: `InputEngine::new` 는 음성 핫키 목록이 비어 있다. Linux 데몬이
  `set_voice_hotkeys(config)`(엔진 생성 직후·설정 리로드마다)로 켜서 엔진이 토글 조합을 소비한다.
  Windows TSF 도 `set_voice_hotkeys` 를 부르지만(키 중단 설정을 반영하려는 것) 곧바로
  `clear_voice_hotkeys` 로 토글 조합은 끈다(아래 Windows 항) — Windows 의 토글은 `unim-voice` 의
  전역 `RegisterHotKey` 가 맡는다. IMM32·capi 는 호출하지 않아 조합을 엔진에서 조용히 삼키지 않는다(TSF 호출 지점: `voice_commit.rs`·`voice_gate.rs`).
  데몬도 **음성 입력 서비스가 이 세션에 있을 때만** 켠다 — 엔진 워커 시작과 설정 리로드 때
  `voice_client::refresh_available()` 가 세션 버스의 `NameHasOwner`·`ListActivatableNames` 로
  확인하고, 없으면 `clear_voice_hotkeys()` 로 꺼서 조합을 앱에 넘긴다(서비스가 없는 PC 에서
  키만 먹고 아무 일도 안 일어나는 것 방지). 서비스를 나중에 설치하면 데몬 재시작이나 설정
  저장 뒤부터 켜진다.
- **Windows (0.5.0)**: Linux 와 같은 기능이며 구조만 다르다. 음성 프로세스 `unim-voice.exe`
  (0.5.2 부터 본 MSI 에 포함)는 받아 둔 인식 모델이 있을 때만 허브 `unim-popup-win` 이 띄우고 감시한다
  (`voice_proc.rs` — 죽으면 간격을 두고 다시 띄운다). 허브·음성 프로세스·TSF 는 named pipe 로
  통신하며 와이어 계약은 [`voice-windows-wire.md`](voice-windows-wire.md) 에 있다. TSF 는 포커스·블러를
  허브에 알리고 허브가 시킨 글자 확정(commit)을 한다. 허브는 `role=voice` 를 **자기가 띄운 자식 pid**의
  연결에서 온 `hello` 만 인정한다(수동 디버그 실행은 예외로, 연결한 프로세스의 실행 파일이 설치 폴더의
  `unim-voice.exe` 와 같을 때도 인정한다 — `voice_hub::verify_voice_pid`). **커밋 게이트**(`voice_logic::commit_gate`, 모두 통과해야 확정): ① 포커스가 있을 것,
  ② 비밀번호 칸이 아닐 것(크로미엄 비밀번호 칸 포함 — 거절 사유 `password`), ③ 포그라운드 창이 마지막
  focus 의 창일 것, ④ 그 창의 소유 프로세스가 focus 연결의 pid 와 같을 것(UWP 프레임 호스트
  `ApplicationFrameHost.exe` 만 예외), ⑤ 글자 수가 4096 이하일 것(`MAX_COMMIT_CHARS`, 초과는 `edit_failed`).
  기본 토글 키는 Windows 가 `Ctrl+Shift+Insert`(`crates/core/unim/src/config.rs` 의 플랫폼 분기 — Win 조합은 셸이,
  Ctrl+Alt+글자는 Word 단축키가 쓰므로 피했다), Linux 도 같은 `Ctrl+Shift+Insert` 로 통일했다(2026-12-12). Windows 의 토글은 엔진이 아니라 `unim-voice` 의 전역 `RegisterHotKey` 가 맡는다 — TSF 는 `voice_commit::setup_engine` 에서 `set_voice_hotkeys`(키 중단 설정 반영) 뒤 곧바로 `clear_voice_hotkeys` 를 불러, 엔진이 토글 조합을 소비하지 않게 한다. 마이크가 Windows 개인 정보 설정으로
  막혀 있으면 음성 막대가 안내를 띄우고 누르면 `ms-settings:privacy-microphone` 을 연다.
  **듣는 중 포커스 이동 멈춤**(듣는 중에는 `key_interrupt = stop` 일 때, 처리 중에는 늘 — Linux 와 같은 규칙): 허브 혼자 판정한다
  (`voice_logic::FocusMoveGuard`). 포커스 주인은 `(연결, 최상위 창 hwnd, 문서 doc)` — `doc` 은 TSF 가 `focus` 에
  싣는 `ITfDocumentMgr` 식별값이라 같은 창 안의 다른 칸 이동도 가린다(Linux `(context_id, window_id)` 대응).
  주인과 다른 focus 는 곧바로, 주인의 blur(또는 blur 없는 연결 끊김) 뒤 300ms(`FOCUS_OUT_GRACE`) 안에 같은 주인으로
  돌아오지 않으면 `interrupt` 를 보낸다(점검은 500ms tick, 유예가 지난 뒤 온 focus 도 멈춤). 주인은 연결 id 가 아니라
  커널 pid 로 가린다(TSF 가 파이프를 다시 이어도 같은 칸). `doc` 에는 포커스 자식 창도 섞는다 — CUAS(일반 Win32
  컨트롤)는 여러 EDIT 이 문서 하나를 같이 쓰기 때문이다. 음성 상태가 `listening`·`processing` 이 아니게 되거나 음성
  프로세스가 다시 붙으면 후보를 지운다(지난 세션의 이탈이 다음 세션을 멈추지 않게). **처리 중**(`processing` — 듣는 중 한 구간
  인식이든 Esc·단축키·막대로 끈 뒤의 마무리든)에는 `key_interrupt` 와 무관하게 늘 지켜, 앞 칸에서 한 말이 새로 누른
  칸에 들어가지 않게 그 구간을 버린다(`voice_logic::focus_move_should_stop`, Linux `voice_client::focus_move_should_stop`
  과 같은 규칙 — `stopping` 은 보지 않는다).
  **입력기 전환**(Windows, 2026-12-15): 다른 입력기로 바꾸면 TSF `Deactivate` 가 `blur{ime_off:true}` 를 보낸다 — 전경 창이
  그 스레드 것이거나 그 스레드의 포커스 창이 전경 창 아래(UWP)일 때만이라 앱 종료·배경 스레드·같은 프로세스의 다른 UI 스레드의
  비활성화는 일반 blur 다. 허브는 보낸 프로세스가 전경 창 주인인지 다시 보고(`ime_signal_owner_ok` — UWP 틀 창이면 그 아래
  CoreWindow 의 주인일 때만. 포커스 주인의 `ime_off` 는 바꾸자마자 다른 창으로 옮겨 가도 받는다), 300ms 유예
  (`voice_logic::ImeAwayGate`, 잇단 신호는 처음 것에서 잰다) 안에 focus 가 오지 않으면 듣는 중·처리 중 음성을 `key_interrupt`·
  `stopping` 과 무관하게 버리고 포커스를 비우며 작은 막대를 숨긴다. 숨긴 동안 단축키 등으로 듣기에 들어가면 곧바로 버린다.
  결과·안내 큰 막대도 띄우지 않는다(단축키를 못 쓴다는 안내만 예외). 전경 창 주인이 보낸 다음 focus, 또는 문서 없는 전경 창에서
  UNIM 이 다시 활성화될 때의 `blur{ime_on:true}`(`ActivateEx`)가 막대를 되살린다. 유예가 지났지만 주기 점검 전에 돌아온
  경우는 막대를 건드리지 않고 듣던 것만 버린다.
  못 잡는 경우: 앱별 입력기 설정에서 다른 입력기 앱으로 옮겨 가기(UNIM 의 `Deactivate` 가 오지 않는다), UNIM 이 아닌
  입력기로 Windows 가 시작된 직후(허브는 UNIM 으로 본다), 작업 표시줄 입력 표시기 클릭(전경이 셸일 수 있다, 미실측).
  다른 입력기로 바꾸면 포커스도 비우므로 아래 "넣을 칸 없음" 판정에 걸려 음성 단축키가 켜지지 않는다(옛 음성 프로세스와
  섞이면 예전처럼 켜졌다가 곧바로 버려져 신호음이 난다).

  **넣을 칸 없음 표시**(2026-12-15): 받아쓴 글을 넣을 칸이 없으면 작은 막대 마이크를 "안 됨" 마이크(Windows
  `Segoe MDL2` U+EC54 금지 표시, 리눅스 `microphone-disabled-symbolic` 사선)·붉은색(#f38ba8)으로 그리고, 그 마이크(및 꺼진 채 결과만
  보이는 큰 막대)를 눌러도 켜지 않고 "입력할 칸이 없어요 / 입력칸을 먼저 눌러 주세요" 를 띄운다. 끄기는 늘 통과한다.
  판정은 커밋 게이트와 같다 — Windows 는 허브의 `commit_gate`(포커스 있음·비밀번호 아님·전경 일치·주인 일치, 바탕화면 `Progman`·`WorkerW`
  제외 — 아이콘 이름 찾기용 TSF 문서를 내지만 칸이 아니다)를 0.1초마다,
  리눅스는 엔진 워커가 요청마다 `PrepareExternalCommit` 과 같은 대상(마지막 FocusIn 컨텍스트가 아직 포커스 중이고
  네이티브 컨텍스트이며 비밀번호·PIN 아님)으로 본다. 있음은 곧바로, 없음은 300ms 이어질 때만 알린다(칸 이동마다 오는
  blur→focus 한 쌍에 깜박이지 않게). 리눅스는 데몬 `InputTargetReady()`·`InputTargetChanged(b)`, Windows 는 와이어
  `voice_gate{ready}` 로 음성 프로세스에 알려 전역 단축키(`RegisterHotKey`)가 꺼진 상태·모델 읽는 중일 때 켜지 않고
  `hotkey_blocked` 를 보내 허브가 같은 안내를 띄운다. 리눅스 단축키는 원래 엔진 키 경로라 포커스 없이는 오지 않는다.
  알려 주지 않는 옛 데몬·옛 허브와 섞이면 막지 않는다(늘 있음).
  한계: GNOME 확장은 텍스트 칸이 아닌 창에도 자기 컨텍스트를 FocusIn 하므로 그 창에서는 표시가 "있음"이다(커밋 게이트도
  같아 기존과 같이 "입력함"으로 보인다). 데몬을 다시 띄우면 프런트가 FocusIn 을 다시 보낼 때까지 "없음"이다.

#### 3.13.1 모델이 없을 때와 모델 받기 (0.5.0)

- **모델 없이도 서비스는 뜬다**: `unim-voice --serve` 는 인식 모델이 없어도 시작해 D-Bus 이름을 잡는다. 켜기(Toggle/Start)가
  오면 그때도 모델이 없으면 `org.atit.unim.Voice` 인터페이스(`/org/atit/unim/Voice`, `StateChanged` 와 같은 곳)에
  **`ModelMissing()` 시그널**을 내고 `Idle` 로 남는다(오류 종료·재시도 루프 없음).
- **막대의 반응**: 팝업 서비스 막대와 GNOME 확장 막대는 `ModelMissing` 을 받아 "음성 모델이 없어요 / 눌러서 설정에서
  받기" 를 보이고, 그 막대를 누르면 설정 앱을 연다. 막대가 직접 내려받지 않는다 — 동의는 설정 앱의 「인식 모델 파일」
  동의창이나 `unim-cli voice model download`(확인 질문, 비대화형이면 `--yes`)에서 받는다.
- **받은 뒤·지운 뒤**: 설정 앱·CLI 는 서비스에 아무것도 보내지 않는다(듣는 중인 사용자를 끊지 않으려고 `Quit` 을 쓰지 않는다).
  대신 `--serve` 가 쉬는 동안 `Start`·`Toggle` 마다 설정의 모델과 파일 경로를 다시 풀어, 올려 둔 모델과 경로가 다르면 옛 모델을 내리고 새로 올린다.
  올려 둔 파일이 지워졌으면 메모리의 모델을 그대로 쓴다(`serve.rs` `need_model`)
  (`model` 설정이 바뀔 때와 같은 방식, `voice-knowhow.md` §7).
- 모델 파일 탐색은 `unim::voice_models`(카탈로그·폴더·파일명 후보)가 정한다. 고른 모델 파일이 없으면 자동 선택으로 내려가는 규칙은 그대로다.
- **드레인 패턴**: ATF 와 같다. 매칭 시 `pending_voice_toggle` 만 세우고 `consumed()` 를
  반환하며, 데몬 `engine_worker` 가 `press_key` 직후 `take_voice_toggle()` 로 1회 드레인한다.
  **키 반복(홀드)에서는 신호를 세우지 않는다**(소비는 유지): 호스트가 키마다
  `set_voice_key_repeat(bool)` 로 알린다. 데몬은 반복 비트를 보내는 프런트(Qt·GNOME·Wayland)는
  `state` 의 `UNIM_KEY_REPEAT_MASK` 를, 보내지 않는 프런트(GTK3/4·XIM)는 같은 keycode 가 1초
  안에 다시 온 것을 반복으로 추정한다(첫 반복이 500~660ms 뒤라 80ms 창으로는 못 잡는다).
  시간창 디바운스를 엔진에 두지 않으므로 눌렀다 떼고 다시 누르면(aware 프런트) 두 번 신호가 간다.
- **비밀번호/PIN 칸**: 키는 소비하되 `Toggle` 은 부르지 않는다(로그만).
- **D-Bus 호출 (비차단)**: `unim_dbus::voice_client::call_detached("Toggle")` 가 별도
  스레드에서 세션 버스의 `org.atit.unim.Voice` / `/org/atit/unim/Voice` /
  `org.atit.unim.Voice.Toggle` 을 부른다. 서비스는 D-Bus 활성화형이라 첫 호출에 수 초
  걸릴 수 있으므로 키 처리는 절대 기다리지 않는다. 실패(미설치 등)는 `unim_log!` 경고만
  남기고 키는 이미 소비된 상태다. 스크립트용: `unim-cli voice toggle|start|stop`.
- **프런트엔드 도달성**: Qt5/6·XIM·Wayland 프런트는 모든 키를 데몬에 보내므로 수정 불필요.
  GTK3/4 IM 모듈은 ATF 핫키 캐시(`unim_load_atf_hotkeys`)에 `voice_toggle_keys` 도 읽어
  idle 상태의 F 키 등 우회 경로에서 데몬으로 보낸다. GNOME 확장은 Ctrl/Alt/Super 조합을
  기본 우회(`_bypassCombo`)하므로 `_matchesAtfHotkey` 가 `engine.voice.toggle_keys` 도 보고
  우회를 건너뛰어 일반 ProcessKeyEvent 경로로 보낸다(캐시된 config 의 JSON 필드 사용).
  Wayland 프런트는 Super 를 X11 Mod4(`1 << 6`)로 보낸다(종전 `1 << 26` 은 데몬이 못 읽어
  Super 조합이 전혀 안 먹었다). GTK3/4 의 글자 핫키(예: `Super+Shift+A`)는 소문자 keyval 로 저장하고
  이벤트 keyval 도 `gdk_keyval_to_lower` 로 낮춰 비교한다(Shift·CapsLock 에 keyval 대소문자가 바뀜).
- **Windows**: 엔진 핫키를 쓰지 않는다 — 토글은 `unim-voice` 의 전역 `RegisterHotKey`(기본 `Ctrl+Shift+Insert`)가 맡고, TSF 는 엔진 핫키를 켰다가 곧바로 비운다(§3.13 Windows 단락).

#### 음성 인식 모델 (`engine.voice.model`)

`auto`(기본) · `cohere-transcribe-2.0` · `cohere-transcribe-2.0-nano` (CLI 키 `voice-model`, GUI "인식 모델"). 0.5.0 부터 모델은 Cohere Transcribe 2.0 두 가지(Q4_K_M)뿐이다. 옛 값(whisper·Qwen 계열 등 알 수 없는 값)은 `auto` 로 읽는다.
`auto` 는 실제 연산 장치가 GPU 면 Cohere 2.0 → Nano, CPU 면 Nano → Cohere 2.0 순으로 찾는다(없으면 다른 쪽으로 내려간다). 연산 장치가
`auto` 일 때 내장 그래픽(`Igpu`)만 있으면 CPU 로 친다(내장 그래픽이 CPU 보다 느렸다). `gpu` 로 못 박으면 내장 그래픽도 GPU 다. 고른 모델 파일이
`~/.local/share/unim/models/`(Windows `%LOCALAPPDATA%\unim\models\`)에 없으면 자동으로 내려간다. 값이 바뀌면
`backend` 처럼 음성 서비스가 `Quit` 후 다음 토글에 다시 뜬다. 자세히는 `voice-knowhow.md` §7.

#### 음성 입력 연산 장치 (`engine.voice.backend`)

`auto`(기본) · `gpu` · `cpu` (CLI 키 `voice-backend`, GUI "연산 장치"). `auto` 는 별도 그래픽카드(Vulkan)를 우선
쓰고 없거나 내장 그래픽(`Igpu`)뿐이면 CPU, `gpu` 는 Vulkan 강제, `cpu` 는 CPU 강제다. 필드 부재(구설정)·알 수 없는 값은 `auto`
(오타 하나로 config.json 전체가 손상 판정되지 않게 `#[serde(other)]`). 실측(2026-11-29, 육성 10개): CPU
(Ryzen 5 5600T) CER 3.73% 로 GPU 와 같고, 처리 시간은 말한 길이의 평균 0.57배(최대 0.88배)인 반면
Vulkan(RTX 5060 Ti)은 0.010배 — CPU 도 쓸 만하지만 훨씬 느리다.

- **서비스가 읽는 시점**: `unim-voice` 는 시작할 때 `--backend` 가 없으면 config.json 의 값을 읽는다
  (파일 없음·깨짐 → `auto`; 읽기 전용이라 손상 복구를 일으키지 않는다).
- **바꾸면 즉시 반영**: 데몬이 설정 리로드에서 값 변화를 보면 **떠 있는 서비스에만** `Quit` 을 보낸다
  (`NameHasOwner` 확인 — 안 떠 있으면 아무것도 안 하고, D-Bus 활성화로 모델을 새로 올리지 않는다).
  `Quit` 은 듣는 중이면 글 확정 없이 버리고 프로세스를 끝내며, 다음 `Toggle` 때 새 설정으로 다시 뜬다.
  데몬의 음성 호출(`Toggle`·`Stop`·`Quit`)은 **한 전용 스레드가 차례대로** 보낸다 — `Quit` 뒤에는 옛 프로세스가
  버스 이름을 놓을 때까지(최대 3초) 기다렸다가 다음 호출을 보내므로, 설정을 바꾼 직후 누른 단축키가 끝나가는
  옛 프로세스에 닿아 사라지지 않는다.
- **GPU 확인**: 설정 화면(GTK·Slint)과 CLI 는 `unim-voice --list-devices`(GPU 줄 `gpu\t<종류>\t<이름>`,
  소프트웨어 Vulkan 은 CPU 형이라 제외, 약 3초 제한)로 이 컴퓨터의 GPU 를 백그라운드에서 조사한다.
  **GPU 가 있으면** "GPU (장치 이름)" 으로 표시한다. **없음이 확인되면** 설정 화면은 행을 비활성으로 두고
  부제로 알린다(저장된 값은 그대로 — 나중에 GPU 가 생기면 원래대로). CLI `config set voice-backend gpu` 는
  경고 한 줄만 낸다(막지 않음). 확인 중·알 수 없음(바이너리 없음·시간 초과)은 막지 않는다.
- **런타임 폴백**: 설정이 `gpu` 인데 GPU 가 없으면 서비스는 실패하지 않고 CPU 로 내려가며 경고 로그를 남긴다.
  ⚠️ `--list-devices` 는 Vulkan 으로 빌드된 `unim-voice`(`--features vulkan`)에서만 GPU 를 본다. GPU 없이 빌드된
  `unim-voice` 는 GPU 가 있어도 빈 출력 → 설정 화면이 행을 잠근다(그 바이너리는 실제로 GPU 를 못 쓰므로 맞는 동작,
  부제도 "GPU 가 없거나 GPU 를 지원하지 않는 unim-voice" 로 둘 다 말한다). 배포 패키지는 Vulkan 빌드여야 한다.

#### 늘 떠 있는 음성 막대 · 마이크 · 신호음 (`engine.voice.bar_visible`·`beep`·`microphone`)

세 설정 모두 3지점(엔진·GTK/Slint 설정·CLI)과 D-Bus `GetConfig`/`SetConfig` 에 같은 이름으로 있다.
구설정(필드 부재)은 기본값, 모르는 키는 무시(`config.json` 전체가 손상 판정되지 않게 한다).

| 설정 | 형 · 기본 | CLI·D-Bus 키 | 의미 |
|---|---|---|---|
| `engine.voice.bar_visible` | bool · true | `voice-bar-visible` · `voice_bar_visible` | 화면에 늘 떠 있는 **작은 막대**를 띄울지. false 면 작은 막대는 안 뜨고, 듣는 동안의 큰 막대만 뜬다. Linux 에서는 true 여도 `unim-voice` 가 떠 있지 않고 D-Bus 로 띄울 수도 없으면(꾸러미 미설치) 안 뜬다 |
| `engine.voice.beep` | bool · true | `voice-beep` · `voice_beep` | 음성 입력을 켜고 끌 때 신호음. false 면 `unim_dbus::beep::announce_voice` 를 부르지 않는다 |
| `engine.voice.microphone` | 문자열 · 빈 값 | `voice-microphone` · `voice_microphone` | 받아쓸 마이크의 PipeWire·Pulse 소스 이름. 빈 값 = 시스템 기본 |

- **막대**: 대기(idle)에는 작은 막대(마이크 버튼 + 톱니 버튼, 각 지름 48px 이상), 듣는 중·인식 중·결과 표시에는 큰 막대(작은 막대 자리에서 커짐),
  끝나면 작은 막대로 돌아온다. 끌어서 옮기고(끌기 임계값 8px, 그 미만은 클릭) 위치를 기억한다(확장=gsettings, popup-service=`$XDG_STATE_HOME/unim/voice-bar.json`).
  화면 밖으로 나가지 않게 고정하고 모니터가 바뀌면 안쪽으로 당긴다. 마이크 버튼 = 서비스 `Toggle`(서비스가 없으면 D-Bus 활성화로 뜬다).
  **포커스 불변식**: 누르거나 끌어도 앱 칸의 키보드 포커스는 빠지지 않는다(POPUP_SPEC §12.3.1).
- **톱니 창**(포커스를 안 뺏는 자체 패널): ① 마이크 고르기 ② 마이크 볼륨 슬라이더(**시스템 입력 장치 음량 자체**를 바꾼다. 듣는 중이면 지금 소리 크기를 `Level` 로 보여 준다)
  ③ 신호음 켜기/끄기 ④ 연산 장치(`backend`; GPU 없음이 확인되면 GPU 항목 잠금, 규칙은 위와 같다). 바꾼 값은 **데몬의 `SetConfig`** 로 써서
  설정 앱·CLI 와 같은 `config.json` 이 된다(막대가 직접 파일을 쓰지 않는다).
- **서비스가 읽는 시점**: `unim-voice` 는 **듣기를 시작할 때마다** config.json 을 읽기 전용으로 다시 읽어 마이크·신호음을 반영한다(재시작 불필요).
  끌 때의 신호음은 시작 때의 값을 쓴다(한 쌍).
- **마이크 적용**: 녹음 프로그램에 장치를 넘긴다 — `pw-record --target <이름>`, `parecord -d <이름>`. `arecord` 는 ALSA 이름을 쓰므로
  지정하지 않고 기본 장치로 받는다(경고 로그). 지정한 마이크가 `pactl list short sources` 에 없으면(뽑힘 등) **시스템 기본으로 내려가고 경고를 남긴다**.
- **장치 목록·음량**: `unim-gui-common::audio_devices`(`pactl list sources`·`get-source-volume`·`set-source-volume`, 호출마다 2초 제한, UI 스레드 밖에서).
  모니터 소스(`.monitor`, 스피커 소리를 되받는 가상 입력)는 목록에서 뺀다. GNOME 확장은 같은 목록·음량을 Gvc(`MixerControl`)로 얻는다.
  설정 앱·막대는 `pactl` 이 없거나 실패하면 목록을 비워 두고 저장된 값만 보인다(값은 잃지 않는다: 저장된 마이크가 목록에 없으면 "(연결 안 됨)" 으로 남긴다).


#### 받아쓴 글 앞 띄어쓰기 (자동)

받아쓰기 모델이 문장 끝에 띄어쓰기·마침표를 남기지 않으면, 음성 입력을 끄고 다시 켰을 때나 친 글 뒤에
말했을 때 새 글이 앞 글에 붙는다. 데몬이 `CommitExternalText(source="voice")` 때 **커서 바로 앞 글자**(조합 중 글자를
먼저 확정했으면 그 마지막 글자, 아니면 앱이 알려 준 surrounding — 낡았으면 모름)를 보고, 그 글자가 공백·줄바꿈·여는 괄호·
따옴표가 아니고 받아쓴 글이 공백이나 닫는·이어 쓰는 부호(`. , ! ? ; : ) ]` 등)로 시작하지 않으면 **공백 하나를 앞에 붙인다**.
칸 맨 앞이거나 커서 앞을 모르면 건드리지 않는다. 한 번 켠 동안의 구간 사이 공백은 전처럼 unim-voice 가 넣는다.
`service.rs::voice_leading_space`, 엔진 `char_before_cursor`.

#### 음성 입력 시작·끝 신호음 (Windows Win+H 와 같은 UX)

unim-voice 가 듣기 시작할 때 **낮은→높은 두 음**(G5 784Hz → D6 1175Hz, 80ms씩), 끝날 때 **높은→낮은 두 음**을 낸다
(`unim_dbus::beep::announce_voice`, 재생기는 한/영 비프와 같은 `paplay` → `pw-cat` → `aplay`). 한/영(같은 음 반복)·
ATF 비프와 겹치지 않게 높이가 다른 두 음이다. 시작음은 **마이크를 열기 전에** 다 울린다(최대 약 0.6초 기다림) — 신호음이
녹음돼 말로 잡히지 않게. 끝음은 마이크를 닫은 뒤 바로 낸다(Toggle·Stop·Esc·Cancel·쉼 자동 종료 모두). 설정이 바뀌어
`Quit` 으로 다시 뜰 때는 내지 않는다. 재생기가 없으면 조용히 넘어간다. `engine.toggle_announce_beep` 와는 무관하다(늘 켬).

#### 음성 입력 중 Esc = 중지 (Windows Win+H 와 같은 UX)

음성 입력이 **듣는 중**일 때 수정자 없는 `Esc` 를 누르면 엔진이 키를 소비(앱에 전달 안 됨)하고
데몬이 `Voice.Stop` 을 부른다. 이미 말한 글은 살리고 끈다(`Toggle` 로 끄는 것과 같다 —
`Cancel` 아님). 음성 입력이 꺼져 있으면 Esc 는 종전 그대로 앱에 간다.

- **조건(전부)**: 듣는 중 · Shift/Ctrl/Alt/Super 전무 · 조합 중 아님(한글 조합·chord 버퍼·preedit)
  · 한자/특수문자/이모지 팝업 닫힘 · 비밀번호/PIN 칸 아님. 조합이나 팝업이 있으면 Esc 는
  종전대로(조합 커밋·팝업 닫기)가 먼저고 음성은 계속 듣는다. 팝업이 닫힌 뒤의 다음 Esc 가 멈춘다.
- **"듣는 중"의 정의**: 서비스 상태 `listening`·`processing`. `loading`(모델 로딩 중)은 마이크가
  아직 안 열려 `Stop` 이 무동작이라 제외한다 — 그때 Esc 를 먹으면 앱이 키만 잃는다.
  데몬이 `Stop`(Esc)이나 켜진 상태의 `Toggle` 을 보낸 뒤에는 다음 `listening` 이 올 때까지
  `processing`(마지막 구간 마무리)도 거짓으로 친다 — 끈 직후 누른 Esc(vim normal 모드 등)가
  앱에 가야 하기 때문이다. 상태 감시는 `NameOwnerChanged` 를 음성 서비스 이름으로 거르고
  `State` 읽기에 500 ms 제한을 둔다(zbus 는 기본으로 호출 제한이 없어, 응답을 기다리는 동안 구독
  대기열이 차면 데몬 연결 전체가 교착할 수 있다).
- **엔진은 D-Bus 를 모른다**: 호스트가 `set_voice_active(bool)` 로 알리고(데몬은 키마다 갱신 —
  컨텍스트가 몇 개든 값이 같다), `press_key` 가 세운 `pending_voice_stop` 을 `take_voice_stop()`
  으로 드레인한다(`take_voice_toggle` 과 같은 out-of-band 채널). 호스트가 안 켜면
  영구히 거짓이다(Windows 는 TSF 가 허브의 `voice_active` 를 받아 켠다). 키 반복(홀드)도 소비하고 신호를 세운다(`Stop` 은 멱등).
- **상태 공급**: 데몬 `voice_client::spawn_state_watcher` 가 서비스의 `StateChanged` 와
  `NameOwnerChanged` 를 구독해 전역 플래그(`voice_client::is_active`)를 갱신한다. 시작 시 소유자가
  있으면 `State` 를 한 번 읽고, 서비스가 사라지면 거짓으로 내린다. 서비스를 활성화하지 않는다.
  `GetConfig("voice_active")` 로 프런트가 현재 값을 읽을 수 있다(설정 키 아님, 런타임 상태).
- **프런트엔드 도달성**: GTK3/4 IM 모듈만 "조합 중이 아니면 Esc 는 앱으로" 바이패스를 가졌다 —
  컨텍스트가 음성 서비스 `StateChanged` 를 구독(생성 때 `voice_active` 한 번 조회)하고, 듣는 중일
  때만 Esc 를 데몬에 보낸다(낡은 참값은 무해: 데몬이 미소비로 돌려주면 앱에 간다). GNOME 확장·
  Qt5/6·XIM·Wayland 는 조합과 무관하게 Esc 를 데몬에 보내므로 수정이 없다.

---

#### 음성 입력 중 키 입력 → 멈춤 (`engine.voice.key_interrupt`)

설정 `engine.voice.key_interrupt` = `stop`(기본) | `continue`(키를 쳐도 계속 듣기). CLI `voice-key-interrupt`,
D-Bus `voice_key_interrupt`, 설정 앱(GTK·Slint) 「음성 입력 → 음성 중 키를 치면」. 막대 톱니 패널에는 없다.
필드 부재(구설정)·알 수 없는 값은 `stop`(`#[serde(other)]`). 근거: `docs/dev/research/2026-12-01-voice-key-interrupt.md`.

**"멈춤"의 뜻** — 서비스 `Cancel`: 이미 커밋된 글은 그대로 두고, 인식·처리 중이거나 말하던 마지막 구간은 **버리고**
끈다(끝 신호음 규칙은 그대로). 그 키는 **소비하지 않고** 평소대로 처리한다(한글 조합도 끊기지 않는다). `Stop`(말한 글 유지,
Esc·토글)과 의미가 다르다. 서비스는 인식 중에 메시지 루프가 막히므로 `Cancel` D-Bus 핸들러가 공유 취소 플래그를 즉시 세우고,
`process()` 가 인식 전·커밋 직전에 확인해 세워져 있으면 커밋하지 않는다(플래그는 새 켜기에서 내린다).

| 키 | 동작 |
|---|---|
| 글자·숫자·기호, Space, Backspace/Delete, Enter, Tab, 방향키, Home/End, PgUp/PgDn (Shift 와 함께여도) | **멈춤** (키는 통과) |
| Ctrl/Alt/Super 와 함께 누른 모든 키(조합 단축키; 음성 토글 단축키 제외) | **멈춤** (키는 통과) |
| Esc | 종전 그대로 — 조합·팝업이 없으면 `Stop`(말한 글 유지, 키 소비), 있으면 그쪽이 먼저. **이 기능이 바꾸지 않았다.** |
| Shift/Ctrl/Alt/Super 단독, 한/영·한자 키(설정된 `toggle_keys`·`hanja_keys` 포함), F1~F12, CapsLock, Insert, 미디어·볼륨 키 | 무시(계속 듣기) |
| 음성 토글 단축키(`engine.voice.toggle_keys`) | 종전 그대로 토글 |
| 키 릴리스·오토리핏 | 누름 기준, 한 번만 — 첫 신호에서 `voice_active` 를 내려 반복 눌림은 다시 세지 않는다 |

비밀번호/PIN 칸의 음성 게이트는 그대로다(그곳에서는 음성이 켜지지도, 입력되지도 않는다).

**신호 경로**: 엔진은 `set_voice_active(true)` 일 때 `press_key` 에서 위 표를 분류해 `pending_voice_interrupt` 를 세우고(키는
그대로 처리), 데몬 `engine_worker` 가 `take_voice_interrupt()` 로 드레인해 `voice_client::note_stop_requested()` →
`call_detached_if_running("Cancel")`(차례 큐 그대로, 서비스를 새로 띄우지 않는다)을 보낸다. 엔진을 거치지 않고 앱으로 가는 키도 같은 표로 센다: GNOME 확장은
Ctrl/Alt/Super 조합을 우회시키며 `SurroundingHint(KEY)` 로 알리고, GTK3/4 IM 모듈은 조기 바이패스(방향키·Home/End/PgUp/PgDn/Delete,
GTK4 는 BackSpace·Enter·Tab 도 — ghostty 키 유실 때문에 일부러 우회시킨 키들)를 **그대로 두고**, 듣는 중에만 그 키를 앱에 넘기면서
비동기 `SurroundingHint(KEY)`(`unim_dbus_voice_key_hint`)를 따로 보낸다(GNOME 과 같은 방식·데몬 왕복 없음; 듣는 중이 아니면 종전과 바이트 단위로 같다).
듣는 중 표시는 `StateChanged` 와 `org.atit.unim.Voice` 이름 주인 변화(`NameOwnerChanged`)로 갱신해, 서비스가 비정상 종료하면 거짓으로 내린다.
Qt·XIM·Wayland 는 원래 모든 키를 데몬에 보낸다.

**마우스 클릭** — 입력기는 클릭을 직접 못 본다. 쓰는 신호는 둘이다. (1) **포커스 이탈**: 듣는 중 실제로 포커스를 가졌던 컨텍스트에
`FocusOut` 이 오면 멈춤 후보로 삼되, **300ms 유예** 안에 **같은 컨텍스트로 `FocusIn`** 이 돌아오면(창 재activate) 취소한다. 유예 안에
**다른 컨텍스트로 `FocusIn`** 이 오면 즉시, 아무것도 안 오면 유예가 끝날 때(타이머 스레드 — 워커는 막지 않는다) `Cancel`. 같은 창 판정은 창 id 로 한다 — 창 id 가 창마다 고유하지 않은 프런트(unim-wayland 의 상수 `"unim-wayland"`, 빈 값, ibus 호환)는 같은 컨텍스트 `FocusIn` 도 이동으로 보고 바로 멈춘다(그 프런트는 클릭 힌트가 없어 포커스 변경이 클릭의 유일한 대용). (2) **프런트의 포인터 힌트**:
GNOME 확장이 보내는 `SurroundingHint` 중 **`POINTER_APP`(앱 창 안 눌림)만** 클릭으로 센다 — `POINTER_PLAIN`·`POINTER_SELECT` 는 셸 화면
요소(음성 막대·톱니 패널·한자 팝업) 클릭까지 와서, 세면 막대 마이크 클릭이 `Cancel` 을 일으켜 곧 이어지는 `Toggle` 로 음성이 다시 켜진다.
같은 칸 안의 커서 이동 클릭도 잡는다. unim-voice 자신의 `CommitExternalText` 는 키·포인터 사건이 아니고 포커스도 바꾸지 않으므로 이
신호들을 일으키지 않는다(커밋 뒤 surrounding 변화에는 반응하지 않는다). **한계**: GTK3/4·Qt·XIM·Wayland(wlroots) 프런트는 포인터 힌트를
보내지 않아, 거기서는 **같은 칸 안에서 커서만 옮기는 클릭은 멈추지 못한다**(포커스가 바뀌는 클릭만 멈춘다). GNOME 에서는 앱 표면 눌림이
스크롤바·헤더바여도 멈춘다(어디를 눌렀는지 모른다).

**Windows**: 엔진은 공유하지만 호스트(TSF/IMM32)가 `set_voice_active` 를 부르지 않으므로(음성 미지원) 영향 없다.

**Win+H Esc 에 대하여**: 조사 노트에 "Win+H 의 Esc 는 방금 말한 글을 지운다"는 사용자 보고가 있으나 직접 확인하지 못한 **미확인**
정보다. 그래서 Esc 는 바꾸지 않았다(말한 글 유지). 실기(VM) 확인 뒤 필요하면 다시 정한다.

## 4. 팝업 동작

### 4.0 팝업 렌더링 아키텍처 (0.3.0+)

0.3.0부터 팝업 렌더링은 daemon에서 분리되어 별도 사이드카 프로세스 `unim-popup-service`
또는 GNOME extension의 `popup_view.js`가 담당한다. Daemon은 view-model을
`PopupRender` payload로 생성하고, `org.atit.unim.Popup` 인터페이스로 forward만 한다.

```
엔진 → daemon (view-model 생성) → org.atit.unim.Popup 인터페이스 forward
                                         ↓                         ↓
                              unim-popup-service (GTK4)   GNOME extension popup_view.js (St 위젯)
```

| 환경 | 렌더러 | 조건 |
| ---- | ------ | ---- |
| GNOME Wayland | `popup_view.js` (St 위젯) | `Meta.is_wayland_compositor() == true` |
| GNOME X11 | `unim-popup-service` GTK4 윈도우 | D-Bus auto-activation |
| KDE / Xfce / X11 WM | `unim-popup-service` GTK4 윈도우 | D-Bus auto-activation |
| Wayland WM (Sway/Hyprland) | `unim-popup-service` GTK4 | `libgtk4-layer-shell` 필요 |

`PopupRender` payload는 셀·헤더·푸터·탭·하이라이트를 포함하는 단일 view-model SoT이다.
렌더러는 이 payload만 소비하며 자체 상태를 관리하지 않는다.

**외부 좌클릭 dismiss**: 팝업 영역 밖을 좌클릭하면 팝업이 닫히고
클릭 이벤트는 아래 창에 그대로 pass-through된다.

### 4.1 한자 팝업
- **위치**: 커서(caret) 바로 아래
- **화면 경계 처리**: 오른쪽/아래 넘침 시 왼쪽/위로 조정
- **선택**: 숫자 1-9 직접 선택, ↑↓ 네비게이션, Enter 확정
- **페이지**: ← → PgUp PgDn Space로 이동; ◀/▶ 마우스 버튼 (총 페이지 1일 때 자동 숨김)
- **그리드 토글**: Period(`.`) 키로 9-셀 컴팩트 ↔ 81-셀 확장 그리드 전환
- **선택 시 커밋 플로우**: SelectHanja → CancelHanja(엔진 preedit 리셋) → clearPreedit → commit
- **취소**: Escape 또는 미등록 키 입력 시 닫기 + 원래 문자 유지
- **포커스 이동 시 자동 닫기**

### 4.2 특수문자 팝업
- **위치**: 커서(caret) 바로 아래
- **화면 경계 처리**: 동일
- **레이아웃**: 9×9 그리드, 열 우선 채움
- **선택**: top_row 키(q~o)로 열 점프, 숫자 1-9로 행 선택
- **페이지**: Tab/Shift+Tab, PgUp/PgDn으로 이동
- **선택 시 커밋 플로우**: SelectSpecialChar → CancelSpecialChar → clearPreedit → commit
- **취소/자동 닫기**: 한자 팝업과 동일

### 4.3 팝업에서 미처리 키 동작
- 팝업이 처리하지 않는 키(일반 문자, 등록 안 된 키)가 입력되면:
  1. 팝업 닫기 + 해당 모드 취소 (CancelHanja / CancelSpecialChar)
  2. **나머지 IME 키 처리 로직으로 fall-through** (네비게이션 키 → commit+바이패스, 문자 키 → ProcessKey)
  3. 즉시 return하지 않음 — GTK3 immodule.c의 "미지원 키 → 닫기 → fall-through" 패턴을 따름

### 4.4 팝업 forward 흐름 (0.3.0+)

프런트엔드 → 데몬으로의 팝업 관련 신호 경로:

```
프런트엔드 (ProcessKeyEvent) → daemon 엔진 처리
    → PopupAction (Select/Cancel/Navigate) → view-model 생성
    → org.atit.unim.InputContext 시그널 발행
    → daemon popup_dispatch → org.atit.unim.Popup 인터페이스로 forward
    → unim-popup-service 또는 GNOME extension popup_view.js 수신 → 렌더링
```

팝업 관련 시그널/메서드를 daemon에 직접 추가하지 말 것.
`org.atit.unim.Popup` 인터페이스를 통해 forward한다.

---

## 5. 텍스트 전달 경로

### 5.1 Wayland (GNOME Extension)
```
키 입력 → Mutter → vfunc_filter_key_event (ClutterInputMethod)
    → consumed=true  → commit()/set_preedit_text() → text-input-v3 → 앱
    → consumed=false  → wl_keyboard.key() → 앱
```

### 5.2 GTK3/GTK4 (IM Module)
```
키 입력 → GtkIMContext.filter_keypress()
    → DBus ProcessKeyEvent → commit/preedit 시그널 → 앱
```

### 5.3 Qt5/Qt6 (IM Module)
```
키 입력 → QInputMethod::filterEvent()
    → DBus ProcessKeyEvent → commitString/preeditString → 앱
```

### 5.4 XIM
```
키 입력 → XIM 프로토콜 → forward_event
    → DBus ProcessKeyEvent → XIM commit/preedit → 앱
```

---

## 6. 이중 처리 방지

### 6.1 vfunc + captured-event 중복 (GNOME Extension)
- Backend에 커스텀 IM이 등록되면 `captured-event` 핸들러에서 `EVENT_PROPAGATE` 반환
- vfunc이 우선 처리하므로 captured-event에서 재처리하지 않음

### 6.2 Enter/네비게이션 키 이중 커밋 방지
- `processKey`를 거치지 않고 직접 `_flushCompose()` 호출
- flush 후 `return false`로 키를 앱에 전달

---

## 7. 프론트엔드 구현 체크리스트

새 프론트엔드 추가 시 검증 항목:

- [ ] 한글 조합/확정 동작
- [ ] preedit 인라인 표시
- [ ] 포커스 인/아웃 시 커밋
- [ ] 네비게이션 키 커밋+바이패스
- [ ] Enter 커밋+바이패스 (이중 커밋 없음)
- [ ] Ctrl/Alt 조합 바이패스
- [ ] 한영전환 동작
- [ ] 한자/특수문자 팝업 선택/취소 (팝업 *렌더링* 자체는 0.3.0+ `unim-popup-service`
      또는 GNOME extension `popup_view.js`가 담당 — 프런트엔드는 키를 데몬에 forward할 뿐
      자체 팝업 위젯을 그리지 않는다. §4.0 참조)
- [ ] caret 좌표(`caret_rect`)를 데몬에 보고 (popup-service가 이 좌표로 위치 배치)
- [ ] 포커스 이동 시 팝업 취소(CancelHanja/CancelSpecialChar) 호출
- [ ] BackSpace 자모 삭제
- [ ] 팝업 활성 시 키 처리 위임 (Rust 프런트엔드는 `PopupState` 직접, GTK/Qt는 capi 경유 —
      §8.6. 단 *그리기*가 아니라 키→PopupKeyResult 변환·forward 목적)

---

## 8. 프런트엔드 공통 입력 처리 패턴

모든 프런트엔드는 언어/프레임워크가 다르지만 동일한 입력 처리 시퀀스를 따라야 한다.
아래 패턴은 프런트엔드 간 동작 일관성의 기준이며, 새 프런트엔드 추가 시 반드시 이 순서를 구현해야 한다.

### 8.1 ProcessKeyEvent 결과 처리

```
1. DBus 호출: ProcessKeyEvent(keyval, keycode, state) → (consumed, preedit, commit)
2. commit 처리 (먼저):
   - commit이 비어있지 않으면 → 앱에 commit 전달
   - 방법: GTK commit_string / Qt commitString / XIM server.commit / Wayland virtual_keyboard / GNOME commitText
3. preedit 처리 (commit 후):
   - preedit이 비어있으면 → preedit 클리어 (빈 문자열로 설정)
   - preedit이 있으면 → preedit 표시 업데이트
   - 방법: GTK set_preedit_string / Qt setPreeditString / XIM PreeditDraw / Wayland set_preedit / GNOME setPreeditText
4. consumed 반환:
   - true → 키 소비 (앱에 전달하지 않음)
   - false → 키 통과 (앱에 전달)
```

**순서가 중요한 이유**: commit → preedit 순서를 지키지 않으면 조합 중 문자가 이중 커밋되거나 누락됨.

#### 예외 — XIM 은 preedit 을 먼저 보낸다 (2026-08-07)

XIM 프런트엔드만 2·3단계가 **뒤바뀐다**: `preedit 갱신 → commit`.

ON-THE-SPOT(`PREEDIT_CALLBACKS`) 클라이언트는 한 키에 대한 응답을 처리하다가
**`Commit` 을 만나면 그 뒤에 온 메시지를 더 이상 처리하지 않는다.** 실측에서
서버가 한 배치로 내보낸
`PreeditDraw(empty) → PreeditDone → Commit → PreeditStart → PreeditDraw` 중
클라이언트가 소화한 것은 앞의 `PreeditDraw(empty)` 와 `Commit` 뿐이었고,
뒤따르는 `PreeditStart`/`PreeditDraw` 는 `PreeditStartReply` 조차 오지 않은 채
사라졌다(자체 Xlib 클라이언트·GTK3 XIM 모듈 양쪽 동일). 그래서 커밋 직후의 첫
자모가 안 보이고 다음 자모가 들어와야 나타나던 것이다 — 0.3.0 부터 미해결로
적혀 있던 증상의 정체.

- 조합이 계속되면: 새 preedit `PreeditDraw` → `Commit`
- 조합이 끝나면: **내용만 비우는** `PreeditDraw(empty)` → `Commit`.
  이때 `PreeditDone` 은 보내지 않는다 — commit 보다 먼저 나가면 일부
  클라이언트가 세션을 닫는다(그래서 **commit 전 `clear_preedit()` 호출 금지**는
  여전히 유효하다). 사이클은 focus-out / reset 에서 닫는다.

구현: `crates/linux/unim-frontends/xim/src/handler.rs` 의 `commit_then_preedit()` 와,
`crates/third_party/xim` 포크가 추가한 `preedit_clear_keep_session()`.
검증: `tools/tests/unim-test-xim`(ON-THE-SPOT) · `tools/tests/unim-test-gtk3`(GTK XIM,
Obsidian 과 같은 경로) · `xterm`(OVER-THE-SPOT 회귀 없음).

다른 프런트엔드(GTK/Qt/Wayland/GNOME)는 위 8.1 순서를 그대로 따른다.

### 8.2 포커스 획득 (Focus In) 시퀀스

```
1. 윈도우 ID 생성 (플랫폼별):
   - GTK: "gtk3-win-0x{hwnd}" / "gtk4-win-0x{hwnd}"
   - Qt:  "qt5-win-0x{hwnd}" / "qt6-win-0x{hwnd}"
   - XIM: "xim-win-0x{hwnd}"
   - Wayland: "wayland-{app_id}"
   - GNOME: "gnome-extension"
2. DBus FocusIn(windowId) 호출
3. 내부 상태 초기화:
   - preedit_cache = ""
   - is_composing = false
4. 이전 컨텍스트의 팝업이 남아있으면 닫기
5. 이전 preedit 복원 금지 — 매 포커스마다 새 컨텍스트
```

### 8.3 포커스 상실 (Focus Out) 시퀀스

```
1. 조합 중 확인: preedit_cache가 비어있지 않으면
   → 현재 preedit을 앱에 commit
2. 열린 팝업 닫기:
   → 팝업 윈도우 hide/destroy
   → DBus CancelHanja 또는 CancelSpecialChar 호출 (팝업 컨텍스트가 있는 경우)
3. DBus FocusOut() 호출
   → 반환된 commit 텍스트가 있으면 앱에 전달
4. preedit 표시 클리어
5. 내부 상태 리셋:
   - preedit_cache = ""
   - is_composing = false
```

**순서가 중요**: commit → 팝업 닫기 → DBus 호출 → 표시 클리어 → 상태 리셋

### 8.4 수정자 키 필터링

```
■ 단독 수정자 키 (즉시 바이패스, ProcessKeyEvent에 보내지 않음):
  Shift_L/R, Control_L/R, Alt_L/R, Super_L/R,
  Meta_L/R, Hyper_L/R, Caps_Lock, Num_Lock, Scroll_Lock

■ Ctrl/Alt/Super 조합 (시스템 단축키):
  1. 조합 중이면 → preedit commit (flush)
  2. consumed=false 반환 → 앱/시스템에 키 전달
  3. ProcessKeyEvent에 보내지 않음 (시스템 단축키이므로)

■ Shift 조합 (문자 키):
  → 일반 키와 동일하게 ProcessKeyEvent에 전달 (대문자/특수문자 입력)
```

### 8.5 consumed=false 키 전달 방식

| 프런트엔드 | 방식 |
|-----------|------|
| GTK3/4 | `filter_keypress()` 에서 `FALSE` 반환 → GTK가 앱에 전달 |
| Qt5/6 | `filterEvent()` 에서 `false` 반환 → Qt가 앱에 전달 |
| XIM | `server.forward_key()` 호출 → XIM 프로토콜로 클라이언트에 KeyPress 합성 |
| Wayland | `virtual_keyboard.key()` 호출 → compositor가 앱에 전달 |
| GNOME | `EVENT_PROPAGATE` 반환 → Clutter/Mutter가 앱에 전달 |

### 8.6 팝업 키 처리 위임 (PopupState 통합)

팝업이 활성화된 상태에서의 **키 처리**(렌더링 아님)는 `PopupState`(Rust `crates/core/unim/src/popup/`)에 위임.
0.3.0+ 에서 팝업의 **시각적 렌더링**은 프런트엔드가 아니라 `unim-popup-service`(또는 GNOME
extension `popup_view.js`)가 전담한다(§4.0). 아래 위임은 어디까지나 keysym → PopupKeyResult
변환·라우팅 책임이며, 프런트엔드가 PopupState로 픽셀을 그리지는 않는다:

```
■ Rust 프런트엔드 (XIM, Wayland):
  → PopupState를 직접 사용
  → keysym → PopupKey 변환 → PopupState::handle_key() → PopupKeyResult

■ C/C++ 프런트엔드 (GTK, Qt):
  → unim-capi FFI 경유
  → unim_popup_key_from_gdk/qt(keyval) → unim_popup_handle_key() → CPopupKeyResult

■ GNOME Shell Extension:
  → 팝업 활성 시 키를 데몬 ProcessKeyEvent로 전달
  → 데몬이 PopupState로 처리 후 DBus 시그널로 결과 통지:
    - PopupNavigate(page, totalPages, selected, rows, cols, selRow, selCol) → UI 업데이트
    - HidePopup → 팝업 닫기
    - commit 텍스트 → 선택된 문자 커밋

■ PopupKeyResult 처리 (공통):
  - Select(index) → 해당 문자 commit + 팝업 닫기
  - Cancel → 원래 문자 유지 + 팝업 닫기
  - Updated → 상태(page/sel_row/sel_col 등) 동기화 + UI 재렌더링
  - Consumed → 키 소비, 변경 없음
  - NotHandled → 팝업 닫기 + 키를 일반 입력으로 fall-through
```

### 8.7 DBus 인터페이스 요약

프런트엔드 → 데몬:

| 메서드 | 파라미터 | 반환 | 용도 |
|-------|---------|------|------|
| `CreateInputContext` | (client_name, window_id) | object_path | 컨텍스트 생성 |
| `ProcessKeyEvent` | (keyval, keycode, state) | (consumed, preedit, commit) | 키 처리 |
| `FocusIn` | (window_id) | - | 포커스 획득 |
| `FocusOut` | - | commit_text | 포커스 상실 |
| `Reset` | - | - | 상태 리셋 |

데몬 → 프런트엔드 (시그널):

| 시그널 | 파라미터 | 용도 |
|-------|---------|------|
| `GlobalModeChanged` | (is_korean) | 한/영 모드 변경 알림 |

> **주의 (0.3.0+)**: 팝업 관련 시그널은 `org.atit.unim.InputContext`에서 발행되지만
> 프런트엔드가 직접 구독하지 않는다. 대신 daemon이 `org.atit.unim.Popup` 인터페이스로
> forward하고, 렌더러(popup-service 또는 GNOME extension)가 해당 인터페이스를 구독한다.

`org.atit.unim.Popup` 인터페이스 시그널 (렌더러 전용):

| 시그널 | 파라미터 | 용도 |
|-------|---------|------|
| `PopupRender` | (payload: PopupRenderPayload) | 단일 view-model — 셀·헤더·푸터·탭·하이라이트 |
| `ShowHanjaPopup` | (cursor_rect) | 한자 팝업 위치 지정 + 표시 트리거 |
| `ShowSpecialCharPopup` | (cursor_rect) | 특수문자 팝업 위치 지정 + 표시 트리거 |
| `ShowEmojiPopupV2` | (cursor_rect) | 이모지 팝업 위치 지정 + 표시 트리거 |
| `HidePopup` | - | 팝업 닫기 |
| `CancelHanja` | - | 한자 모드 취소 |
| `CancelSpecialChar` | - | 특수문자 모드 취소 |
| `HanjaBookmarkChanged` | - | 북마크 변경 알림 |
| `PopupNavigate` | (page, totalPages, selected, rows, cols, selRow, selCol) | 팝업 네비게이션 상태 (PopupRender 동반 발행) |

---

## 9. AutoTypeFix 억제 사전 (Blacklist) — IME 레벨 관측 동작

자동 오타 교정을 특정 ASCII 입력에만 적용하지 않게 하는 사용자 사전.
데이터 구조/파일 스키마/상태 머신의 **원본 기술**은
[`crates/core/unim/src/SPEC.md §8A`](../../../crates/core/unim/src/SPEC.md#8a-autotypefix-억제-사전-blacklist)에 있다.
본 절은 IME(프론트엔드+데몬) 관점에서 관측자가 어떤 키를 언제 기록하는지만 정의한다.

### 9.1 롤백 관측 — Pending Flag

BS와 모드 전환은 **즉시 Blacklist에 쓰지 않는다.** 대신 직전 교정
(`RecentCorrection`)에 `pending=true`를 붙인다:

| 관측 이벤트 | 기록 위치 | 비고 |
|------------|---------|------|
| `BackSpace` × `corrected_len` | `RecentCorrection.bs_seen` | 교정 결과를 정확히 되돌린 BS 수 |
| 모드 전환 (한↔영) | `RecentCorrection.mode_switched` | 방향과 무관 |
| `observation_timeout_secs` 경과 | pending 해제 | 기본 10초 |

### 9.2 등록 트리거 — "재시도(retrigger)"

Pending 상태에서 **같은 ASCII가 두 번째로 AutoTypeFix를 트리거하는 순간**
Blacklist에 Tentative로 추가되며 **그 재시도도 함께 억제**된다.
등록이 롤백 시점이 아니라 재시도 시점에 일어나므로 모드 오전환 같은
고립된 이벤트로는 등록되지 않는다.

| 방향 | 게이트 | 이유 |
|------|-------|------|
| forward | **BS AND 모드 전환** | 사용자가 결과를 지우고 영어 모드로 돌아갔다는 양쪽 증거 필요 |
| reverse | **BS OR 모드 전환** | reverse는 `clear_preedit=true`로 후속 BS가 engine_worker에 도달하지 않아 AND가 구조적 불가. 모드 전환 단독으로 충분 |

방향별 저장 키:
- forward: `RecentCorrection.ascii = fix.original` (ASCII 원문)
- reverse: `RecentCorrection.ascii = fix.corrected` (영단어)

초기 구현은 reverse에서 `fix.original`을 저장하여 빈 문자열로 등록되는
버그가 있었다. aeab5f5에서 수정.

### 9.3 설정 원본 참조

- 파일 스키마·상태 머신: `crates/core/unim/src/SPEC.md §8A`
- 설정 필드 범위: `crates/core/unim/src/SPEC.md §3.1.1 AutoTypeFixConfig`
- CLI 설정 키: `crates/apps/unim-cli/SPEC.md §2.3` (`unim-cli config` 서브커맨드)
- DBus 설정 키 매핑: `crates/linux/unim-dbus/SPEC.md §5.4`

### 9.4 비밀번호 필드 AND-게이트

비밀번호·PIN 필드(`ContentPurpose::{Password, Pin}`, `should_block_hangul() == true`)
에서는 AutoTypeFix 전 경로가 런타임에서 차단된다. config를 건드리지 않는
**AND-게이트** — 관측/롤백/undo/재트리거 학습의 진입 조건에
`&& !content_purpose().should_block_hangul()`를 더한 것뿐이다.

- **런타임 게이트**: 실효 조건은 `atf_config.enabled && !password`. `enabled`나 토글
  상태를 저장·복원하지 않으므로 사용자의 수동 토글 상태(§3.12)는 구조적으로 보존된다.
  필드 이탈 시 프런트가 보내는 `SetContentType(Normal)`로 즉시 자동 복원된다(별도
  복원 코드 없음, `set_content_purpose` 멱등 상태머신 재사용).
- **잔류 제거**: 비번 진입(`SetContentType(Password|Pin)`) 시 해당 컨텍스트의
  `keystroke_buffers`/`undo_states`(원문 보관)/`recent_corrections`를 클리어한다
  (FocusIn 초기화 선례). 코어 `set_surrounding_text`도 `should_block_hangul()`이면
  빈 값 저장 → GlobalTypeFix/SmartBackspace가 자연 무력화된다. blacklist/userdict 학습은
  버퍼 게이트의 다운스트림이라 원천 차단된다.
- **fail-closed**: 이탈 신호가 유실되는 엣지(포커스 소실 등)에서는 password가 잔존해
  교정이 계속 억제된다 — 안전 측 실패.
- **감지 매트릭스**: GTK3/4·Qt5/6·GNOME 확장·Windows TSF(InputScope IS_PASSWORD)는 전달.
  XIM(프로토콜 신호 없음)·IMM32 폴백(InputScope 조회 경로 없음)·content-purpose 미전달
  Wayland는 미감지 → 사용자 문서(troubleshooting §8-1)에 한계를 명시.
