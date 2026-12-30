# 기존 기능 지도 — 설계 전에 먼저 본다

새 기능·자판·입력 규칙을 설계하기 전에 이 문서에서 겹치는 기존 기능을 찾는다. 이미 있는 것을 다시 만들거나 이미 있는 것과 부딪히는 설계를 막기 위한 목록이다. 경로는 저장소 루트 기준이며, 각 경로를 열어 실제 동작을 확인한 뒤 설계한다. 기능이 생기거나 바뀌면 같은 작업에서 이 문서를 고친다. 「핵심 불변식」·「설계 산출물에 적을 것」을 고치면 루트 `AGENTS.md` 의 같은 절도 함께 고친다(agy 등은 import 를 펼치지 않아 그쪽에 본문을 둔다).

## 핵심 불변식

- **AutoTypeFix 는 기본으로 켜져 있다**(순방향·역방향 모두). 새 키 해석·자판 규칙은 ATF 가 같은 키 입력을 오타로 보고 고쳐 쓸 수 있음을 전제로 설계한다.
- **기본 설정에서 확정은 음절 단위다.** `commit_unit` 기본 `Smart` 는 `word_mode_apps` 에 든 앱만 단어 모드로 켜는데, 기본 목록이 Linux 는 비어 있고 Windows 는 `winword.exe` 하나다. 단어 단위 preedit 누적을 전제로 한 설계는 대부분의 환경에서 동작하지 않는다(아래 「단어 모드 제약」).
- **비밀번호·PIN 칸에서는 fail-closed 다.** `ContentPurpose` Password/Pin 이면 영문 강제·토글 차단, surrounding·최근 확정 버퍼·ATF·한자·음성을 막는다. 로그에 사용자 평문을 남기지 않는다(길이·수치·이유 코드만).
- **C ABI `InputResult` 는 5바이트로 고정이다**(`unim-capi/src/lib.rs` 컴파일 단계 assert). 엔진에서 호스트로 새 이벤트를 보내려면 필드를 늘리지 말고 `take_atf_toggle`·`take_hanja_replacement`·`take_popup_action` 같은 별도 꺼내기 메서드을 쓴다.
- **팝업 렌더러는 셋이다.** Linux `unim-popup-service`(GTK4), GNOME Wayland 의 확장 St 위젯(`unim-gnome-extension/popup_view.js`), Windows `unim-popup-win`. 키 처리·배치 규칙은 코어 `src/popup/` 과 `docs/dev/specs/POPUP_SPEC.md`(규칙 변경은 기현님 승인 필요)가 정한다.

## 설계 산출물에 적을 것

설계 문서·계획에 다음을 한 줄씩 적는다.

1. 음절 단위 확정 환경(기본값)에서 어떻게 동작하는가.
2. AutoTypeFix(기본 켜짐)와 어떻게 상호작용하는가.
3. 비밀번호 칸에서 어떻게 되는가.
4. 영향받는 플랫폼·프런트(FEATURES.md 「프런트엔드」 표)와 각각의 지원 여부.
5. FEATURES.md 「설계 주제별로 먼저 볼 곳」 표에서 재사용하는 기존 기능과, 새로 만드는 이유.

## 설계 주제별로 먼저 볼 곳

