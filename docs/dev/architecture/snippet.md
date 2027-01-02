# 상용구 (Text Snippet)

등록한 약어 뒤에 트리거 접미 문자열(기본 `..`)을 치면 약어와 트리거를 지우고 등록한 내용을 넣는다.

## 동작

- 약어 앞은 공백·줄 시작·구두점(글자·숫자·`_` 가 아닌 글자)이어야 한다. 경계를 모르면(커서 이동·클릭 뒤) 확장하지 않는다. 다만 Linux 에서 포커스를 얻은 뒤 커서 앞 글을 한 번도 알려 주지 않은 앱(터미널 등)은 앞 글을 끝내 알 수 없으므로, 모르는 앞을 경계로 보고 확장한다.
- 한글 조합 중이면 트리거의 첫 글자가 조합을 확정하므로, 확정된 글에서 약어를 찾는다.
- 확장 뒤 공백을 붙이지 않는다. 숫자패드 영문의 `0` 으로 트리거를 확정했을 때만 그 빈칸이 내용 뒤에 붙는다.
- 확장 직후 되돌리기 키(기본 Shift+Backspace)를 누르면 `약어..` 로 되돌린다. 다른 키를 하나라도 치면 되돌리기는 끝난다.
- 상용구가 자동 오타 교정보다 우선이다. 커서 앞 낱말이 등록된 약어의 앞부분이면 오타 교정을 건너뛴다(`snippet_blocks_atf`).
- 비밀번호·PIN 칸에서는 꼬리를 모으지 않고 확장·되돌리기·등록 단축키가 모두 앱으로 간다.
- 등록 단축키(기본 Ctrl+Shift+F8)는 등록 창을 띄운다. 선택 영역이 있으면 선택 글을 약어로 채운다.

## 저장

