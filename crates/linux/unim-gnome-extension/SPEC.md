# UNIM GNOME Shell Extension 세부 기능 명세

> GNOME Shell 환경에서 "TypeFIX(오타 보정)" 기능과 "실시간 한글 입력(IME)" 기능을 동시에 제공하는 확장 프로그램입니다.
> `IBus`를 거치지 않고 `Clutter.InputMethod` 서브클래스를 Clutter Backend에 직접 등록하여 네이티브 성능을 확보했습니다.

> 팝업 UI(한자·특수문자)의 공통 명세는 [`../../../docs/dev/specs/POPUP_SPEC.md`](../../../docs/dev/specs/POPUP_SPEC.md)를 단일 원본으로 삼습니다.
> 본 문서는 GNOME Shell 고유 구현만을 다룹니다.

---

## 1. 아키텍처 개요

### 1.1 컴포넌트 구성

| 파일 | 역할 |
|------|------|
| `loader.js` | 설치본의 `extension.js` 자리에 놓이는 적재기. 판 폴더의 진짜 확장을 읽고 갈아 끼운다 (§7.1) |
| `upgrade.js` | 패키지를 올린 뒤 확장·데몬·팝업·음성 서비스를 새 판으로 바꾸는 판단과 순서 (§7.1) |
| `extension.js` | 확장의 수명주기 관리 (enable/disable), 컴포넌트 조율, TypeFIX 단축키 바인딩 |
| `dbus_ime.js` | `unim-daemon`과의 DBus 통신 (`Gio.DBusProxy` + 글로벌 signal 구독) |
| `unim_input_method.js` | `Clutter.InputMethod` 서브클래스 (vfunc 오버라이드로 Mutter 연동) |
| `key_handler.js` | 키 이벤트 필터링·분류·라우팅, call_sync 재진입용 **key queue**, (v1.6) 바이패스 키·포인터·PRIMARY 소유자 변경을 `SurroundingHint` 로 보고(§2.8) — v1.2~v1.5 의 PRIMARY 선택 보강은 퇴역(§2.8.1) |
| `capabilities.js` | (v1.6) `SetClientCapabilities` 능력 비트 순수 계산(`computeClientCapabilities`) — 스위치 `surrounding-word-replace`(0.4.5 부터 기본 켬) 값에 따라 0x4/0x5. gi 의존 없는 순수 모듈 — node 단위 시험(§2.8) |
| `surrounding_facts.js` | (통합 계획 P3) 필드 세대·마지막 surrounding 캐시, FIELD_FOCUS·창 FocusIn 직후 캐시 재송신 판정(`decideResend`)과 `ReplaceSurroundingText` 의 expect 대조(`verifyReplaceExpectation`). gi 의존 없는 순수 모듈 — node 단위 시험 |
| `pointer_hints.js` | (v1.6) 포인터 사건 분류(단일·Shift·500ms 더블클릭·4px 드래그·터치·보조/가운데 버튼 → `POINTER_PLAIN`/`POINTER_SELECT`)와 힌트 키 로그 이름. gi 의존 없는 순수 모듈 — node 단위 시험(§2.8). v1.2~v1.5 의 `primary_selection.js` 는 퇴역·삭제(§2.8.1) |
| `preedit_overlay.js` | 입력 중인 글자(Preedit)를 커서 위치에 표시하는 오버레이 |
| `hanja_popup.js` | 한자 후보 선택 팝업 UI (`St.BoxLayout` 기반) |
| `special_popup.js` | 특수문자 선택 팝업 UI (9×9 그리드) |
| `vkbd.js` | 가상 키보드 이벤트 생성 (AutoTypeFix backspace·TypeFIX paste용) |
| `indicator.js` | 상단 패널 입력 모드 표시기 + 설정/메뉴 항목 |
| `quick_select.js` | 패널 메뉴의 자판·음성 모델 빠른 선택 |
| `screen_keyboard.js` | 화면 키보드(`unim-osk`) 실행과 글쇠 대신 보내기 |
| `prefs.js` | 확장 환경설정 (GNOME Shell 전용 키만 노출, 일반 설정은 GTK GUI 리다이렉트) |
| `logging.js` | 통합 로깅 (`UNIM_DEVELOP=1` 시 활성) |
| `stylesheet.css` | 팝업/오버레이/인디케이터 스타일 |

### 1.2 통신 구조

```
┌──────────────┐  clutter_backend_   ┌──────────────────┐    DBus     ┌──────────────┐
│ GNOME Shell  │  set_input_method   │ GNOME Extension  │ ←────────→ │ unim-daemon  │
│ (Mutter)     │ ←─────────────────→ │ (JavaScript)     │  (Session)  │ (Rust)       │
└──────────────┘   C vtable 경유      └──────────────────┘             └──────────────┘
       ↑                                     │
       └────────────── St/Clutter ───────────┘
                  (Preedit/Popup UI)
```

### 1.3 키 이벤트 흐름

```
libinput → Mutter
  └→ vfunc_filter_key_event (UnimInputMethod, C vtable 경유)
     ├→ self-sent BackSpace 우회 (AutoTypeFix vkbd self-feedback 차단)
     ├→ KeyHandler 위임 → DBus ProcessKeyEvent (call_sync)
     │   └→ call_sync 중 재진입 키는 _keyQueue에 적재 후 _drainKeyQueue()로 순차 처리
     └→ notify_key_event(event, consumed) 로 사후 통보 (IBus 패턴)
```

- `GObject.registerClass()`로 등록된 JS 서브클래스의 vfunc은 C vtable에 올바르게 바인딩됨
- `Clutter.get_default_backend().set_input_method(im)` — `CLUTTER_EXPORT` API, GJS에 노출됨

---

## 2. 주요 기능

### 2.1 실시간 입력기 (Real-time IME)

- **연동 방식**: `Clutter.get_default_backend().set_input_method(this._inputMethod)`
- **키 처리**: `vfunc_filter_key_event` 오버라이드 → `KeyHandler` 위임 → `unim-daemon` DBus 호출
- **비활성화 시**: `backend.set_input_method(savedInputMethod)`로 원본 IM 복원

### 2.2 키 분류별 처리 (`key_handler.js`)

| 키 분류 | 동작 |
|---------|------|
| 문자 키 | DBus `ProcessKeyEvent` → commit/preedit 처리 |
| 수정자 키 (Shift, Ctrl 등) | `vfunc`에서 `false` 반환 → Mutter가 직접 처리 (고정키 접근성 유지) |
| 오른쪽 Alt (bare Alt_R) | 절대 비소비(`EVENT_PROPAGATE` 유지 → Sticky Keys 불변) + `processKey` fire-and-forget 통지 → 데몬 `toggle_keys` 판정 |
| Ctrl/Alt/Super 조합 | 조합 flush → 바이패스 (시스템 단축키) |
| 자동 교정 직후 10초 안의 `Ctrl+Z` | 데몬으로 보낸다. 교정된 낱말이 커서 앞에 있으면 데몬이 친 글로 되돌리고, 아니면 소비하지 않아 앱의 실행 취소가 돈다. 삭제는 surrounding 이 되면 바로 하고, BackSpace 주입이면 Ctrl 을 뗄 때까지 기다린다(최대 10초, 넘으면 되돌리기를 포기하고 교정된 글을 둔다) |
| 네비게이션 (←→↑↓, Home, End, PgUp/Dn) | 조합 flush → 바이패스 |
| Enter / KP_Enter, Escape, Tab | 조합 flush → 바이패스 |
| 한자키 (F9, Hangul_Hanja) | 엔진이 팝업 시그널 발사 → GNOME 팝업 표시. (v1.6) idle 이면 엔진이 대상② → 대상③(커서가 걸친 단어) → 이모지 순으로 판정 — 확장은 PRIMARY 를 읽지 않는다(§2.8) |
| BackSpace | DBus `ProcessKeyEvent` → 자모 삭제 (self-sent BackSpace는 선제 우회) |
| KEY_RELEASE | IM 미처리, `notify_key_event(false)`만 호출 (키 반복 유지). (v1.5 의 "PRIMARY 읽기로 미뤄진 눌림 뒤 큐잉" 은 v1.6 에서 읽기와 함께 퇴역, §2.8.1) |