| 설계하려는 것 | 이미 있는 기능 | 기본값·제약 | 볼 곳 |
| --- | --- | --- | --- |
| 한글 조합, 겹자모, 백스페이스 | 두벌식·세벌식 조합기. 백스페이스는 입력 순서 역순으로 자모를 하나씩 지운다(모아치기 inject 상태만 종→중→초) | 옛한글은 자판에서 명시 거부 | `src/hangul/composer.rs`, `src/hangul/composer_with_2bul.rs`, `src/hangul/composer_with_3bul.rs`, `src/hangul/input_context.rs` |
| 자판 추가·변형 (Shift 없는 자판 포함) | JSON 자판 프로필 v1~v5(숫자패드 자판은 v6, 아래 「숫자패드로 한글 입력」 줄): `inherits`·`combinations`·`rule_sets`·`key_meta`(글쇠 이름은 QWERTY 자리, `context_alt` = preedit 상태별 키 출력, `vowel_combine_head`, 갈마들이 `galma` = 한 글쇠가 조합 차례에 따라 모음 또는 받침(v5, 세벌식 전용·모아치기 배타))·모아치기 capability·모음 끌어오기 capability(v4 `supports_vowel_pull`, 두벌식 전용·모아치기 배타). `schema_version` 은 파싱 전에 1~5 범위를 검사하고, v4·v5 검증은 상속을 푼 뒤 한다. 내장 한글 자판에 `ko_2bul_noshift`(2bulstd 상속 + 쌍초성·ㅖㅒ 규칙)·`ko_3bul_noshift`·안마태·갈마들이 셋(`ko_3bul_p3`·`ko_3bul_p2`·`ko_3bul_sin3_p2`, 제작자 팥알의 허락을 받음, `NOTICE`), 공개된 배열표에서 옮긴 세벌식 16종(그중 9종이 갈마들이. 3-87·3-89·3-95·3-2011·3-2015·신세벌식 1995 등, 만든 이·출처는 자판 파일과 `NOTICE`), 영문 자판 5종(QWERTY·Dvorak·Colemak·Colemak-DH·Workman). 사용자 자판은 `~/.config/unim/layouts/` 이고 설정 앱 「자판」의 「파일에서 자판 추가」나 키맵 스튜디오로 넣는다(검사는 `unim-keymap-common/src/import.rs` 공용). 설정 앱의 한글 자판 목록은 구조로 분류하며(`src/keystroke/category.rs`, 자판 파일에 분류 칸을 두지 않는다) 「편집」이 `unim-keymap-studio --edit 이름` 을 띄운다. 영문 자판은 모두 `src/keystroke/english.rs` 로 읽는다(상속을 풀고, 빈 글쇠는 QWERTY 로 채우고, 없는 이름은 QWERTY). 두 글쇠가 같은 글자를 내는 영문 자판이면 한글 맵은 QWERTY 자리로 만들고(`korean_key_char`), 그 글자가 섞인 낱말은 자동 오타 교정이 건드리지 않는다(`has_ambiguous_key`). 모음 끌어오기는 `받침 X + X + 모음 + 같은 모음` 을 쌍첫소리로 고쳐 쓰는 키열 재작성이며(Shift 로 친 겹자음 제외, 세 번째 같은 모음은 늘여쓰기로 보고 되돌림 = `korean.vowel_pull.stretch_cancel`, 기본 켜짐), 비밀번호 칸에서는 멈춘다. 홀로 쌍자음 풀어쓰기는 끌어오기와 별개이고 세벌식에도 쓴다: 활성 조합에 `X+X=쌍초성` 이 있는 자판에서, 같은 자음을 연타해 만든 쌍초성 하나만 조합 중일 때(모음·받침 없음, 낱말 경계 뒤 다른 글자 없음) Space 를 치면 낱자음 둘로 확정한다. 자판 명세 필드 `unpack_lone_double_on_space`(v4, 기본 꺼짐)와 사용자 설정 `engine.korean.unpack_lone_double`(`layout`·`on`·`off`, 기본 `layout`)이 정하며, 옛 키 `vowel_pull.unpack_lone_on_space` 는 읽기만 해서 `true` 를 `on` 으로 옮긴다. Space 경로만 해당하고 포커스 이탈·Enter 는 쌍자음 그대로 확정한다 | 영문 자판은 TypeFix·팝업 키 라벨과 연동된다. 끌어오기는 단어 모드에서는 preedit 안에서 끝나고, 음절 모드(기본)에서는 이미 확정된 앞 음절을 교체 통로로 고친다(`take_pull_retract`). 교체는 Linux 데몬 프런트(IBus 호환 제외)가 `AutoTypefixApply` 로, TSF 가 `replace_surrounding` 으로 한다. TSF 의 CUAS(터미널 제외)·오버레이 폴백 앱과 IMM32 는 교체하지 않으므로 음절 모드에서 끌지 않는다. 터미널은 문서를 대조하지 못하므로 캐럿이 옮겨졌을 수 있으면 키열을 버린다 | `src/keystroke/profile/`(`schema.rs`, `builtin.rs`), `src/keystroke/keymap/*.json`, `src/hangul/input_context/vowel_pull.rs`(끌어오기·`unpack_lone_double`), `src/hangul/input_context/galma.rs`(갈마들이), `unim-settings/src/layout_import.rs`, `unim-settings/src/layout_list.rs`, `docs/dev/architecture/LAYOUT_PROFILE_V3.md`, `docs/dev/architecture/LAYOUT_PROFILE_V4.md`, `docs/dev/architecture/LAYOUT_PROFILE_V5.md` |
| 숫자패드로 한글 입력(천지인·나랏글·스카이), 거듭 누르기 | 키패드 자판: 본 자판과 별개인 자판 명세 v6(`type: "keypad"`, `cycle`·`stroke`·`op`·`symbols`·`action`)과 조합기(누른 토막을 매번 음절로 다시 나눔). 설정 `engine.korean.keypad_layout`(빈 글 = 끔)·`keypad_arrangement`·`keypad_repeat_timeout_ms`. 숫자패드 `+` 확정·공백, `-` 지우기, `/` 한/영 | **기본 꺼짐**, NumLock 이 켜져 있을 때만. 바뀔 수 있는 앞 음절까지 두 음절을 조합하며, TSF 의 CUAS 앱에서는 받침이 되는 자모를 먼저 낸다(`set_keypad_hold`). ATF 대상이 아니고 비밀번호 칸에서는 숫자가 그대로 들어간다. 조합 중이 아닌 `-` 는 교체 신호 `(1, "", "")` = Backspace 글쇠. `unim-imm32` 와 키맵 스튜디오 편집은 지원하지 않는다. 치는 동안 배열을 비치는 창으로 보여 주는 숫자패드 팝업(`engine.korean.keypad_popup`, 기본 켜짐)은 「화면 키보드·글쇠 주입」 줄을 본다 | `src/keystroke/profile/keypad.rs`, `src/hangul/keypad.rs`, `src/hangul/input_context/pad.rs`, `src/input_engine/keypad.rs`, `unim-settings/src/keypad_page.rs`, `docs/dev/architecture/LAYOUT_PROFILE_V6.md` |
| 동시치기·연타 해석 | 안마태 모아치기 chord 윈도우 | 자판이 모아치기를 지원하고 `chord_window_ms > 0` 일 때만 켜진다 | `src/input_engine/chord_buffer.rs`, `src/input_engine/chord_compose.rs`, `src/input_engine/press_key.rs` |
| 영문으로 친 한글·한글로 친 영문 | AutoTypeFix 순방향(영문→한글)·역방향(한글→영문). 영어 사전, 사용자 사전(whitelist), 롤백을 보고 배우는 blacklist, 교정 직후 Ctrl+Z 되돌리기, 켜고 끄는 단축키. 교정 뒤 마지막 음절은 `replay_keys` 로 엔진에 다시 넣어 preedit 를 되살린다 | **기본 켜짐**. 기본 `kor_syllable_threshold=2`, `eng_word_min_length=5`. `ibus-*` 컨텍스트는 적용 신호를 소비하지 못한다. Windows 터미널류(`OnTestKeyDown` 미발화)는 교정이 보낸 Backspace 보다 먼저 온 사용자 키를 그 뒤로 다시 보낸다(`unim-tsf/src/synth_input.rs` `requeue_user_key`) | `src/auto_typefix/`, `src/typefix_userdict.rs`, `src/typefix_blacklist.rs`, `unim-dbus/src/engine_worker/atf_undo.rs`(`UndoState`), `unim-tsf/src/auto_typefix.rs` |
| 이미 친 글 한/영 바꾸기 (수동) | TypeFix 변환(`eng_to_kor`/`kor_to_eng`), `typefix_convert`, CLI 변환 | `typefix_convert` 는 선택 영역이 있을 때만 동작 | `src/typefix.rs`, `src/input_engine/surrounding.rs`, `unim-cli/` |
| 확정된 글 고쳐 쓰기 | 커서 앞 삭제 후 재확정(ATF 적용), 커서 앞뒤 교체 `ReplaceSurroundingText`(교체 검증 포함), Windows 합성 입력 배치 치환·재변환 | 경로마다 지원 프런트가 다르다. 모음 끌어오기(음절 모드)도 `AutoTypefixApply`·TSF `replace_surrounding` 을 쓴다. Windows Chrome 계열에서는 확정 교체와 새 조합 시작을 한 edit session 에 합치면 앞 확정문이 사라진다(펌프 분할 불변식) | `unim-dbus/src/service/input_context.rs`, `unim-dbus/src/replace_verify.rs`, `unim-tsf/src/synth_input.rs`, `unim-tsf/src/reconvert.rs`, `unim-tsf/src/composition.rs`, `docs/dev/windows/INVARIANT-chrome-pump-split.md` |
| 특정 키 뒤 영문 자동 전환 | auto_english. 트리거 키 표기 `key:`/`char:` | **기본 꺼짐**. `key:Ctrl+…` 조합 트리거는 IMM32 에서 발동하지 않는다 | `src/config/auto_english.rs`(`AutoEnglishConfig`), `src/input_engine/press_key.rs`, `src/input_engine/engine.rs` |
| 단어 단위 조합·확정 | `commit_unit` Syllable/Word/Smart, `word_mode_apps` | 기본은 사실상 음절 단위(아래 「단어 모드 제약」) | `src/config/mode.rs`(`CommitUnit`), `src/hangul/input_context.rs`(`set_accumulate_word`), `unim-dbus/src/engine_worker/word_gate.rs`(`word_gate_verdict`) |
| 커서 앞뒤 글 읽기 | surrounding text 보고·낡음 추적, 커서 주변 단어 찾기, `ContentPurpose` | 비밀번호 칸에서는 쓰지 않는다 | `src/input_engine/surrounding.rs`, `src/input_engine/surrounding_word.rs` |
| 한자 변환 | 음절 한자, 한자 단어 변환(대상① 최근 확정 버퍼+현재 preedit 의 최장 사전 접미, 대상② 앱 선택 영역, 대상③ 커서 주변 단어), 한자 사용자 사전·즐겨찾기, 출력 형식 | 대상②·③은 조합이 없을 때만 시도하고, 못 찾으면 이모지 팝업으로 넘어간다 | `src/hanja/`, `src/input_engine/hanja_word.rs`, `src/input_engine/hanja_lookup.rs`, `docs/dev/specs/HANJA_WORD_SPEC.md`, `docs/dev/specs/HANJA_USERDICT_SPEC.md` |
| 약어 뒤 트리거로 정해 둔 글 넣기 (상용구) | 상용구: 약어+`..` 확장, Shift+Backspace 되돌리기, Ctrl+Shift+F8 등록 창, 설정 탭·`unim-cli snippet`. Windows TSF 는 확정된 글을 숨기는 CUAS 문서(카카오톡 등 IMM32 앱)에서 엔진이 기억한 꼬리를 믿고 바꾼다(트리거 간격 250ms·마우스 감시 `caret_guard.rs`·한 줄 500자까지). 표준 `Edit`·WinForms 칸에서는 확장하지 않는다. Linux 는 커서 앞 글을 알려 주지 않는 앱(터미널 등)에서 모르는 앞을 낱말 경계로 보고 확장한다(`set_snippet_trust_silent_app`). 교체는 ATF 와 같은 교체 채널(Wayland 는 바이트 수, IBus 는 DeleteSurroundingText) | 기본 켜짐(등록 항목이 있어야 동작). ATF 보다 우선. 비밀번호 칸과 `unim-imm32`(배포하지 않음)에서는 꺼진다. 저장은 `snippets.toml` | `src/snippet.rs`, `src/input_engine/snippet_track.rs`, `unim-dbus/src/engine_worker/snippet_host.rs`, `unim-tsf/src/snippet_gate.rs`, `unim-settings/src/snippet_ui.rs`, `unim-cli/src/snippet_cmd.rs`, `docs/dev/architecture/snippet.md` |
| 특수문자·이모지 | 초성+한자키 특수문자, 이모지 팝업(최근 사용) | | `src/special_chars/`, `src/emoji/` |
| 후보 팝업 UI | 렌더러 셋(「핵심 불변식」), 키 처리·배치는 코어 | 명세 변경은 승인 필요 | `src/popup/`, `unim-popup-service/`, `unim-gnome-extension/popup_view.js`, `unim-popup-win/`, `docs/dev/specs/POPUP_SPEC.md` |
| 한/영 상태·앱별 동작 | `mode_sharing` Global(기본)/PerApp, 앱별 기본 모드 `app_rules`, 전환 알림·알림음 | Windows Global 은 공유 메모리로 프로세스 간 공유 | `src/config.rs`, `src/mode_share.rs`, `unim-windows-common/src/mode_share.rs`, `src/notify.rs`, `docs/dev/specs/NOTIFY_SPEC.md` |
| 단축키·전환키 | 전환키(`parse_switch_key`), ATF·음성 조합 단축키(`parse_atf_hotkey`), auto_english 트리거(`is_valid_auto_english_key`)는 문법이 서로 다르다 | 프런트가 특정 키(`RightAlt` 등)를 하드코딩으로 건너뛰지 않는다. 키 판정은 설정을 따른다 | `src/input_engine/press_key.rs`, `docs/dev/linux/toggle-key-frontend-config-bypass.md` |
| 접근성 | `ignore_key_repeat`(자동 반복 억제), `toggle_announce_beep`(전환 알림음 구분). Windows 화면 읽기 프로그램 알림(`NotifyWinEvent`)은 이 설정과 무관하게 항상 보낸다, 고정 키 잔류 마스킹(`sticky_toggle_mask`) | | `src/config.rs`, `unim-dbus/src/beep.rs`, `unim-tsf/src/lang_bar.rs`, `src/input_engine/press_key.rs` |
| 음성 입력 | `unim-voice`(상주 서비스)가 `unim-asr`(엔진 등록 목록·카탈로그·VAD·리샘플·후처리·모델 받기·언어 판별·unix 마이크(녹음 프로그램 넘김), UNIM 설정 비의존. 다른 앱용 확장은 `docs/dev/architecture/voice-engines.md`) 위에 선다. 엔진 trait 뒤에 transcribe.cpp·sherpa-onnx(cargo feature). 구간 처리는 소리 게이트 → 인식 → 정리 → 지어낸 문장 거르기 → 못 알아들음 판정. 받아쓴 글 삽입 규칙은 코어 공통. 모델별 옵션 `engine.voice.model_options`(문장부호 후처리·받아쓰기 언어·숫자 변환 ITN, 키는 `voice_models::options_key`)을 켤 때마다 읽으며 보일 옵션은 카탈로그 `OptionCaps` 가 정한다(`docs/dev/architecture/voice-model-options.md`). 음성 키워드 `engine.voice.keywords`(모든 모델이 함께 쓰는 낱말 목록, 규칙은 `unim-asr/src/keywords.rs`)는 받는 모델(Qwen3·Whisper·TinyASR, Cohere 는 못 받음)에만 넘기고 모델별 `keywords` 옵션으로 끈다. 상용구·한자 사용자 사전·ATF 사전과는 별개다. 카탈로그 모델이 없는 엔진(지금 sherpa-onnx)은 설정 앱·CLI·D-Bus 에서 고르지 않고 설정에 있으면 auto 로 읽는다(`catalog::selectable_engines`) | Linux 는 D-Bus(`serve_dbus.rs`, 막대는 popup-service·GNOME `voice_bar.js`), Windows 는 본 MSI 에 늘 들어 있고 인식 모델이 하나라도 있을 때만 허브가 프로세스·막대·단축키를 켠다(`unim-popup-win/src/voice_proc.rs`). 통로는 파이프(`serve_pipe.rs`, `unim-popup-win/src/voice_hub.rs`, `unim-tsf/src/voice_commit.rs`) | `unim-asr/src/engine.rs`, `unim-asr/src/pipeline.rs`, `unim-asr/src/catalog.rs`, `unim-voice/src/serve.rs`, `src/voice_models.rs`(UNIM 모델 폴더 규칙), `src/voice_text.rs`, `docs/dev/architecture/voice-input-plan.md` |
| 자판 편집 도구 | 키맵 스튜디오(Linux·Windows). 「시범 입력」 탭은 저장하지 않은 자판을 메모리에만 얹어(`ProfileRegistry::insert_profile`, `InputEngine::with_registry`) 엔진으로 친다 | 시범 입력에는 데몬이 하는 일(ATF·한자·상용구)이 없고, 규칙 세트는 설정이 아니라 자판에 적힌 대로다 | `unim-keymap-studio/`(`src/try_typing.rs`), `unim-keymap-common/` |
| 타자 연습 | 활성 자판을 따르는 연습 앱 | | `unim-typing-practice/` |
| 화면 키보드·글쇠 주입 | `unim-osk`: 글자가 아니라 evdev 글쇠를 쓰던 앱에 보낸다. 자판은 `unim-keymap-common` 의 `board`(글쇠 자리)·`active_layout`(활성 자판)·`fonts` 를 스튜디오·타자 연습과 함께 읽지만, 글쇠 모양은 화면 키보드만의 것이다(`legend.rs` 가 글자를 고르고 `ui/osk.slint` 가 그린다. `KeyFace` 는 쓰지 않는다). 머무르기·스캔·거르기·조합키 걸기는 화면과 무관한 상태 기계(`src/core/`). NumLock 은 보내는 길마다 확인해 켠다(`inject` `KeySink::num_lock`). 숫자패드 팝업(`unim-osk --pad`)은 한글 상태·키패드 자판·NumLock 켜짐·입력 칸이 모두 맞을 때만 뜨는 별도 프로세스로, 데몬(`unim-daemon` `PadPopup`)·GNOME 확장·Windows 허브(`unim-popup-win/src/pad_proc.rs`)가 띄우고 설정에서 끄면 스스로 끝난다. 「−」나 NumLock 두 번(`core/num_lock.rs`, 켜짐 상태만 들여다봄)으로 접는다. 두 창은 실제로 누른 글쇠를 제자리에 비춘다(`core/real_keys.rs`, 설정 `real_keys` 기본 켜짐). 스스로 엿듣지 않고 입력기가 받은 글쇠의 번호만 받으며, 비밀번호 칸의 것은 보내는 쪽이 뺀다: 데몬 `WatchKeys`→`KeyPressed`(창의 버스 이름을 쥔 진짜 `unim-osk` 에만, 10초 임대, `unim-dbus/src/key_echo.rs`), GNOME 확장 파이프(`realKey`), TSF 창 메시지(우리보다 권한이 낮은 창에는 안 보냄, `unim-windows-common/src/key_echo.rs`). 투명도는 화면 키보드 설정 `opacity_pct` 와 엔진 설정 `korean.keypad_popup_opacity`(50~100). 켜고 끄는 단축키는 `engine.screen_keyboard_keys`(기본 없음): Linux 는 엔진이 판정하고 데몬이 `unim-osk --toggle` 을 띄우며, Windows 는 허브의 `RegisterHotKey`(`unim-popup-win/src/osk_hotkey.rs`)다. 보내는 길은 X11 XTEST, KDE `fake_input`(꾸러미 `.desktop` 의 `X-KDE-Wayland-Interfaces` 필요, NumLock 은 `keystate`), wlroots `virtual-keyboard-v1`, GNOME 확장 파이프, Windows `SendInput` | 창은 포커스를 받지 않는다. GNOME Wayland 는 확장이 프로세스를 띄운다. 비밀번호 칸 여부는 모른다. 저절로 열기는 Linux 의 `InputTargetChanged` 만 쓴다. Windows 에서 마우스로 누르면 `caret_guard` 가 캐럿 이동으로 보아 확정된 글을 숨기는 앱의 상용구와 터미널 자동 교정이 걸리지 않을 수 있다 | `unim-osk/src/pad.rs`(숫자패드 팝업), `unim-osk/src/legend.rs`, `unim-osk/src/core/`, `unim-osk/src/inject/`, `unim-osk/src/window/`, `unim-osk/src/session/`, `unim-gnome-extension/screen_keyboard.js` |
| GUI 색·크기·모서리 값 | 설정·키맵 스튜디오·타자 연습·화면 키보드가 함께 쓰는 Slint 전역 `Theme`(다크·라이트, 편집 대상 분류 색 cat-cho/jung/jong/en/sym) | 값의 출처는 디자인 토큰 문서. 앱 고유 값만 앱 안에 둔다 | `unim-gui-common/ui/theme.slint`, `docs/branding/design-tokens.md` |
| 프로그램 정보 화면 | 설정(사이드바 [정보])·키맵 스튜디오·타자 연습(메뉴 「프로그램 정보」)·화면 키보드(설정 화면 「프로그램 정보」)가 함께 쓰는 `AboutContent`(앱 이름·버전·Slint 표시) | Slint 표시(`AboutSlint`)는 무료 라이선스 조건이라 지우지 않는다. Slint 를 쓰는 새 앱에도 넣는다 | `unim-gui-common/ui/about.slint`, `deny.toml` |
| 설정 항목 추가 | 엔진 설정, 설정 GUI(Slint), CLI `config` | 세 곳을 함께 바꾼다. 그 밖에 DBus `get_config`/`set_config`(`unim-dbus/src/service/input_method.rs`, 키별 읽고 쓰기는 `unim-dbus/src/config_kv.rs`), 엔진 재구성 감지(`unim-dbus/src/engine_worker/rebuild.rs` `korean_context_fingerprint`), TSF 핫리로드(`unim-tsf/src/text_service/service_state.rs` `maybe_reload_config`), Windows 폴백 설정창(`unim-tsf/src/settings_dialog.rs`, 주 설정창은 `unim-settings`), 번역(`unim-cli/locales/`, `unim-gui-common/locales/`), GNOME 전용 키(`unim-gnome-extension/prefs.js`, `schemas/`)를 확인한다 | `src/config.rs`(영역별 구조체는 `src/config/`), `unim-settings/`(`src/*_page.rs`, `ui/settings.slint`. `@tr` 문자열을 둘 수 있는 slint 파일은 `tr_context.rs` 의 `TR_SOURCES` 넷뿐이다), `unim-cli/`(`src/args.rs` `ConfigKey`, `src/config_set.rs`) |
| 트레이·패널·언어바 메뉴, 자판·음성 모델 빠른 선택 | 한글 자판·영문 자판·음성 모델 목록과 고르기는 코어 `quick_menu` 가 정하고 세 메뉴가 함께 쓴다. Linux 트레이(`unim-indicator`)는 코어를 바로 부르고, GNOME 확장은 데몬 `GetQuickMenu`(JSON)로 받으며, 둘 다 `SetConfig` 로 저장한다. Windows 언어바는 TSF 가 `config.json` 에 바로 쓴다 | 받아 둔 음성 모델이 없으면 음성 항목을 숨긴다. 음성 모델은 음성 입력을 다음에 켤 때 적용된다. Windows 스토어 앱(AppContainer) 안에서는 설정을 쓰지 못해 알림창을 띄운다 | `src/quick_menu.rs`, `unim-gui-common/src/tray.rs`, `unim-gnome-extension/quick_select.js`, `unim-tsf/src/quick_select.rs`, `unim-tsf/src/lang_bar.rs` |