- `~/.config/unim/snippets.toml` (Windows `%APPDATA%\unim\snippets.toml`), UTF-8 TOML. `version = 1` 과 `[[snippet]]` 표(`abbr`, `text`, 선택 `created_at`·`updated_at`).
- 규칙(원본은 `snippet.rs` 의 `validate_*`)
  - 약어: 2~32자. 한글(음절·호환 자모), 영문, 숫자, 기호 `- _ + = / : ; , ! ? @ # $ % ^ & * ~ |`. 편집기가 짝을 자동으로 넣는 따옴표·괄호, `\`, 기본 트리거의 `.` 은 뺐다.
  - 내용: 1~255자(유니코드 코드포인트), 줄바꿈 불가(`\n`·`\r`·U+000B·U+000C·U+0085·U+2028·U+2029). 탭은 된다. Windows Chrome 이 여러 줄 내용의 줄바꿈을 빠뜨리고 메신저에서는 줄바꿈이 전송이 될 수 있어 막았다.
  - 트리거: ASCII 기호 1~4자.
- 예전 규칙(여러 줄, 1만 자, 약어에 공백·`.` 을 뺀 모든 글자)으로 저장한 항목은 지우거나 잘라 내지 않는다. 파일에 그대로 두고 매칭에서만 빼며, 설정 앱(⚠)과 `unim-cli snippet list` 가 까닭을 보인다. 삭제 되돌리기는 검사 없이 되넣는다(`SnippetStore::restore`).
- 규칙에 맞지 않는 트리거가 설정에 있으면 설정은 그대로 두고 엔진이 `..` 로 동작한다. 설정 앱은 트리거 칸 아래에 알린다.
- 깨진 파일은 읽기 전용(빈 목록)으로 열고 저장을 거부한다. 규칙 위반·겹치는 항목은 보관하되 매칭에서 뺀다.
- TSV: 한 줄 `약어\t내용`. 내보내기는 규칙에 맞지 않는 항목도 모두 적고, 가져오기는 규칙에 맞는 줄만 받는다. 내용의 `\`·탭·줄바꿈은 `\\`·`\t`·`\n`·`\r`.
- 로그에 약어·내용을 남기지 않는다.

## 설정 (`engine.snippet`)

| 키 | 기본 | 뜻 |
| --- | --- | --- |
| `enabled` | true | 꺼지면 확장·되돌리기·등록 단축키 모두 앱으로 |
| `trigger` | `..` | 트리거 접미 문자열 |
| `exclude_apps` | [] | 확장을 끌 앱(app id·실행 파일명, 대소문자 무시 정확 일치). 등록 단축키는 동작 |
| `register_keys` | [`Ctrl+Shift+F8`] | 등록 창 단축키 (`parse_atf_hotkey` 문법) |
| `undo_keys` | [`Shift+Backspace`] | 되돌리기 단축키 |

## 엔진 API (`crates/core/unim/src/input_engine/snippet_track.rs`)

엔진은 키마다 늘어난 확정 글(`commit_buffer`)을 꼬리 버퍼에 붙여 문서를 따라간다. 모아치기 idle flush 와 외부 한/영 전환 flush 도 반영한다.

| 호출 | 누가 | 뜻 |
| --- | --- | --- |
| `set_snippet_config(&Config)` | 엔진 생성(자동)·설정 리로드 | 트리거·되돌리기 키·등록 키 |
| `set_snippet_index(Arc<SnippetIndex>)` | 호스트 | 파일 (재)로드 뒤 |
| `set_snippet_enabled(bool)` | 호스트 | `enabled && !제외 앱 && 교체 가능 프런트` |
| `set_snippet_replace_capable(bool)` | 호스트 | 교체 페이로드를 실행할 수 있음 |
| `set_snippet_register_capable(bool)` | 호스트 | 등록 창을 띄울 수 있음. false 면 등록 키를 소비하지 않는다 |
| `set_snippet_trust_silent_app(bool)` | 호스트(Linux 데몬만 true) | 글을 알려 주지 않는 앱에서 모르는 앞을 경계로 본다 |
| `take_snippet_replacement()` | 키마다 | 확장·되돌리기 페이로드 |
| `take_snippet_register()` | 키마다 | 등록 단축키. `Some(선택 글)`, 빈 문자열은 선택 없음 |
| `snippet_blocks_atf()` | 오타 교정 판정 직전 | true 면 오타 교정 건너뜀 |
| `snippet_mark()` · `snippet_follow_typefix(&mark, 지운 수, 확정 글)` | 자동 오타 교정 직전 · 적용 뒤 | 꼬리를 교정된 글로 맞춘다. 교정된 낱말에 바로 트리거를 쳐도 확장된다. 교정을 철회하면 `snippet_reset()` |
| `preedit_committed_by_host()` | 조합 중이던 글을 호스트가 그대로 확정했을 때 | 그 글을 꼬리에 붙이고 조합을 비운다. `remove_preedit()` 만 부르면 꼬리가 문서보다 짧아진다 |
| `snippet_reset()` | 한자 교체·ATF 되돌리기 뒤 | 꼬리를 비우고 다음 경계까지 확장하지 않는다 |
| `snippet_reset_after(&str)` | 오타 교정·포커스 이동·Reset 뒤(클릭도 같은 상태로 만든다) | 꼬리를 비우고 넣은 글의 끝 글자로 경계를 정한다. 빈 글이면 앞 글을 모르는 상태 |
| `is_snippet_register_key` / `is_snippet_undo_armed` | 프런트 소비 판정 | 수정자가 엔진까지 오지 않는 호스트(TSF)용 |

### 호스트 계약 (`take_snippet_replacement` 가 `Some`)

- 이 키의 확정 글과 preedit 변경을 앱에 보내지 않는다.
- 커서 앞 `delete_chars` 자(= `delete_text`)를 지우고 `insert` 를 넣는다. 바이트 단위로 지우는 경로(Wayland input-method)는 `delete_text.len()` 을 쓴다.
- 이 키에서 자동 오타 교정을 하지 않고 ATF 키스트로크 버퍼를 버린다.

## 등록 창

- 호스트가 `unim-settings --snippet-add` 를 띄우고 선택 글(UTF-8, 없으면 빈 입력)을 표준 입력으로 넘긴다. 명령줄 인자로 넘기지 않는다(프로세스 목록 노출).
- 선택 글이 있으면 약어 칸에 채우고 내용 칸에 포커스를 둔다. 없으면 두 칸 모두 입력한다. 내용 칸의 Enter 는 저장이다. 이미 있는 약어를 바꿀지 물을 때는 Ctrl+Enter 나 단추로만 답한다.
- Linux 에서 선택 글이 비면 PRIMARY 선택을 읽어 본다. CLIPBOARD 는 읽지 않는다(비밀번호 등 무관한 복사본이 화면에 나올 수 있다).

## 플랫폼 지원

| 환경 | 확장·되돌리기 | 등록 창 |
| --- | --- | --- |
| GTK3/4, Qt5/6, XIM, GNOME 확장 | 지원 (`AutoTypefixApply` 교체 채널. Qt 는 지울 수를 UTF-16 단위로 바꾼다) | 지원 |
| 순수 Wayland | 지원 (`AutoTypefixApplyBytes` 로 지울 바이트 수 전달) | 지원 |
| IBus 호환 | 클라이언트가 `IBUS_CAP_SURROUNDING_TEXT` 를 알린 컨텍스트만 지원 (`DeleteSurroundingText` + `CommitText`) | 같은 조건 |
| Windows TSF | 지원 (교체 전 문서 대조, 다르면 거부. 글을 숨기는 CUAS 문서는 기억한 꼬리로 교체) | 지원 |
| `unim-imm32`(배포하지 않음) | 제외 (엔진 기본값으로 꺼 둠, 단축키는 앱으로) | 제외 |

## 알려진 제약

- 되돌리기는 앱이 알려 준 커서 앞 글이 넣은 내용으로 끝날 때만 지운다. 선택이 있거나 커서 앞 글이 넣은 내용보다 짧으면 거부한다. 문서를 모르면 줄바꿈·탭, BMP 밖 글자, 결합 문자가 없는 내용만 되돌린다. 거부하면 키는 앱으로 간다(TSF 는 Backspace 한 번을 대신 보낸다).
- 엔진을 거치지 않고 앱으로 간 키(GTK4 의 조합 없는 BackSpace·Enter·Tab, GTK3/4 의 방향·Home·End·Delete)는 프런트가 `SurroundingHint(KEY)` 로 알리고 엔진이 꼬리에 반영한다. TSF 의 영문 보유분 Backspace 도 꼬리를 줄인다. 클릭은 알 수 없으므로, 키 직전 앱이 알려 준 커서 앞 글이 꼬리와 다르면 그 글로 꼬리를 맞추고 같아도 약어 앞 경계는 문서에서 다시 정한다. 선택이 보이면 꼬리를 버린다. 빈 글·커서 0 보고는 호스트가 surrounding 을 비운 것으로 보고 쓰지 않는다. GTK4 는 Shift 만 누른 BackSpace 를 되돌리기 판정을 위해 데몬에 보낸다.
- 등록·되돌리기 단축키는 GNOME 확장·GTK3/4 의 수정자 조합·기능키 우회에서 빠진다(ATF 토글 키와 같은 예외 목록).
- IBus 호환 경로는 교체 프레임에서 preedit 을 먼저 지운 뒤 `DeleteSurroundingText`·`CommitText` 를 보낸다. surrounding 능력은 컨텍스트 id 로 기억한다(FocusIn 에서 window id 가 바뀐다).
- 순수 Wayland 프런트는 교체 시그널을 키 응답 직후와 다음 키 전에 적용하고 키가 없어도 D-Bus 스레드가 이벤트 루프를 깨운다.
- Windows TSF 에서 영문 보유분 확정과 교체를 한 키에서 잇달아 하므로, 동기 편집 세션을 한 번만 허용하는 앱은 교체를 거부할 수 있다. 그때는 문서를 바꾸지 않고 이번 키 글자를 되살린다(글 유실 없음). 등록 창 실행과 거부된 되돌리기의 Backspace 재전송은 키 처리 락을 모두 푼 뒤에 한다.
- `unim-cli snippet add/edit/remove/import` 는 입력·확인을 기다린 뒤 `snippets.toml.lock` 을 잡고 파일을 다시 읽어 고친다. 그사이 설정 앱이나 등록 창이 더한 항목을 덮어쓰지 않고, 여러 `unim-cli` 를 동시에 돌려도 서로 덮어쓰지 않는다. 설정 앱과 등록 창은 이 잠금을 잡지 않는다.

- 데몬과 순수 Wayland 프런트는 함께 배포해야 한다. 옛 프런트는 `AutoTypefixApplyBytes` 를 구독하지 않아 트리거 글자만 버려지고 교체가 일어나지 않는다.
- XIM 은 커서가 튀면 데몬이 엔진을 다시 만든다(Reset). 확장 직후 이 일이 생기면 되돌리기 상태가 사라지고 Shift+Backspace 는 앱으로 간다.
- 가상 백스페이스로 지우는 경로(GNOME 확장, XIM, GTK 폴백, Konsole)는 코드포인트마다 한 번 지운다. 결합 문자열(ZWJ 이모지, 국기)이 낀 되돌리기는 어긋날 수 있다.
- `exclude_apps` 는 XIM(`xim-win-…`)·순수 Wayland(`unim-wayland`) 에서 앱 이름을 알 수 없어 맞지 않는다.
- Windows TSF 는 상용구가 하나라도 등록돼 있으면 영문 모드 글자 키를 IME 가 소비한다(ATF 순방향을 꺼도). 비BMP 글자가 든 교체와 3000자 넘는 교체는 거부한다.
- Windows TSF 는 지우기 전에 커서 앞 문서를 읽어 지울 글과 대조한다. 다르면 확장하지 않고 친 글을 그대로 둔다.
- 확정된 글을 숨기는 CUAS 문서(카카오톡·한컴·텔레그램 등 IMM32 앱)는 대조할 수 없어 엔진이 기억한 꼬리를 믿고 합성 Backspace 와 글자 입력으로 바꾼다. 꼬리가 문서와 어긋나지 않게 다음을 지킨다.
  - `caret_guard.rs` 가 키마다 직전 키 뒤에 포인터가 움직였는지(2픽셀 초과), 버튼이 눌렸는지, 포커스 창이 바뀌었는지 보고 꼬리를 버린다. 백신 오탐을 피하려고 메시지 훅은 쓰지 않는다. 앱이 처리한 키는 `OnTestKeyDown` 이, 앱이 끝낸 조합은 `OnCompositionTerminated` 가 꼬리를 버린다.
  - 트리거 글자 사이가 250ms(`TRIGGER_GAP_MS`)를 넘으면 확장하지 않는다. 되돌리기에는 적용하지 않는다. 키를 누른 시각(`GetMessageTime`)으로 잰다. 앱이 멈췄다 밀린 키를 몰아 처리해도 실제 간격이 나온다. 터미널(Windows Terminal·conhost)에서만 처리한 시각(`GetTickCount`)으로 잰다. 메시지 시각으로 재면 약어와 트리거 사이를 쉬었을 때 거부됐다.
  - 탭 등 제어 문자가 있거나 500자(`MAX_HIDDEN_CHARS`)를 넘으면 바꾸지 않는다. 등록 규칙이 이미 줄바꿈과 256자 이상을 막으므로 실제로 걸리는 것은 탭 등 나머지 제어 문자다.
  - 이동을 알아챈 시각보다 먼저 누른 키(앱이 멈춘 사이 큐에 쌓인 키)는 클릭 앞뒤를 가릴 수 없어 꼬리에 넣지 않는다(`pressed_before`).
  - 남는 위험: 앱이 키나 누름 없이 스스로 캐럿을 옮기는 경우, 트리거 직후 이미 큐에 들어간 다음 글자가 합성 입력보다 먼저 처리되는 경우(자동 오타 교정과 같다), 비밀번호 칸임을 알리지 않는 앱.
  - 표준 `Edit`·`WindowsForms10.*` 창은 제외한다(`is_excluded_legacy_class`).
- Windows 메모장처럼 합성 입력의 글자 키를 TSF 로 되돌려 보내지 않는 앱에서도, 합성 Backspace 가 모두 돌아온 뒤의 Backspace 는 사용자 키로 처리한다(확장 직후 Shift+Backspace 되돌리기).
- Windows 11 메모장은 Ctrl+Alt+S 를 자기 단축키(모두 저장)로 TSF 보다 먼저 처리한다. 메모장은 `OnTestKeyDown` 을 부르지 않고 이 조합은 `OnKeyDown` 에도 오지 않아 IME 가 가로챌 수 없다. 그래서 등록 단축키 기본값을 Ctrl+Shift+F8 로 정했다(Ctrl+Alt 는 Windows 에서 AltGr 과도 겹친다). 다른 앱 단축키와 겹치면 `snippet.register_keys` 를 바꾼다.
- Windows 에서 경계를 모르는 상태(포커스 이동·Reset 뒤 글을 알려 주지 않는 칸)면 공백·Enter 를 치기 전까지 첫 낱말을 확장하지 않는다.
- Linux 에서 글을 알려 주지 않는 앱은 커서를 낱말 가운데로 옮긴 뒤 친 약어도 확장한다. 지우는 글은 엔진이 본 꼬리(방금 친 약어)뿐이라 앞 글은 지우지 않는다. 글을 알려 주는 앱은 첫 확정 뒤 보고가 오므로 트리거를 칠 때 걸러진다.