- **`_flushCompose()`**: DBus `FocusOut` 호출 → 조합 중 텍스트 커밋 + preedit 클리어
- **Key Queue 패턴**: `ProcessKeyEvent`가 `call_sync()`이므로 GLib 메인 루프 재진입이 발생할 수 있음. `_processingKey` 플래그로 재진입을 감지하여 후속 키를 `_keyQueue`에 저장하고, 현재 호출 완료 후 `_drainKeyQueue()`가 FIFO 순서로 처리하여 키 누락을 방지.
- **이중 처리 방지**: Backend IM 등록 시 `captured-event` 핸들러에서 `EVENT_PROPAGATE` 반환
- **repeat 태깅(접근성)**: Clutter `REPEATED` 플래그를 `state` 상위 비트의 `UNIM_KEY_REPEAT_MASK`(1<<29)로, 그리고 항상 `UNIM_REPEAT_AWARE_MASK`(1<<31)로 실어 보낸다(vfunc·드레인·X11 divert 경로 공통, `>>>0` unsigned 정규화). 데몬은 `ignore_key_repeat` on 일 때 이 비트로 반복을 정확 판정한다. 확장 비활성화 시 통지 콜백(`setToggleKeyNotifier`)은 해제되며, GNOME 확장 변경분은 재로그인 후 적용된다.

### 2.3 포커스 처리

- **Focus In**: DBus `FocusIn(windowId)` 호출
- **Focus Out**: 팝업 정리 → DBus `FocusOut` → 반환된 조합 중 텍스트를 `commitText`로 커밋 → preedit 클리어
- `vfunc_focus_out` → `_focusOutHandler()` 콜백 → extension.js에서 등록
- 영문 모드 Space는 데몬이 일반 commit 경로로 처리 (2026-04 수정)

### 2.4 한자/특수문자 팝업

> UI/입력 규칙은 [`docs/dev/specs/POPUP_SPEC.md`](../../../docs/dev/specs/POPUP_SPEC.md) 단일 원본 참조.

GNOME extension 고유 사항:
- **표시 주체**: Wayland 세션일 때 extension이 **글로벌 signal 구독**으로 자기 context 외 프론트엔드(GTK3/4, Qt, XIM)의 팝업 시그널도 수신하여 표시 (Wayland 공통 팝업 서버 역할). X11에서는 `unim-gui-gtk`가 담당하므로 extension은 자기 context 시그널만 처리.
- **좌표 변환**: `_adjustCursorRect()` — 외부 프론트엔드 좌표계 차이 보정
  - 네이티브 Wayland 앱(GTK3/4): 윈도우 상대좌표 + `focus_window.get_buffer_rect()` 오프셋
  - XWayland 앱(XIM/Qt): X11 절대좌표 그대로 사용
- **화면 경계 처리**: 오른쪽/아래 넘침 시 좌/상 조정, 실패 시 화면 중앙 폴백

### 2.5 TypeFIX (오타 보정 단축키)

사용자 단축키(`<Super>k`, `<Shift><Super>k`)로 최근 포커스된 컨텍스트의 **선택 영역**을 변환한다(선택이 없으면 엔진이 `None` 을 돌려 아무것도 바꾸지 않는다). `<Super>k` 는 방향 자동 판별, `<Shift><Super>k` 는 한→영 고정이다. GNOME Wayland 에서만 바인딩한다(X11 에서는 변환 경로가 없어 키를 가로채지 않는다).

- **엔진 API**: `GlobalTypeFix` (InputMethod iface, 43fbb43에서 도입) — 클립보드 미사용
- **흐름**:
  1. `Main.wm.addKeybinding()` 단축키 감지
  2. `request_surrounding()` 후 50ms 대기 (gedit/gnome-text-editor 호환)
  3. `TypeFix(direction)` DBus 호출 → `(deleteOffset, deleteCount, replacement)` 수신
  4. `delete_surrounding(offset, count)` + `commitText(replacement)` 로 치환
  5. `show-notification` 활성 시(데몬 `engine.notify` 와 AND) `Main.notify()` 로 알림
  - IME 경로(`enable-ime` 켬 + Wayland)가 없으면 변환 결과를 앱에 넣을 수 없으므로 데몬을 호출하지 않고 "실시간 입력기가 꺼져 있어 변환할 수 없다"는 알림만 띄운다.
- **direction**: 0=자동(`shortcut-normal`), 1=영→한, 2=한→영 (`shortcut-normal-reverse`)

### 2.6 AutoTypeFix (조합 중 자동 교정)

엔진이 롤백 기반 자동 교정을 감지하면 `AutoTypefixApply(deleteChars, commitText, preeditText)` 시그널을 발사.

- **수신 경로**: `dbus_ime.js` 글로벌 signal 구독 (자기 context 한정) → `_handleContextSignal`
- **적용 로직** (`extension.js` `onAutoTypeFix`):
  1. preedit 비어 있지 않으면 `clearPreedit()` 선행 (한자 단어 교체 잔상 방지)
  2. `expectSelfBackspaces(deleteChars)` — `UnimInputMethod`의 self-backspace 카운터 등록
  3. `vkbd.backspaceMultiple(deleteChars)` — 가상 키보드로 BackSpace 연타
  4. 50ms 후 `commitText(commitText)`, 다시 10ms 후 `updatePreedit(preeditText)`
- **⌫ 가 일으킨 교체**(끌어오기 되돌리기, 상용구 되돌리기): mutter 는 이미 눌린 키의 press 를 장치와 무관하게 버리므로(`meta-seat-impl.c` `update_button_count`), 사용자의 ⌫ 가 눌려 있으면 2·3 단계를 뗄 때까지 미룬다(`waitBackspaceRelease`). 자동 반복이 시작되거나 2초가 지나거나 reset 이 오면, 이 필드가 주변 글을 알려 준 경우에만(`canDeleteSurrounding` — 알린 적 없는 칸에서 `delete_surrounding` 을 부르면 mutter 가 NULL 을 읽어 셸이 죽는다) vkbd 대신 `deleteSurrounding` 으로 지운다. 아니면 뗄 때까지 기다리고(최대 10초) 반복 ⌫ 는 버린다. 그 사이 친 키는 보류한다.
- **Self-feedback 차단 (af8b563)**: vkbd가 보낸 BackSpace는 Mutter를 거쳐 `vfunc_filter_key_event`에 재진입한다. 한글 엔진이 이를 실제 backspace로 오인해 복원된 preedit 음절을 다시 깎는 self-feedback을 막기 위해 `_selfBackspaceCount`를 PRESS+RELEASE = 2×N으로 등록하고, 매칭되는 BackSpace 이벤트는 IM 처리 없이 `false` 반환으로 mutter에 통과시킨다.

### 2.7 콘텐츠 목적(Content Purpose) 억제 — 비밀번호/PIN 필드 자동 영문 전환

비밀번호·PIN 등 입력 필드에 포커스가 있으면 ATF(자동 오타 교정)·한영 자동전환을
데몬에 억제시켜야 한다(억제 체인: extension → `SetContentType(u)` DBus →
`unim::config::ContentPurpose` → `should_block_hangul()`).

**Clutter → UNIM 매핑표** (`unim_input_method.js` `CLUTTER_PURPOSE_TO_UNIM`,
로컬 `/usr/lib/x86_64-linux-gnu/mutter-14/Clutter-14.gir` 실측):

| Clutter InputContentPurpose | 값 | UNIM ContentPurpose |
|---|---|---|
| normal | 0 | Normal(0) |
| alpha | 1 | Normal(0) — GTK 표와 의도적 일치 |
| digits | 2 | Normal(0) |
| number | 3 | Number(4) |
| phone | 4 | Normal(0) |
| url | 5 | Url(5) |
| email | 6 | Email(3) |
| name | 7 | Normal(0) |
| password | 8 | **Password(1)** |
| date | 9 | Normal(0) — GTK/IBus 의 9=PIN 과 무관, passthrough 금지 |
| time | 10 | Normal(0) — GTK/IBus 의 10=TERMINAL 과 무관 |
| datetime | 11 | Normal(0) |
| terminal | 12 | Terminal(6) |