## 프런트엔드

| 환경 | 경로 |
| --- | --- |
| GTK3/GTK4 IM 모듈 | `unim-frontends/gtk3/`, `unim-frontends/gtk4/`, `unim-frontends/gtk-common/` |
| Qt5/Qt6 플러그인 | `unim-frontends/qt5/`, `unim-frontends/qt6/`, `unim-frontends/qt-common/` |
| XIM | `unim-frontends/xim/`, 프로토콜 포크 `third_party/xim` |
| 순수 Wayland (input-method v1/v2) | `unim-frontends/wayland/` |
| GNOME Shell 확장 (키 가로채기·팝업·인디케이터) | `unim-gnome-extension/` |
| IBus 호환(포털·Flatpak 앱) | `unim-dbus/src/ibus_compat/` |
| Windows TSF | `unim-tsf/`, `unim-windows-common/` |
| Windows IMM32 (제한 지원: 후보 팝업 stub, 한자 단어 교체·음성·auto_english 조합 트리거 없음) | `unim-imm32/` |
| Windows 앱 호환 계층 | 앱 등급 캐시 `unim-tsf/src/app_tiers.rs`, 앱 밖 preedit 오버레이 `unim-tsf/src/preedit_window.rs`, AppContainer 경로 `unim-tsf/src/sandbox_paths.rs` |
| C FFI, 트레이 | `unim-capi/`, `unim-indicator/` |