GTK(`GtkInputPurpose`)·IBus(`IBusInputPurpose`) enum 과 9·10 자리의 의미가
다르므로 그 표를 재사용하는 passthrough 는 절대 금지 — 위 Map 만 사용한다.

**PIN 구조적 미구분**: Clutter enum 에는 PIN 값이 없다. 이를 보완하기 위해
`Clutter.InputContentHintFlags.HIDDEN_TEXT`(64) 힌트가 서 있으면 purpose 가
Normal 로 떨어졌어도 Password(1)로 승격한다(`_effectivePurpose()`). `SENSITIVE_DATA`
(128)는 의도적으로 미사용 — Qt 선례(`crates/linux/unim-frontends/qt5/src/input_context.cpp:499-509`)와
동일하게 "화면에 보이는 민감 필드"(카드번호 등)까지 차단하면 오차단이 된다.

**리셋 지점은 `vfunc_focus_out`** — Normal(0) 복귀는 focus_out 에서만 송신한다.
`vfunc_focus_in`에서 무조건 Normal 을 보내지 않는 이유: Mutter 가
`vfunc_update_content_purpose` 를 `vfunc_focus_in` 보다 먼저 호출하는 순서일 경우
(호출 순서 미확정 — Clutter-14.gir 의 InputMethod vtable 선언 순서는 호출 순서를
보장하지 않음), focus_in 무조건 리셋이 방금 도착한 Password 를 즉시 덮어써 차단을
영구 무력화한다. 대신 포커스 없는 동안 도착한 purpose 는 `_pendingPurpose` 에
버퍼링해 두었다가 다음 `vfunc_focus_in` 이 flush 한다(포커스 중 도착분은 그 자리에서
즉시 송신). `vfunc_reset` 은 purpose 를 건드리지 않는다 — reset 은 필드 **내부**
조합 취소(Escape 등) 이벤트라, 여기서 Normal 로 되돌리면 비밀번호 필드 안에서
Escape 한 번에 차단이 풀리는 회귀가 된다.

**호출 순서 실측 상태(2026-07-26)**: `vfunc_update_content_purpose`/
`vfunc_update_content_hints` 에 계측 로그(`unimLog('IME', 'update_content_purpose:
clutter=...')`)를 추가했으나, 확장 재로그인 없이는 실제 gnome-shell 세션에서
Mutter 가 이 vfunc 을 호출하는지·focus_in 과의 순서가 무엇인지 관측할 수 없어
**실측은 아직 미완료**(정적 구현 + 코드 스타일 검증만 완료). 다음 실제 재로그인
QA 세션에서 `~/.unim-log` 의 `[GNOME_EXT] ... update_content_purpose` 라인 유무와
`vfunc_focus_in` 대비 순서를 확인하고 본 절을 갱신할 것. `_pendingPurpose` 더블버퍼는
이 불확실성에 대한 안전망이므로 실측 후에도 제거하지 않는다(Mutter 버전 차이 방어).

**알려진 단방향 한계(실측 TODO)**: 현재 안전망은 "포커스 없는 동안 도착한 purpose"
만 버퍼링한다. 만약 Mutter 가 **다음 필드의 purpose 를 직전 필드의 focus_out 보다
먼저**(포커스가 아직 살아있는 동안) 전달하는 순서라면, 그 값은 즉시 송신된 뒤
focus_out 의 Normal 복귀·상태 초기화(`_sentPurpose`/`_contentPurposeRaw`)에 지워져
다음 focus_in 에 flush 할 pending 이 없다 — 비밀번호 필드가 Normal 로 동작하는
under-block. 반대로 이를 막으려고 pending 을 무조건 보존하면 purpose 를 안 보내는
앱으로 이동 시 직전 Password 가 재적용되는 over-block 이 된다. 어느 쪽 순서인지는
위 계측 로그 실측으로만 확정 가능하므로, 실측에서 "focus_out 이전 도착" 순서가
관측되면 그때 pending 보존 + focus_out 시점 구분 방식으로 전환한다(오늘자 로그
실측상 focus_in/out 은 IN 221/OUT 221 엄격 교대 — 현 설계가 우선).

현재 코드는 pending 보존 쪽(over-block 분기)을 택하되 **TTL 2초**
(`PENDING_PURPOSE_TTL_US`, 단조 시각 기준)로 창을 봉쇄한다: 정상 순서(purpose 도착
직후 focus_in)는 ms 단위라 영향이 없고, 대상 필드가 포커스를 끝내 못 받고 사라진
stale pending 은 flush 시점에 폐기된다. 잔여 위험은 "pending 도착 후 2초 안에
무관한 필드가 포커스를 얻는" 좁은 창뿐이며 실측 후 재평가한다.

extension.js `_onFocusWindowChanged` 의 창 전환 fail-safe(Clutter vfunc 를 우회하는
별도 DBus focusOut/focusIn 경로에서 `!hasFocus()` 게이트로 `SetContentType(0)` 강제)는
위 실측이 끝난 뒤 2단계로 미룬다 — `hasFocus()` 접근자만 선행 추가해 두었다.


### 2.8 대상③ 거부 신호 — 선택 가능성·낡음 보고 (HANJA_WORD_SPEC v1.6 §2.4b·§4.6, 구현 — 대상③ 확정은 §6.5 (10) 실측 전까지 비활성, caps 0x4)

> **v1.6 (2026-10-12, 기현님 확정 설계)**: v1.2~v1.5 의 "idle 한자키 PRIMARY 선택 보강" 은 **퇴역**한다(아래 "퇴역" 절). 확장은 더 이상 선택을 추정하지 않는다. 대신 idle 한자키가 **커서가 걸친 단어**(대상③)를 바꾸게 되면서, 확장은 엔진이 직접 보지 못하는 사건만 **보고**하고 판정은 엔진이 한다(SoT 1곳).

text-input-v3 → mutter 경로에서 GTK3·LibreOffice(gtk3/gtk4 VCL)·Firefox 앱은 선택이 있어도 anchor=cursor 로 보고하고(gtk-3-24 imwayland.c:893-901), GTK4·Qt6·Chromium 은 anchor 를 보내지만 **불규칙하고 늦다**(2026-10-04 실측: Shift+Right 보고, Shift+Home 미보고, 마우스 선택은 다음 클릭 때 한 번 늦게, 더블클릭 선택은 미보고). 앱이 IM 에 알리지 않은 선택이 있는 채 대상③ 을 확정하면 커밋이 그 선택까지 치환해 글자가 사라지고, 낡은 surrounding 으로 대상③ 을 잡으면 엉뚱한 글자가 지워진다. 확장은 이 둘을 막는 사건을 보고한다.

- **능력 선언**: FocusIn 직후마다(멱등) `SetClientCapabilities(caps)` — 비트 계산은 gi 의존 없는 순수 함수 `capabilities.js` 의 `computeClientCapabilities(replaceEnabled)`(node 단위 시험). GSettings 키 `surrounding-word-replace`(**기본 false**, prefs 미노출, 실측 전용 — §5.1)가 false 인 동안 `0x4 POINTER_HINTS` 만, 켜면 `0x5`(`REPLACE_SURROUNDING | POINTER_HINTS`). 확장은 키를 실시간으로 읽고(`extension.js` `_readSurroundingWordReplace`, 키 없는 옛 스키마는 `has_key` 로 거르고 false), 값이 바뀌면 `dbus_ime.js` `setSurroundingWordReplace` 가 현재 컨텍스트에 능력을 다시 선언한다(시그널은 `_settingsChangedIds` 로 `disable()` 에서 해제). §6.5 (10)(`delete_surrounding` 의 바이트/문자 삭제 수) 실측 절차는 HANJA_WORD_SPEC §6.5 (10), 판정은 데몬 `[REPLACE_VERIFY]` 로그(확장 로그는 기본으로 안 남는다). `REPLACE_SURROUNDING` 이 없는 동안은 엔진이 대상③ 을 끄지만(코드는 들어 있되 도달하지 않는다), 대상② 의 신선도 게이트와 아래 거부 신호는 바로 켜진다. `SELECTION_RELIABLE` 은 선언하지 않는다(App-push 경로).
- **보고**(`SurroundingHint(kind, keyval, state)`, 응답 없이·InputContext 직렬 처리로 이후 한자키보다 먼저 반영):

| kind | 언제 보내나 | 엔진 처리(HANJA_WORD_SPEC §2.4b.6·§2.4b.7) |
|---|---|---|
| `1 KEY` | 확장이 엔진을 거치지 않고 앱으로 넘긴 키(§2.2 의 탐색·Enter/Tab/Escape·Ctrl/Alt/Super 조합 바이패스) — 조합 flush(`_flushCompose`) **뒤에** 보낸다. keyval·state 그대로, 확장은 분류하지 않는다 | 낡음 설정. Shift+탐색·Ctrl+A → 거부 플래그 설정, 평이동·편집 키 → 해제 |
| `2 POINTER_PLAIN` | stage `captured-event` 의 Shift 없는 단일 버튼 눌림(직전 눌림에서 500ms 초과) | 낡음 설정, 거부 플래그 해제 |
| `3 POINTER_SELECT` | Shift+클릭, 더블/세 번 클릭(직전 눌림 500ms 이내), 드래그(눌린 채 4px 초과 이동 — 1회만) | 낡음 설정, 거부 플래그 설정 |
| `4 PRIMARY_CHANGED` | `global.display.get_selection()` 의 `owner-changed`(`Meta.SelectionType.SELECTION_PRIMARY`). **내용은 읽지 않는다** — `St.Clipboard`·`get_text` 를 쓰지 않고 mime 이름도 조회하지 않는다(개수 조회는 kind 7 만, 아래) | 거부 플래그 설정(낡음 아님) |
| `8 POINTER_APP` (v1.8) | 앱 창 안 눌림(`vfunc_reset` 시점의 버튼 상태, 아래 "앱 창 클릭") | push 컨텍스트에서 낡음 설정·보류 취소, 거부 플래그는 원인이 FocusIn·FieldFocus 뿐일 때만 해제(그 밖의 원인은 유지) |
| `7 PRIMARY_EMPTY` (v1.8) | 한자키를 엔진에 보내기 직전, 아래 "PRIMARY 비어 있음" 조건을 모두 만족할 때 | push 컨텍스트에서 원인이 `PRIMARY_CHANGED` 단독인 거부 플래그만 해제(낡음·보류 불변) |

  - 보조 버튼은 무시, 가운데 버튼(붙여넣기)은 `POINTER_PLAIN` 과 같다(붙여넣기 커밋은 앱이 하므로 낡음이 함께 선다). 터치는 `POINTER_SELECT`(길게 눌러 선택을 구분할 수 없다 — 이모지로 가는 쪽).
  - **앱 창 클릭 (v1.8)**: stage `captured-event` 는 앱 창 안 눌림을 보지 못한다. mutter 가 앱 표면의 눌림에서 부르는 `UnimInputMethod.vfunc_reset` 시점에 `global.get_pointer()` 의 버튼 마스크로 눌림을 알아내(`_noteAppPress`) `POINTER_APP`(kind 8)를 보낸다. 눌린 곳이 글 영역인지 스크롤바·헤더바인지 알 수 없으므로 단일/더블 클릭·Shift 를 분류하지 않고 `POINTER_PLAIN`/`POINTER_SELECT` 도 보내지 않는다 — 선택의 생김·풀림은 PRIMARY(kind 4·7)에 맡긴다. 발동 판정은 순수 함수 `decideAppPress`(먼저 걸린 이유: `direct`(cursor-jump 직접 경로) → `nobtn` → `notwin`(포인터가 앱 창 안이 아님 — 셸 UI 눌림은 captured-event 가 이미 센다) → `popup` → `dup`). 같은 눌림의 중복 reset 은 직전 전송 뒤 **40ms**(`APP_PRESS_DEDUP_MS`) 안이고 버튼 마스크가 같을 때만 한 번으로 센다. 드래그는 보이지 않고 PRIMARY 변경(kind 4)이 막는다. 엔진 처리 근거는 HANJA_WORD_SPEC §2.4b.7.
  - **PRIMARY 비어 있음 (v1.8, kind 7)**: 클릭으로 선택을 해제하면 gedit(GTK3)·LibreOffice 는 PRIMARY 소유자가 없어지고 GTK4 는 없어진 직후 mimetype 0개인 소유자가 잡힌다(선택 중에는 2~13개). 확장은 `owner-changed` 때 시각과 그때의 포커스 창 id 를 기록하고(`_watchPrimaryOwner`), 한자키 직전(`_maybeSendPrimaryEmpty`)에 판정 `decidePrimaryEmpty` 가 모두 통과할 때만 kind 7 을 보낸 뒤 한자키를 보낸다. 먼저 걸린 이유: `sensitive`(비밀번호/PIN 목적) → `popup`(팝업 표시 중) → `mimes`(mimetype 개수가 0 이 아님, 조회 실패 포함) → `noowner`(`owner-changed` 를 본 적 없음) → `recent`(마지막 `owner-changed` 뒤 100ms 미만 — 드래그 중 50ms 간격 교대·GTK4 claim 중간 상태 배제) → `nowin`(포커스 창 모름) → `otherwin`(마지막 `owner-changed` 가 다른 창이 포커스를 가진 때 — 백그라운드 앱이 PRIMARY 를 놓은 경우 배제). PRIMARY 는 mimetype **개수만** 조회하며 내용·이름은 읽지도 찍지도 않는다(`_primaryMimeCount`). kind 7 은 문서를 바꾸는 사건이 아니므로 스냅샷 캐시를 낡게 하지 않는다(`SUPERSEDING_HINTS` 에 없음). 엔진 쪽 조건과 근거는 HANJA_WORD_SPEC §2.4b.7·§2.10.1.
  - 포인터 사건은 IM 포커스 창 밖 클릭도 보낸다(포커스가 바뀌면 FocusOut/FocusIn 이 뒤따르고, 엔진은 FocusIn 에서 상태를 초기화한다).
  - 비밀번호/PIN 목적(`UnimInputMethod.isSensitivePurpose()`)이어도 보고는 보낸다 — 내용이 없고 엔진이 비번 필드에서 대상③ 을 이미 막는다.