데몬의 오케스트레이션(ATF 적용·되돌리기, 단어 게이트, 팝업 분배, 비밀번호 차단)은 `unim-dbus/src/engine_worker.rs` 와 `unim-dbus/src/engine_worker/` 하위 모듈(`key_path.rs` 키 처리, `typefix.rs` ATF 적용, `atf_undo.rs` 되돌리기, `word_gate.rs` 단어 게이트, `popup_requests.rs` 팝업)에 있다. D-Bus 메서드는 `unim-dbus/src/service/`(`input_method.rs` 전역, `input_context.rs` 컨텍스트별)에 있다. Windows 는 같은 일을 `unim-tsf/` 가 프로세스 안에서 한다. 프런트 하나만 고치는 설계라도 다른 프런트에 같은 기능이 있는지 먼저 확인한다.

## 단어 모드 제약

- 기본 `Smart` 는 `word_mode_apps` 정확 일치 앱만 단어 모드로 켠다. 기본 목록은 Linux 가 빈 목록(옛 설정의 `winword.exe` 도 Linux 에서는 비운다), Windows 가 `winword.exe` 하나다. Linux 는 대소문자를 무시하고 TSF 는 구분한다.
- Linux 데몬은 XIM, 순수 Wayland 프런트, IBus 호환 경로를 단어 모드에서 뺀다. 터미널·멀티플렉서(`TERMINAL_DENY`)도 뺀다.
- Linux 데몬은 모아치기가 켜져 있으면 단어 모드를 음절로 강등한다. 코어와 TSF 에는 이 강등이 없다.
- Windows 는 TSF 협조 앱만 해당된다. CUAS 앱(wezterm 같은 콘솔, 텔레그램 등)에서는 문서 안 다음절 조합이 되지 않는다.

확정된 글을 고쳐야 하는 설계는 「확정된 글 고쳐 쓰기」 줄의 기존 경로를 쓴다.

## 실험·미배선

- `smart_backspace`(확정된 한글을 자모 단위로 지우기): 코어·데몬·DBus 클라이언트까지 배선돼 있으나 프런트 호출자가 없다. 기존 기능으로 가정하지 않는다.
- `EnglishConfig::preferred_direct`: 소비처 없는 예약 필드다.