- **surrounding 전달**: Mutter `vfunc_set_surrounding` 값을 **그대로** `SetSurroundingText` 로 보낸다(가짜 anchor·가짜 텍스트 금지). 엔진이 수신을 낡음 해제로 쓴다. **포커스 이탈(`vfunc_focus_out`) 시 surrounding 캐시를 새 객체로 초기화**한다(이전 입력란 본문이 surrounding 을 안 보내는 클라이언트(VTE 등)에서 재사용되지 않게, focus_in 에서는 지우지 않음).
- **대상③ 확정**: 시그널 `ReplaceSurroundingText(a, b, text, expect)`(`uuss`; 실행 전에 마지막 surrounding 캐시로 `text[cursor−a..cursor+b] == expect` 를 대조하고 다르면 드롭, 로그 `reason=verify_mismatch` — 길이만) → `UnimInputMethod.replaceSurrounding(a, b, text)` = `delete_surrounding(-a, a+b)` → `commit_text`. 시그널은 `AutoTypefixApply` 처럼 세션 버스 글로벌 구독(자기 context path 만)으로 받는다. idle 이라 preedit 선클리어가 필요 없다. `onAutoTypeFix` 와 같은 `_hasFocus` 게이트(포커스 없으면 드롭 — 문서 무변경). Clutter 쪽은 삭제 실패를 알 수 없다 — LibreOffice 선택 상태의 삭제 거부는 엔진의 `c == 0` 방어와 거부 플래그로 막는다(HANJA_WORD_SPEC §2.4b.8).
- **캐시 재송신(v1.7)**: mutter 가 새 입력란의 `set_surrounding` 을 FocusIn·FIELD_FOCUS 보다 먼저 넘기면 엔진에 낡음이 선 채 남으므로, 확장은 필드·창 포커스를 보낸 **직후 마지막 surrounding 을 한 번 더** 보낸다(`surrounding_facts.js` `decideResend`). 가드를 모두 통과할 때만 보내고 거절 이유를 로그에 남긴다: 필드 포커스 500ms 이내(`focus_old`), 현재 필드 세대와 같은 캐시(`gen_mismatch`·`nofocus`·`nocache`), 받은 뒤 KEY·포인터 힌트·커밋이 없을 것(`dirty`), 받은 뒤 엔진으로 키를 보내지 않았을 것(`key_sent`), 스냅샷이 500ms 넘게 묵지 않았을 것(`expired`), 비밀번호/PIN 아님(`sensitive`). 표와 근거는 HANJA_WORD_SPEC §2.4b.6.
- **보고 유도 — 빈 preedit 왕복 (v1.8, LibreOffice 한정)**: LibreOffice(gtk3 VCL)는 클릭과 IM 커밋 직후에만 주변 문맥을 보고하고 엔진이 넘긴 키 뒤에는 보고하지 않는다. 한자키를 엔진에 보내기 직전(`_beforeHanjaProcessKey` → `pokeSurroundingReport`)에 판정 `decidePoke` 가 모두 통과하면 `updatePreedit('')` 로 빈 preedit 을 세웠다가, 보고가 도착하거나 250ms(`POKE_TIMEOUT_MS`)가 지나면 `null` 로 지운다. 먼저 걸린 이유: `nofocus` → `preedit`(조합 중) → `sensitive` → `popup` → `notlo`(포커스 창 wm_class 가 LibreOffice 아님) → `inflight`(진행 중인 왕복) → `cache_fresh`(스냅샷이 신선함 — 마지막 스냅샷 뒤 키·힌트가 없었음). Firefox 는 빈 조합이 선택을 지워(2026-11-15 실측) 왕복하지 않는다. **Firefox 낡음 표시(v1.9)**: 한자키 직전 `decideHanjaInvalidate`(Firefox·포커스·조합 없음·비밀번호 칸 아님·팝업 없음)가 참이면 kind 7 판정 다음, 왕복 판정 전에 `SurroundingHint(KEY, 한자키 keysym)` 를 보내고 `beginFirefoxHold()` 로 500ms(`FIREFOX_HOLD_MS`) 동안 보고를 데몬에 넘기지 않는다(`shouldForwardSurrounding`, 확장 캐시는 갱신, 문서 변경·포커스 변화에서 해제, 버린 보고는 탐침 `ff_hold_drop` 길이만) — Firefox 는 확정·클릭 직후 보고가 한 박자 늦어 엔진이 그 보고를 믿지 않게 한다. Firefox 대상③ 은 이모지다(HANJA_WORD_SPEC §2.4b.6 Firefox). 비어 있지 않은 새 preedit 이 오면 왕복을 취소한다(`pokeCancelledByPreedit`). 문서는 바뀌지 않는다(빈 preedit 은 vcl 이 무시) — "선택 삭제 금지" 규칙의 `null` 이 아닌 preedit 금지는 *팝업 표시 경로* 한정이며 이 왕복은 idle 한자키 직전의 LibreOffice 전용이다. 일반 로그는 `poke start/end why=` 뿐이고 상세 PROBE 는 develop 모드 전용. 근거는 HANJA_WORD_SPEC §2.4b.6 "보고 유도".
- **교체 대조**: `ReplaceSurroundingText` 의 `expect` 는 위 캐시로 대조한다(`verifyReplaceExpectation`). 캐시가 `dirty` 거나 범위 밖이거나 `expect` 가 비었으면 드롭한다(HANJA_WORD_SPEC §2.4b.6 · §4.6).
- **오프셋 단위**: Mutter `vfunc_set_surrounding` 의 cursor/anchor 와 데몬 엔진(Rust `chars()`)은 모두 **코드포인트** 단위다(2026-10-04 실측: 커밋 뒤 cursor 57→58 문자, len 228→231 바이트). `delete_surrounding` 의 a·b 도 코드포인트(구간은 전부 한글 완성 음절이라 BMP).
- **선택 삭제 금지(회귀 방지, 유지)**: 팝업(한자·특수·이모지) 표시 경로는 null 이 아닌 preedit(빈·투명·ZWSP 포함)을 세우지 않는다 — GTK4 GtkTextView 가 preedit-start 에서 선택을 지운다(ce32aed). 시험이 `onShowEmoji`·`onShowHanja`·`onShowSpecial` 본문에 `updatePreedit` 호출이 없고 `updatePreedit(ZWSP)` 호출이 없음을 정적으로 검사한다.
- **로그**: 한자키마다 엔진이 결정 이유 코드를 남긴다(HANJA_WORD_SPEC §2.8). 확장은 보낸 힌트의 kind·keyval(탐색·편집 키만 이름, 문자 키는 `char`)만 남긴다. surrounding·PRIMARY 내용은 남기지 않는다(PRIMARY 는 읽지도 않는다).
- **금지**: 클립보드 읽기·쓰기·백업·복원 (PRIMARY 의 mimetype **개수** 조회는 클립보드 읽기가 아니다 — 내용·이름을 읽지 않는다)(메모리 feedback_no_clipboard_typefix 취지 — v1.6 부터 읽기도 금지).
- **시험**: 판정 순수 함수 `decidePoke`·`decideAppPress`·`decidePrimaryEmpty` 의 표는 `tools/test-gnome-surrounding-hints.mjs`(v1.8). 포인터 분류(단일·Shift·500ms 더블클릭·4px 드래그·보조/가운데 버튼)를 gi 의존 없는 순수 모듈로 떼어 node 단위 시험(`make test-gnome-logic` 자리 재사용, `make check-compat` 포함). 정적 시험에 "`St.Clipboard`·PRIMARY `get_text` 호출 없음" 을 더한다.

#### 2.8.1 퇴역 — idle 한자키 PRIMARY 선택 보강 (v1.2~v1.5, 2026-10-04~06)

아래는 v1.6 에서 걷어 낸 것(2026-10-12 삭제 — 백업 `~/backup/unim-wip-20261012-primary/`). 근거는 HANJA_WORD_SPEC §2.10.1(LibreOffice 가 PRIMARY 를 첫 읽기 시점에 굳힘·editeng 키보드 선택 미반영·mozc 도 PRIMARY 감시 제거).

| 퇴역 항목 | 위치 |
|---|---|
| 발동 게이트·이유 코드(`nokey`·`mod`·`nofocus`·`preedit`·`popup`·`sensitive`·`nosur`·`selknown`·`ok`)와 `PRIMARY 게이트:` 로그 | `KeyHandler._primaryGateReason` |
| PRIMARY 비동기 읽기(150ms)·읽는 동안 키 큐(`_processingKey`/`_keyQueue`) 재정렬·KEY_RELEASE 지연 큐잉(`setKeyReleaseHandler`) | `key_handler.js` `_probePrimaryThenProcess` 일대 |
| 읽기 실패 이유 코드(`noowner`·`nomime`·`xfer`·`empty`·`timeout`)·mime 조회 | `classifyPrimaryRead` |
| 판정 — 인접(커서 바로 앞/뒤 정확 일치)·모호 거부·유일 일치(2자 이상) | `primary_selection.js` `decidePrimarySelection`·`decidePrimaryUnique`·`decidePrimary` |
| 키보드 선택 길이 추적·대조(`kbdmismatch`, 상태 `collapsed`/`known`/`unknown`) | `kbdSelStep`·`kbdSelOnPointer`·`kbdSelOnFocus`·`decideKbdMismatch`, `KeyHandler._trackKbdKey`·`_trackPointer`·`_watchImFocus`(포인터 분류 일부는 위 `POINTER_*` 보고로 재사용 가능) |
| 가짜 anchor `SetSurroundingText` 송신 후 Mutter 값으로 복원 | `key_handler.js` 적용 경로 |
| 시험 | `scripts/test-gnome-primary-selection.mjs` |

`_processingKey`/`_keyQueue` 의 **본래 용도**(동기 `ProcessKeyEvent` 재진입 방지, §2.2 Key Queue 패턴)는 유지한다 — 걷는 것은 PRIMARY 읽기 대기에 덧붙인 부분뿐이다.

---

## 3. DBus 통신 (`dbus_ime.js`)

`Gio.DBusProxy`를 사용하여 동기(Sync) 호출 위주로 구현. 입력 경로 호출은 타임아웃
500ms(`DBUS_TIMEOUT_MS`), 연결 수립용 `CreateInputContext` 만 2000ms
(`DBUS_SETUP_TIMEOUT_MS`) — 갓 기동한 데몬은 엔진을 새로 만드느라 500ms 를 넘긴다.

### 3.1 Config 캐시

- 시작 시 **`GetConfigJson`** 1회 호출로 `_configCache`에 전체 설정 스냅샷 로드
- **`ConfigChangedJson`** 시그널(InputMethod iface)로 실시간 갱신
- `getCachedConfig()` / `setOnConfigChanged(cb)` API로 소비자(모드 스위치·AutoTypeFix 옵션 등)가 매 키 입력 DBus 호출 없이 최신 값을 참조
- 단일 진실 공급원은 `~/.config/unim/config.json`

### 3.2 주요 DBus 메서드 (Context/Method)

| 메서드 | iface | 역할 |
|--------|-------|------|
| `CreateInputContext(client, windowId)` | InputMethod | 컨텍스트 생성, path 반환 |
| `GetConfigJson` | InputMethod | 전체 설정 JSON 문자열 반환 |
| `TypeFix(direction)` | InputMethod | 글로벌 TypeFIX 실행 (offset, count, replacement) |
| `GetConfig(key)` | InputMethod | 단일 키 조회 (레거시) |
| `ProcessKeyEvent(keyval, keycode, state)` | InputContext | `(consumed, preedit, commit)` 반환 |
| `FocusIn(windowId)` / `FocusOut` | InputContext | 포커스 알림. FocusOut은 조합 중 텍스트 반환 |
| `Reset` | InputContext | 입력 상태 초기화 |
| `SetContentType(purpose)` | InputContext | UNIM ContentPurpose 원시값 통지 → ATF·한영전환 억제(§2.7). `vfunc_focus_out` 에서만 Normal(0) 복귀 |
| `ReportCursorRect(x,y,w,h)` | InputContext | 커서 좌표 보고 |
| `SetSurroundingText(text, cursor, anchor)` | InputContext | 주변 텍스트 전달 |
| `SetClientCapabilities(caps)` | InputContext | (v1.6) 프런트 능력 비트 통지(fire-and-forget, `focusIn()` 끝에서 매번). `caps` = `0x1 REPLACE_SURROUNDING`·`0x2 SELECTION_RELIABLE`·`0x4 POINTER_HINTS`(§2.8) |
| `SurroundingHint(kind, keyval, state)` | InputContext | (v1.6) 대상③ 거부 신호 보고(fire-and-forget): 1 KEY · 2 POINTER_PLAIN · 3 POINTER_SELECT · 4 PRIMARY_CHANGED · 5 SELECTION_UNKNOWN · 6 FIELD_FOCUS(신설 — `vfunc_focus_in` 마다, 구버전 데몬은 무시) (§2.8) |
| `GetHanjaCandidates` / `SelectHanja(idx)` / `CancelHanja` | InputContext | 한자 변환 |
| `GetSpecialCharCandidates` / `SelectSpecialChar(idx)` / `CancelSpecialChar` | InputContext | 특수문자 변환 |
| `Destroy` | InputContext | 컨텍스트 파괴 |

### 3.3 수신 시그널 — `_handleContextSignal` dispatch

| 시그널 | iface | 처리 경로 |
|--------|-------|-----------|
| `GlobalModeChanged(isKorean)` | InputMethod | 인디케이터 아이콘 갱신 |
| `ConfigChangedJson(jsonStr)` | InputMethod | `_configCache` 갱신 + 콜백 |
| `ShowHanjaPopup(target, candidates, rect)` | InputContext | → `_onShowHanja` (활성화 + 커서) |
| `ShowSpecialPopup(target, characters, topRow, rect)` | InputContext | → `_onShowSpecial` |
| `ShowEmojiPopupV2(catId, items, top_row, recent, cats, rect, home_row)` | InputContext | → `_onShowEmoji` |
| `HidePopup` | InputContext | → `_onHidePopup` |
| `PopupNavigate(page, totalPages, selected, rows, cols, selRow, selCol)` | InputContext | (legacy v3.2 부터 PopupRender 와 dual-emit) → `_onPopupNavigate` (셀/그리드 갱신용) |
| `HanjaBookmarkChanged(index, bookmarked)` | InputContext | → `_onHanjaBookmarkChanged` |
| `HanjaCandidatesReordered(target, hanjas, meanings, bookmarks, newCursor, page, selR, selC, bookmarked, wasBookmarked)` | InputContext | → `_onHanjaCandidatesReordered` (cursor flash 분기) |
| `PopupRender(...)` (v3.2) | InputContext | → `_onPopupRender` — 통합 view_model. 헤더/푸터/탭 라벨/확장 아이콘 등 daemon 산출 문자열 일괄 적용. 자세한 페이로드는 [`docs/dev/specs/POPUP_SPEC.md`](../../../docs/dev/specs/POPUP_SPEC.md) §10 참조. |
| `AutoTypefixApply(deleteChars, commit, preedit)` | InputContext | 자기 context에서만 `_onAutoTypeFix` 호출. 한자 단어 교체에도 사용(preedit_text="") |
| `ReplaceSurroundingText(deleteBefore, deleteAfter, commit, expect)` (v1.6, `uuss`) | InputContext | 자기 context에서만 `_onReplaceSurrounding` 호출 → `extension.js` 가 `_hasFocus` 게이트 뒤 `replaceSurrounding`. 대상③ 확정(능력 `0x1` 선언 전에는 도달하지 않음, §2.8) |

- InputContext 시그널은 `_icProxy` g-signal과 **세션 버스 글로벌 구독(`signal_subscribe`)** 두 경로를 병용. 자기 context는 proxy 경로, 외부 context(Wayland 전용)는 글로벌 경로로 처리하여 중복 방지.
- `AutoTypefixApply`·`ReplaceSurroundingText`는 proxy introspection 미등록 가능성 때문에 자기 context도 글로벌 경로에서 dispatch(proxy 경로에서는 return, 데몬 세션 재구성 때 두 구독 모두 해제).

### 3.x 데몬 교체·재시작 추종 (NameOwnerChanged)

`unim-daemon --replace` 는 버스 이름 `org.atit.unim.InputMethod` 의 **소유자만**
바꾼다. 한 번 만든 `Gio.DBusProxy` 는 옛 소유자의 고유 이름(`:1.2` 등)에 묶여
있어, 교체 뒤에는 살아 있는 객체처럼 보이면서 호출만 조용히 실패한다. 예전에는
이 상태에서 벗어나는 길이 확장을 껐다 켜는 것뿐이었다.

`dbus_ime.js` 가 `Gio.DBus.watch_name()` 으로 이름을 감시해 스스로 따라간다.

| 사건 | 동작 |
|---|---|
| vanished | 데몬 쪽 프록시·시그널 구독 해제, `isConnected=false`, `onHidePopup` 1회 발행 후 `onLost` |
| appeared | 헐고 다시 짓는다 — IM 프록시 → Config 로드 → `CreateInputContext` → 시그널 재구독, 성공하면 `onReady` |

- **항상 헐고 짓는다**: `--replace` 는 vanished 없이 소유자만 바뀌어 오기도 해서
  이벤트 순서에 기대지 않는다.
- **재시도 백오프** 300·800·2000·4000ms: 이름을 잡은 직후의 데몬은 아직 요청을
  받을 준비가 안 됐을 수 있는데, `NameOwnerChanged` 는 한 번뿐이라 첫 시도가
  실패하면 다시 부를 계기가 없다. 4회 실패하면 다음 소유자 변경까지 기다린다.
- **팝업 정리**: 데몬이 죽으면 `HidePopup` 을 보낼 주체가 없어 팝업이 화면에
  남는다. 렌더러만 접으며 확장은 여전히 팝업 상태를 보유하지 않는다.
- **호출자 몫**: `InputContext` 가 새로 만들어지므로 데몬 쪽에만 있던 상태는
  `setDaemonLifecycleCallbacks({onReady})` 에서 다시 심는다 —
  `extension.js` 가 `RegisterFrontend` 와 (IME 사용 중이면) `FocusIn` 을 재전송한다.
- popup-service 구독은 **별도 서비스**라 데몬 교체 때 건드리지 않는다
  (재구축 시 중복 구독 방지 가드 있음).

---

## 4. Wayland 통합 상세

### 4.1 UnimInputMethod (Clutter.InputMethod 서브클래스)

`GObject.registerClass()`로 등록되어 vfunc이 C vtable에 바인딩됩니다.

| vfunc | 역할 |
|-------|------|
| `vfunc_filter_key_event(event)` | 키 이벤트 가로채기 → self-BS 우회 → KeyHandler 위임 (IBus 패턴, 항상 true) |
| `vfunc_focus_in(focus)` | 포커스 획득 |
| `vfunc_focus_out()` | 포커스 상실 → 팝업 정리 + 조합 커밋 |
| `vfunc_reset()` | 입력 상태 리셋 |
| `vfunc_set_cursor_location(rect)` | 커서 위치 저장 (팝업 배치용) |
| `vfunc_set_surrounding(text, cursor, anchor)` | 주변 텍스트 수신 (TypeFIX용). 한자 선택 변환(대상②)·접두 정합성 검증 용도 |
| `vfunc_update_content_hints(hints)` | 힌트 저장 → `_applyContentPurpose()` 재판정(§2.7) |
| `vfunc_update_content_purpose(purpose)` | Clutter 원시값 저장 → `CLUTTER_PURPOSE_TO_UNIM` 매핑 → `_applyContentPurpose()`(§2.7) |

**공개 API:**
- `commitText(text)`, `updatePreedit(text)`, `clearPreedit()`
- `setActive(active)`, `cursorRect` (getter), `hasFocus()`
- `setKeyHandler(handler)`, `setFocusOutHandler(handler)`, `setResetHandler(handler)`
- **`setContentTypeHandler(handler)`** — content purpose 변경 시 `(unimPurpose) => void` 호출(§2.7)
- **`expectSelfBackspaces(n)`** — AutoTypeFix self-feedback 차단용 카운터. 주입한 BackSpace PRESS 수 `n` 을 센다(RELEASE 는 본 PRESS 의 짝만 소비, 1초 만료, focus_out·reset 에서 폐기)

### 4.2 플랫폼별 IM 모듈과의 관계

| 대상 | 처리 주체 | 비고 |
|------|-----------|------|
| Wayland 네이티브 앱 | GNOME IM (Backend level) | vfunc이 먼저 키를 소비 |
| X11/XWayland 앱 | GTK/Qt IM 모듈 또는 XIM | GNOME IM은 `captured-event` 폴백 |
| GNOME Shell UI | GNOME IM | 유일한 처리자 |

- `GTK_IM_MODULE=unim` 환경에서 GTK 앱은 자체 IM 모듈이 로드되지만, GNOME IM이 먼저 키를 소비하므로 충돌 없음
- Backend IM 등록 시 `captured-event`에서 자동으로 스킵하여 이중 처리 방지

---

### 4.3 화면 키보드 글쇠 보내기 (`screen_keyboard.js`)

GNOME Wayland 는 밖의 프로세스가 글쇠를 넣는 길을 열어 두지 않으므로 확장이 대신 넣는다. Wayland 세션에서만 만든다.

- `unim-osk` 는 세션 버스의 `org.gnome.Shell`, `/org/atit/unim/ScreenKeyboard`, `org.atit.unim.ScreenKeyboard` 의 `Show`·`Hide`·`Toggle` 을 부르고 끝난다. 확장이 `unim-osk --gnome-pipe` 를 자식으로 띄운다.
- 글쇠는 자식의 표준 출력으로만 받는다. 한 줄이 한 번에 보낼 묶음이고 `29+ 46+ 46- 29-` 처럼 evdev 코드와 누름(`+`)·뗌(`-`)을 적는다. D-Bus 에는 글쇠를 넣는 메서드가 없어, 다른 프로그램이 이 길로 글쇠를 넣을 수 없다.
- 줄 앞에 `num` 이 붙으면(`num 71+ 71-`) 숫자패드 글쇠다. NumLock 이 꺼져 있으면 먼저 켜고 켠 채로 둔다.
- 셸의 「느린 키」가 켜져 있으면 그 시간만큼 눌러 준다. 자식이 끝나면 눌린 글쇠를 모두 뗀다.
- 자식에게 보내는 명령(`show`·`hide`·`toggle`)은 비동기로 쓴다. 자식이 멈춰도 셸이 기다리지 않는다. 자식은 창이 보이고 숨을 때 `shown`·`hidden` 한 줄로 알린다.
- 로그인할 때 자동으로 켜진 `unim-osk --background` 는 `Wait` 를 부르고 끝난다. 확장이 창을 숨긴 채로 자식을 띄워 입력 칸을 기다리게 한다.
- 숫자패드 팝업(`unim-osk --pad`)도 같은 길을 쓴다. 객체 경로만 `/org/atit/unim/KeypadPopup` 으로 다르고 자식 프로세스도 따로다. 확장이 켜질 때 스스로 띄우고(설정에서 껐으면 바로 끝난다), 설정이 바뀌어 데몬이 `unim-osk --pad` 를 부르면 그 프로세스가 `Wait` 를 부르고 끝나 확장이 `--gnome-pipe --pad` 로 다시 띄운다.
- 세션이 잠기면 자식이 끝나고, 풀리면 잠기기 전에 보이던 대로(보임 또는 숨어 기다림) 다시 연다. 글쇠 코드와 글자는 로그에 남기지 않는다.

## 5. 설정 (Settings)

### 5.1 GSettings 스키마 (`schemas/org.gnome.shell.extensions.unim.gschema.xml`)

**Phase 8 Settings Cleanup (2026-04)** 이후, 이 스키마는 GNOME Shell API에 직접 의존하는 키만 남긴다. 일반 설정(자판·입력 모드·한자키·AutoTypeFix 등)은 모두 `~/.config/unim/config.json`(SSoT)에서 관리하며 `GetConfigJson`/`ConfigChangedJson`으로 동기화된다.

| 키 | 타입 | 설명 |
|----|------|------|
| `enable-extension` | bool | 변환 단축키 3종 활성(prefs 에 노출하지 않음). 꺼지면 바인딩 자체를 걸지 않는다. 확장 전체를 끄지 않는다 |
| `show-notification` | bool | 변환·사전 등록 단축키 결과를 `Main.notify()` 로 알림(데몬 `engine.notify` 와 AND) |
| `show-panel-indicator` | bool | 폐기. 값은 읽지 않는다 |
| `panel-click-action` | enum(`toggle-mode`\|`menu`) | 인디케이터 좌클릭 동작 |
| `voice-bar-x`, `voice-bar-y` | int | 음성 막대 위치 기억(-1 = 기본) |
| `enable-ime` | bool | Clutter.InputMethod 기반 실시간 IME. 기본 `true`. GNOME Wayland 세션에서만 적용되고 X11 에서는 값과 무관하게 건너뛴다 |
| `surrounding-word-replace` | bool | 대상③ 스위치(아래) |
| `shortcut-normal` | strv | 변환 단축키, 방향 자동 판별 (기본 `<Super>k`). 빈 값 = 사용 안 함 |
| `shortcut-normal-reverse` | strv | 한→영 고정 변환 단축키 (기본 `<Shift><Super>k`). 빈 값 = 사용 안 함 |
| `shortcut-register-userdict` | strv | 선택 영역을 역방향 교정 사전에 등록 (기본 `<Super>e`). 빈 값 = 사용 안 함 |

총 **11개 키**. 이전 버전의 18개 키에서 대폭 축소되었다. `<Super>e` 는 기본 GNOME 에서 홈 폴더 열기 단축키와 겹칠 수 있다. 겹치면 prefs 에서 다른 조합으로 바꾼다(기본값은 바꾸지 않는다).

**GNOME 전용 GSettings 키 예외 — `surrounding-word-replace`** (bool, 기본 `true` — 0.4.5 부터, 2026-11 실측 완료 뒤 기현님 승인. 그 전에는 `false` 실측용): 대상③ 스위치. 켜면 `SetClientCapabilities` 가 `0x5`, 끄면 `0x4`(§2.8). 이 키는 **prefs UI 에 노출하지 않으며**(`gsettings --schemadir <확장 schemas 경로> set …` 로만 바꾼다), **"설정은 엔진·GUI·CLI 3지점 싱크" 원칙의 대상이 아닌 GNOME 전용 GSettings 키 예외**다 — 실측(TextEditor·gedit·LibreOffice·Chrome 교체 정상, Firefox 는 v1.9 낡음 표시로 이모지)을 마쳐 기본으로 켰고, 끄면 커서가 걸친 단어에서 한자키가 이모지로 돌아간다(비상 스위치).

### 5.2 `prefs.js` UX

- 첫 페이지 상단의 **"UNIM 설정 앱 열기"** 행이 `Gio.Subprocess`로 `unim-settings`를 띄운다. 자판·AutoTypeFix·한자키 등 일반 설정은 모두 그 앱에서 편집.
- 이어서 표시(notification/click-action), IME 활성, 변환 단축키만 직접 편집.
- Wayland 세션이 아니면 `enable-ime` 행은 비활성화되고 부제가 안내문으로 바뀐다. 변환 단축키 그룹 설명에도 IME 가 꺼져 있으면 변환되지 않는다는 조건이 붙는다.
- 단축키 행을 누르면 키 캡처 대화상자가 열려 다음에 누른 조합을 받는다. Esc = 취소, Backspace = 사용 안 함(빈 값 저장). Ctrl·Alt·Super 중 하나가 없는 조합과 다른 단축키가 이미 쓰는 조합은 받지 않는다. 대화상자는 키 이벤트를 CAPTURE 단계에서 받고 Wayland 컴포지터 단축키를 억제한다.
- `unim-settings` 실행 실패 시 `Adw.Toast`로 폴백 안내.

### 5.3 인디케이터 메뉴

- 헤더: 데몬 연결 상태 / 입력 대기 / 현재 모드. IME 경로가 꺼져 있으면 "입력 대기"는 쓰지 않고 데몬 연결 상태와 모드만 보인다. 상태는 색 클래스(`unim-state-*`)로도 구분한다.
- "한국어 모드", "영어 모드" 선택 (체크 오너먼트). 데몬에 연결되기 전에는 체크를 숨기고 항목을 잠근다.
- "자동 오타 교정 (AutoTypeFix)" 체크 항목: 데몬 `GetConfig`/`SetConfig` 의 `auto_typefix` 가 원본이며 메뉴를 열 때마다 다시 읽는다.
- "한글 자판", "영문 자판", "음성 모델" 펼침 항목(`quick_select.js`): 목록은 데몬 `GetQuickMenu` 로 메뉴를 열 때마다 받고, 고르면 `SetConfig` 로 저장한다. 데몬에 연결되지 않았으면 숨긴다. 음성 모델은 받아 둔 모델과 `unim-voice` 가 있을 때만 보인다.
- "UNIM 설정 (Settings)..." → `unim-settings` 실행. 실패하면 `Main.notify`.
- "GNOME 확장 설정 (Extension)..." → `Extension.openPreferences()` (`prefs.js`)
- "키맵 스튜디오", "타자 연습" → 실행 파일이 PATH 에 있을 때만 보인다.
- "음성 입력 켜기/끄기" → `unim-voice` 가 있을 때만 보이며 `voice_settings.js` 의 `voiceToggle()` 을 부른다.
- "화면 키보드 (On-Screen Keyboard)" → `unim-osk --toggle`. Wayland 에서는 4.3 의 경로로 확장이 창을 띄운다.
- "UNIM 데몬 다시 연결" → 데몬 연결이 없을 때만 보이며 D-Bus 활성화를 다시 시도한다. 데몬이 나타나면 처음 연결에 실패했던 확장 쪽 D-Bus 세션과 IME 경로도 다시 세운다(`ensureDaemonSession`). 연결이 없을 때는 패널 좌클릭이 한/영 전환 대신 메뉴를 연다.
- 패널 버튼의 접근성 이름은 현재 상태 문구를 따른다.

### 5.4 구 GSettings → config.json 마이그레이션

레거시 GSettings 트리에서 `config.json`로의 일회성 마이그레이션은 `crates/linux/unim-daemon/src/migration.rs`에서 수행하며, `~/.config/unim/.migrated-v2` 가드 파일로 재실행을 방지한다. extension 자체는 더 이상 일반 설정을 GSettings에 기록하지 않는다.

---

## 6. 알려진 이슈 및 제한사항

### 6.1 IBus와의 충돌

GNOME 설정에서 IBus 입력기가 활성화되어 있으면 키 이벤트 경합이 발생할 수 있다. UNIM 확장을 사용할 때는 IBus를 비활성화하는 것이 좋다.

### 6.2 커서 위치 정확도

`vfunc_set_cursor_location`으로 받는 커서 rect는 앱이 `text-input-v3` 프로토콜로 보고한 값이다. 일부 앱에서는 정확한 위치를 보고하지 않으며, 이 경우 팝업이 화면 중앙에 폴백 배치된다.

---

## 7. 설치 및 빌드

```bash
# 확장 빌드 및 로컬 배포 (개발 전용 — 아래 경고 참고)
make dev-extension

# 시스템 설치
make install-extension

# 로그 확인
journalctl -f -o cat /usr/bin/gnome-shell | grep unim
```

> [!warning] 사용자 사본이 시스템 설치본을 가린다
> `make dev-extension` 은 `~/.local/share/gnome-shell/extensions/<UUID>/` 에 사본을 만든다. GNOME Shell 은 **사용자 디렉터리를 먼저 로드**하므로, 같은 UUID 의 시스템 설치본(deb·`make install`)을 가린다 — 새 버전을 설치해도 옛 코드가 계속 돌아 "증상이 그대로"처럼 보인다(2026-10-04: 0.4.1 사본이 0.4.4 를 가림). 확인: `gnome-extensions info unim-gnome@from104.github.io` 의 경로, 그리고 셸 로그의 `Extension 활성화 시작... version=… path=…` 줄(0.4.4 이상에서 남김). 개발이 끝나면 사본을 지우고(`rm -r ~/.local/share/gnome-shell/extensions/unim-gnome@from104.github.io`) 재로그인한다. `make install-extension` 과 deb `unim-gnome` postinst 는 사본이 있으면 경고한다(삭제는 하지 않음).

### 7.1 로그인 없이 새 판으로 바꾸기

GNOME Shell 은 같은 주소의 모듈을 한 번만 읽는다. 그래서 설치본(deb·rpm·`make install`·`make dev-extension-hot`)은 `tools/stage-gnome-extension.sh` 가 아래 모양으로 놓는다.

| 경로 | 내용 |
|------|------|
| `extension.js` | `loader.js`. 로그인할 때만 바뀐다 |
| `current` | 지금 판 폴더 이름 |
| `<버전>-<내용 해시>/` | 확장 본체 한 벌. 내용이 바뀌면 이름(주소)도 바뀐다 |
| `prefs.js`, `schemas/`, `locale/` 등 | 셸과 설정 창이 직접 읽는 것 |

1. 적재기는 판 폴더를 `$XDG_RUNTIME_DIR/unim/` 에 복사해 거기서 읽는다. 패키지가 옛 판을 지워도 도는 판의 아이콘·스키마가 남는다.
2. deb postinst·rpm posttrans 가 `/run/unim-gnome-reload` 를 건드리면 적재기가 **새 판의** `upgrade.js` 를 읽어 맡긴다.
3. 실행 파일이 바뀐 프로세스(`/proc/<pid>/exe` 가 `(deleted)`)만 교체한다. 입력이 1.5초 멈추고 음성 입력 중이 아닐 때 바꾼다.
4. GTK·Qt 모듈과 XIM 은 데몬이 바뀌면 다시 붙지 못한다. X11 창이나 그 모듈을 올린 창이 있으면 확장까지 그대로 두고 알림으로 묻는다. 확장과 데몬은 D-Bus 계약을 함께 쓰므로 따로 바꾸지 않는다.
5. 새 판을 읽지 못하면 옛 판이 계속 돈다.
6. 패널 메뉴 「UNIM 다시 시작」(`restartAll`)은 같은 길을 사용자가 직접 부른다. 판이 같아도 확장·데몬·팝업·음성을 모두 바꾸고, 5초가 지나면 조합 중이거나 답이 없는 프로세스도 기다리지 않는다. 4의 앱이 있으면 먼저 확인 창으로 묻는다. 적재기 없이 읽힌 확장(개발용 사본)에서는 항목이 보이지 않는다.
