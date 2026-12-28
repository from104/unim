//! 한자 단어 입력(`HANJA_WORD_SPEC`) 엔진 테스트.
//!
//! U8 단계 스모크(불변식 1개)에 이어, U10 이 §6.1 케이스 표 전량을 채운다. config
//! serde 왕복(필드 없는 YAML → `Hanja`, `HanjaHangul` 이 Compat 경유로 살아남는지)은
//! U1 에서 이미 `src/config.rs` 에 추가돼 있으므로 여기서 중복하지 않는다.
//!
//! 두벌식 키열 "대한민국" = `E O G K S A L S R N R` (대=E,O / 한=G,K,S / 민=A,L,S / 국=R,N,R).
//! 검증된 부분 매핑: R=ㄱ, K=ㅏ, N=ㅜ, S=ㄴ (기존 `tests_scenarios.rs`·이 파일 스모크 테스트로
//! 교차 확인됨).

use super::test_helpers::create_test_engine;
use super::{HanjaSource, InputEngine, InputResult, PopupAction, RECENT_SYLLABLE_CAP};
use crate::config::{Config, ContentPurpose, HanjaOutputFormat, InputCategory};
use crate::hangul::composer::JamoMeta;
use crate::hangul::jamo::{Cho, JamoEnum};
use crate::keycode::{KeyCode, ModifierState};

fn type_keys(engine: &mut InputEngine, config: &Config, keys: &[KeyCode]) {
    for &k in keys {
        engine.press_key(k, ModifierState::default(), config);
    }
}

const DAEHANMINGUK: [KeyCode; 11] = [
    KeyCode::E,
    KeyCode::O,
    KeyCode::G,
    KeyCode::K,
    KeyCode::S,
    KeyCode::A,
    KeyCode::L,
    KeyCode::S,
    KeyCode::R,
    KeyCode::N,
    KeyCode::R,
];

// 대상① — 음절 확정 모드

/// "대한민"(커밋)+"국"(preedit) + 호스트 플래그 true 상태를 만든다. 정합성 검증
/// 케이스들이 이 위에 `set_surrounding_text`/`set_surrounding_includes_preedit` 만
/// 얹어 F9 를 누른다.
fn setup_recent_word_pending(config: &Config) -> InputEngine {
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_hanja_word_replace_capable(true);
    type_keys(&mut e, config, &DAEHANMINGUK);
    assert_eq!(e.commit_str(), "대한민");
    assert_eq!(e.preedit_str(), "국");
    e
}

/// 대상①-미완성 자모 폴백: 초성만 있으면(완성 음절 아님) 종전 규칙(마지막 글자) — 한자
/// 후보가 없으면 초성 특수문자로 전환된다(§2.2.2 1). 호스트 플래그 true + 버퍼에 완성
/// 음절이 쌓여 있어도("대한민") 단어 기능(RecentWord) 대상이 되지 않는다는 불변식을
/// 명시적으로 검증한다.
#[test]
fn incomplete_jamo_falls_back_to_legacy_single_char_target() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_hanja_word_replace_capable(true);
    for c in "대한민".chars() {
        e.recent_push_char(c);
    }
    e.press_key(KeyCode::R, ModifierState::default(), &config); // "ㄱ" 초성만
    assert_eq!(e.preedit_str(), "ㄱ");

    let r = e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_ne!(e.hanja_source(), HanjaSource::RecentWord, "미완성 자모는 단어 기능 대상이 아니다");
    assert_eq!(e.hanja_committed_chars(), 0);
    // "ㄱ" 은 한자 사전에 없어 특수문자 후보로 귀결된다 — 리셋 조건 테스트(818행 부근)와
    // 동일하게 결정적이므로 분기 없이 직접 단언한다.
    assert!(r.special_char_candidates_available, "미완성 자모 \"ㄱ\" → 특수문자 후보");
    assert_eq!(e.get_special_char_target(), "ㄱ");
}

// 정합성 검증(안전망) — §2.2.3

/// 불일치: surrounding 이 "xyz" 면 접두 대조가 실패 → 종전(마지막 음절) "국" 으로 퇴화.
#[test]
fn prefix_verification_fails_on_mismatched_surrounding() {
    let config = Config::default();
    let mut e = setup_recent_word_pending(&config);
    e.set_surrounding_text("xyz".to_string(), 3, 3);

    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "국", "불일치 surrounding → 단음절 퇴화");
}

/// 커서 0(줄 첫머리): `before` 가 빈 문자열이면 무조건 실패(공허 통과 금지) → "국" 퇴화.
#[test]
fn prefix_verification_fails_on_cursor_zero_empty_before() {
    let config = Config::default();
    let mut e = setup_recent_word_pending(&config);
    e.set_surrounding_text("대한민국 만세".to_string(), 0, 0);

    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "국", "커서 0 → before 빈 문자열 → 퇴화");
}

/// CUAS 조합-only 문서(Telegram 등): 문서에 조합 음절만 보여 대조가 늘 실패한다. 호스트가
/// `surrounding_prefix_unverifiable` 를 켠 키에서만 버퍼를 믿고 대상①을 채택하며, 끄면
/// 종전대로 단음절로 퇴화한다(플래그는 키 한 번 단위 — 기본 false).
#[test]
fn prefix_verification_skipped_only_when_host_declares_unverifiable() {
    let config = Config::default();

    // 조합-only 문서("국" 1자) — 플래그 없이 실패, "국" 으로 퇴화.
    let mut e = setup_recent_word_pending(&config);
    e.set_surrounding_includes_preedit(true);
    e.set_surrounding_text("국".to_string(), 1, 1);
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "국", "조합-only 문서 + 플래그 없음 → 퇴화");

    // 같은 문서 + 호스트 선언 — 대조 생략, 대상① 채택.
    let mut e2 = setup_recent_word_pending(&config);
    e2.set_surrounding_includes_preedit(true);
    e2.set_surrounding_prefix_unverifiable(true);
    e2.set_surrounding_text("국".to_string(), 1, 1);
    e2.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e2.get_hanja_target(), "대한민국", "호스트 선언 → 대조 생략");
    assert_eq!(e2.hanja_committed_chars(), 3);

    // 기본값은 false — 새 엔진은 선언 없이 시작한다.
    let mut e3 = setup_recent_word_pending(&config);
    e3.set_surrounding_text(String::new(), 0, 0);
    e3.set_surrounding_text("국".to_string(), 1, 1);
    e3.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e3.get_hanja_target(), "국", "기본 false");
}

/// 글을 숨기는 CUAS 문서(메모장 `Edit`)에서 "대한민" 의 "민" 을 Backspace 로 지우고, 앱이 ← 를
/// 처리한 뒤 친 "국" + 한자키의 대상. 호스트가 옮겨진 캐럿을 알리지 않으면 앞서 친 "대한" 을 믿고
/// 커서 앞 "대" 를 지운다(실측).
#[test]
fn text_typed_before_caret_move_is_not_replaced() {
    let config = Config::default();
    let target = |caret_moved: bool| {
        let mut e = create_test_engine();
        e.set_input_category(InputCategory::Korean);
        e.set_hanja_word_replace_capable(true);
        type_keys(&mut e, &config, &DAEHANMINGUK[..8]); // 대한민
        type_keys(&mut e, &config, &[KeyCode::Backspace; 3]);
        assert_eq!(e.preedit_str(), "");
        // 조합이 없으므로 ← 는 앱이 처리한다(엔진은 키를 보지 못한다).
        e.clear_commit();
        if caret_moved {
            e.forget_text_before_caret();
        }
        type_keys(&mut e, &config, &DAEHANMINGUK[8..]); // 국
        e.set_surrounding_includes_preedit(true);
        e.set_surrounding_prefix_unverifiable(true);
        e.set_surrounding_text("국".to_string(), 1, 1);
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        (e.get_hanja_target().to_string(), e.hanja_committed_chars())
    };
    assert_eq!(target(false), ("한국".to_string(), 1), "시험이 결함 상황을 만든다");
    assert_eq!(target(true), ("국".to_string(), 0));
}

/// 호스트가 조합을 그대로 확정하면 그 글자도 최근 확정 음절이다. 빠지면 "대한민" + "국" 에서
/// "한국" 으로 잡고 "민" 을 지운다.
#[test]
fn host_committed_preedit_joins_recent_syllables() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_hanja_word_replace_capable(true);
    type_keys(&mut e, &config, &DAEHANMINGUK[..8]);
    e.preedit_committed_by_host();
    e.clear_commit();
    assert_eq!(e.recent_syllables(), "대한민");
    type_keys(&mut e, &config, &DAEHANMINGUK[8..]);
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "대한민국");
}

/// 커서 오프셋이 문자 길이를 넘으면(단위 불일치) 무조건 실패 — 클램프 금지.
///
/// 두 번째 케이스가 핵심: surrounding "대한민"(3자) + 커서 5 는, 만약 구현이 커서를
/// 길이로 클램프한다면 `before` 가 "대한민" 그대로가 되어 접두 "대한민" 과 정확히
/// 일치 → 통과("대한민국")해 버린다. 클램프 없이 fail-closed 라면 오프셋 불일치로
/// 실패해 "국" 으로 퇴화해야 한다 — 이 입력이 클램프 유무를 가른다.
#[test]
fn prefix_verification_fails_when_cursor_exceeds_length() {
    let config = Config::default();
    let mut e = setup_recent_word_pending(&config);
    e.set_surrounding_text("대한민국".to_string(), 5, 0);

    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "국", "오프셋 초과 → 퇴화");

    // 클램프하면 오히려 통과해 버리는 함정 입력 — 반드시 실패(퇴화)해야 한다.
    let mut e2 = setup_recent_word_pending(&config);
    e2.set_surrounding_text("대한민".to_string(), 5, 5);

    e2.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(
        e2.get_hanja_target(),
        "국",
        "클램프하면 before==\"대한민\"==prefix 로 통과해 버리는 함정 — 클램프 금지로 실패해야 한다"
    );
}

// 버퍼 — 상한·Backspace·chord idle flush·수정자

/// 상한 17자 — 초과분은 앞에서 버린다.
#[test]
fn recent_buffer_caps_at_17_and_drops_oldest() {
    let mut e = create_test_engine();
    let chars: Vec<char> = (0u32..20).map(|i| char::from_u32(0xAC00 + i).unwrap()).collect();
    for &c in &chars {
        e.recent_push_char(c);
    }
    let expected: String = chars[3..].iter().collect(); // 마지막 17자
    assert_eq!(e.recent_syllables().chars().count(), RECENT_SYLLABLE_CAP);
    assert_eq!(e.recent_syllables(), expected);
}

/// Backspace 통과 + 선택 영역이 있었으면(cursor != anchor) 버퍼 전체를 비운다.
#[test]
fn backspace_pass_through_with_selection_clears_buffer() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    for c in "대한민국".chars() {
        e.recent_push_char(c);
    }
    e.set_surrounding_text("x".to_string(), 1, 0); // cursor != anchor → 선택 있음

    e.press_key(KeyCode::Backspace, ModifierState::default(), &config);
    assert!(e.recent_syllables().is_empty(), "선택 있으면 Backspace 통과 시 버퍼 전체 clear");
}

/// 비밀번호 차단 중에는 chord idle flush 가 commit 을 반환하더라도 버퍼를 채우지 않는다
/// (`recent_push_char` 자체의 fail-closed).
#[test]
fn chord_idle_flush_does_not_fill_buffer_while_password_blocked() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul_anmatae".to_string();
    config.engine.korean.bidirectional_combine = Some(true);
    config.engine.korean.chord_window_ms = Some(5000);
    let mut e = InputEngine::new(&config);
    e.set_input_category(InputCategory::Korean);
    e.set_content_purpose(ContentPurpose::Password);

    e.commit_buffer.push('가');
    e.chord_buffer.push_jamo(JamoEnum::Cho(Cho::G), JamoMeta::default());
    let (commit, _preedit) = e.chord_idle_flush_pending();
    assert_eq!(commit.as_deref(), Some("가"));
    assert!(
        e.recent_syllables().is_empty(),
        "비밀번호 차단 중엔 chord idle flush 도 버퍼를 채우지 않는다"
    );
}

// 오프셋 방어

/// `set_surrounding_text("가나", 5, 3)` 뒤 한자키 → 패닉 없이 선택 없음으로 처리되고
/// idle 이모지로 폴백한다(범위 초과 거부 + a≥b 조기 반환).
#[test]
fn selection_offset_exceeding_length_is_rejected_without_panic() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_surrounding_text("가나".to_string(), 5, 3);

    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert!(!e.is_hanja_mode());
    assert!(e.is_emoji_popup_active(), "범위 초과 → 선택 없음 취급 → idle 이모지 폴백");
}

/// `typefix_convert` 도 같은 판정(범위 초과 거부)을 공유한다.
#[test]
fn typefix_convert_rejects_out_of_range_offset_without_panic() {
    let mut e = create_test_engine();
    e.set_surrounding_text("가나".to_string(), 5, 3);
    assert!(e.typefix_convert(0).is_none());
}

/// 화이트박스: `selection_span` 의 a≥b 조기 반환(빈 선택 거부)과 커서/앵커 swap 허용을
/// 직접 검증한다. 18자 상한(`HANJA_MAX_KEY_CHARS`)은 19자 문자열이 사전에도 없어
/// 사전 미스와 구분이 안 되므로 대상②의 사전 미스 폴백 4종 테스트(아래
/// `selection_rejects_non_dictionary_and_falls_back_to_idle_emoji`)와 별도로 떼어
/// 검증하지 않는다 — 그쪽 주석 참조.
#[test]
fn selection_span_rejects_empty_range_and_normalizes_swapped_offsets() {
    let mut e = create_test_engine();

    e.set_surrounding_text("가나".to_string(), 1, 1);
    assert_eq!(e.selection_span(), None, "cursor==anchor → 선택 없음(a≥b 조기 반환)");

    e.set_surrounding_text("가나".to_string(), 2, 0);
    assert_eq!(e.selection_span(), Some((0, 2)), "cursor>anchor 도 (min,max) 로 정규화");
}

// 팝업 중 키

/// 팝업 중 키(PageDown·즐겨찾기 토글 Space·펼치기 토글 Period) → 래퍼 (2) `was_popup`
/// 이 셋 다 버퍼를 clear 한다 — target·확정 접두는 진입 시 이미 확정돼 무해. Space 는
/// 즐겨찾기를 토글하므로(실 파일 IO) 검증 뒤 한 번 더 눌러 원복한다.
#[test]
fn buffer_clears_on_in_popup_keys() {
    let config = Config::default();
    let m = ModifierState::default();
    for key in [KeyCode::PageDown, KeyCode::Space, KeyCode::Period] {
        let mut e = create_test_engine();
        e.set_input_category(InputCategory::Korean);
        type_keys(&mut e, &config, &DAEHANMINGUK);
        e.press_key(KeyCode::F9, m, &config);
        assert!(e.is_hanja_mode());
        assert!(!e.recent_syllables().is_empty(), "{key:?} 이전 전제조건: 버퍼가 채워져 있어야 한다");

        e.press_key(key, m, &config);
        assert!(e.recent_syllables().is_empty(), "{key:?} 팝업 중 키 후 버퍼 clear");

        if key == KeyCode::Space {
            e.press_key(KeyCode::Space, m, &config); // 즐겨찾기 토글 원복(실 파일 오염 방지)
        }
    }
}

// 팝업 중 한자키 재타 — Q7(a) target 접미 축소

/// SPEC:72 "팝업 열림·축소 불가 대상·pull: 같은 팝업 재발행" — pull 경로(`GetHanjaCandidates`
/// = `start_hanja_conversion` 직접 호출, push 의 `press_key(F9)` 를 거치지 않음)로 팝업이
/// 이미 열린 상태에서 다시 호출하면, 엔진은 `start_hanja_conversion` 첫머리의 "이미
/// 한자 모드이면 무시" 가드에 걸려 `consumed()` 를 돌려주고 target·팝업 상태는 그대로
/// 유지한다(재판정·재축소 없음). "재발행" 을 이 무변화 유지로 해석한 결과이며, 이 결과가
/// SPEC 문구와 어긋난다고 보면 `open_issues` 로 넘긴다.
#[test]
fn pull_path_second_call_while_popup_open_leaves_non_shrinkable_target_unchanged() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    type_keys(&mut e, &config, &DAEHANMINGUK);

    let r1 = e.start_hanja_conversion();
    assert_eq!(r1, InputResult::hanja_candidates());
    assert_eq!(e.get_hanja_target(), "국");
    assert_eq!(e.hanja_source(), HanjaSource::Syllable);
    e.take_popup_action(); // 최초 ShowHanja 드레인 — 이 테스트의 관심사는 재호출 쪽.

    let r2 = e.start_hanja_conversion();
    assert_eq!(r2, InputResult::consumed(), "이미 한자 모드 — 재판정 없이 무시");
    assert!(e.is_hanja_mode(), "팝업은 열린 채로 유지된다");
    assert_eq!(e.get_hanja_target(), "국", "대상 불변(축소 없음)");
    assert!(e.take_popup_action().is_none(), "재호출은 새 ShowHanja 액션을 내보내지 않는다");
}

/// pull 경로(`GetHanjaCandidates` → `start_hanja_conversion`: Qt·GTK4·GTK3 X11·XIM)의
/// 한자키 재타도 push 와 같이 대상① 접미를 축소한다(SPEC:72 Q7(a) — 경로 구분 없음).
#[test]
fn pull_path_second_call_while_popup_open_shrinks_recent_word_target() {
    let config = Config::default();
    let mut e = setup_recent_word_pending(&config);

    assert_eq!(e.start_hanja_conversion(), InputResult::hanja_candidates());
    assert_eq!(e.get_hanja_target(), "대한민국");
    e.take_popup_action();

    assert_eq!(e.start_hanja_conversion(), InputResult::hanja_candidates());
    assert_eq!(e.get_hanja_target(), "민국", "pull 재호출 — 대한민국 → 민국");
    assert_eq!(e.hanja_committed_chars(), 1);
    assert!(e.is_hanja_mode());
}

// 리셋 조건 — 파라미터화

/// 최근 확정 버퍼에 「가나」 가 든 엔진.
fn engine_with_recent(category: InputCategory) -> InputEngine {
    let mut e = create_test_engine();
    e.set_input_category(category);
    for c in "가나".chars() {
        e.recent_push_char(c);
    }
    e
}

/// §2.2.1 리셋 조건표의 대표 지점들을 한 번에 훑는다(≈13 지점).
#[test]
fn buffer_resets_on_documented_conditions() {
    let config = Config::default();

    // Space — 비한글 커밋(공백).
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::Space, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "Space 커밋 후 버퍼 리셋");
    }
    // Enter — 앱으로 통과.
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::Enter, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "Enter 통과 후 버퍼 리셋");
    }
    // Tab — 앱으로 통과.
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::Tab, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "Tab 통과 후 버퍼 리셋");
    }
    // Escape — 앱으로 통과.
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::Escape, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "Escape 통과 후 버퍼 리셋");
    }
    // Left / Home / Delete — 내비게이션 통과 키.
    for key in [KeyCode::Left, KeyCode::Home, KeyCode::Delete] {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(key, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "{key:?} 통과 후 버퍼 리셋");
    }
    // Ctrl+A — 단축키 조합.
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        let m = ModifierState {
            control: true,
            ..Default::default()
        };
        e.press_key(KeyCode::A, m, &config);
        assert!(e.recent_syllables().is_empty(), "Ctrl+A 후 버퍼 리셋");
    }
    // 토글키(한/영 전환).
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::Korean, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "한/영 전환 후 버퍼 리셋");
    }
    // 영문자 커밋(비한글).
    {
        let mut e = engine_with_recent(InputCategory::English);
        e.press_key(KeyCode::A, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "영문 커밋 후 버퍼 리셋");
    }
    // 쉼표/숫자/기호 커밋(영문 모드).
    {
        let mut e = engine_with_recent(InputCategory::English);
        e.press_key(KeyCode::Comma, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "쉼표 커밋 후 버퍼 리셋");
    }
}

/// §2.2.1 리셋 조건표 — 팝업 확정과 상태 변경.
#[test]
fn buffer_resets_on_popup_commit_and_state_change() {
    let config = Config::default();

    // 이모지 확정(팝업).
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::F9, ModifierState::default(), &config); // idle, 선택 없음 → 이모지 팝업
        assert!(e.is_emoji_popup_active());
        e.press_key(KeyCode::Num1, ModifierState::default(), &config); // 이모지 확정
        assert!(e.recent_syllables().is_empty(), "이모지 확정 후 버퍼 리셋");
    }
    // 한자 확정(팝업).
    {
        let mut e = create_test_engine();
        e.set_input_category(InputCategory::Korean);
        type_keys(&mut e, &config, &DAEHANMINGUK);
        assert_ne!(e.recent_syllables(), "");
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        e.press_key(KeyCode::Num1, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "한자 확정 후 버퍼 리셋");
    }
    // reset().
    {
        let mut e = create_test_engine();
        for c in "가나".chars() {
            e.recent_push_char(c);
        }
        e.reset();
        assert!(e.recent_syllables().is_empty(), "reset() 후 버퍼 리셋");
    }
    // set_input_category(실제 변경).
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.set_input_category(InputCategory::English);
        assert!(e.recent_syllables().is_empty(), "카테고리 전환 후 버퍼 리셋");
    }
    // 비밀번호 진입.
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.set_content_purpose(ContentPurpose::Password);
        assert!(e.recent_syllables().is_empty(), "비밀번호 진입 후 버퍼 리셋");
    }
    // 한국어 모드 쉼표/숫자 커밋 — 영문 모드(위 "쉼표/숫자/기호 커밋")와 동일 경로.
    for key in [KeyCode::Comma, KeyCode::Num1] {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(key, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "한국어 모드 {key:?} 커밋 후 버퍼 리셋");
    }
    // 특수문자 자모(keyboard_map JamoEnum::Special) 직접 커밋 — 조합을 거치지 않는
    // 비한글 확정도 리셋 조건이다(§2.2.1).
    {
        let mut config2 = Config::default();
        config2.engine.korean.layout = "ko_anmatae".to_string();
        let mut e = InputEngine::new(&config2);
        e.set_input_category(InputCategory::Korean);
        for c in "가나".chars() {
            e.recent_push_char(c);
        }
        let shift = ModifierState {
            shift: true,
            ..Default::default()
        };
        e.press_key(KeyCode::Q, shift, &config2); // 안마태 Shift+Q → 「(특수문자 자모)
        assert_eq!(e.commit_str(), "\u{300C}");
        assert!(e.recent_syllables().is_empty(), "특수문자 자모 커밋 후 버퍼 리셋");
    }
    // 특수문자 팝업 확정 — 미완성 자모 "ㄱ" → F9 특수문자 팝업 → Num1 확정.
    {
        let mut e = engine_with_recent(InputCategory::Korean);
        e.press_key(KeyCode::R, ModifierState::default(), &config); // "ㄱ" 초성만
        let r = e.press_key(KeyCode::F9, ModifierState::default(), &config);
        assert!(r.special_char_candidates_available, "초성만 있으면 특수문자 후보가 있어야 한다");
        e.press_key(KeyCode::Num1, ModifierState::default(), &config);
        assert!(e.recent_syllables().is_empty(), "특수문자 확정 후 버퍼 리셋");
    }
}

// 단어 확정 모드(`commit_unit=Word`)

/// 단어 모드-정상: "오늘대한민국" → target "대한민국"·접두 "오늘" 보존, 확정은
/// 접두+한자를 한 번에 커밋한다.
#[test]
fn word_mode_matches_full_preedit_with_committed_prefix_preserved() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(true);
    e.preedit_cache = "오늘대한민국".to_string();

    let r = e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(r, InputResult::hanja_candidates());
    assert_eq!(e.get_hanja_target(), "대한민국");
    assert_eq!(e.hanja_source(), HanjaSource::WordBuffer);
    assert_eq!(e.hanja_committed_chars(), 0);

    let first = e.get_hanja_candidates()[0].0.clone();
    let sel = e.press_key(KeyCode::Num1, ModifierState::default(), &config);
    assert_eq!(sel, InputResult::committed());
    assert_eq!(e.commit_str(), format!("오늘{first}"));
    assert_eq!(e.commit_str(), "오늘大韓民國", "사전 첫 후보 리터럴 — 첫 후보 변수와의 동어반복 방지");
}

/// 단어 모드-취소: preedit 전체("오늘대한민국")를 그대로 재커밋한다(§2.3 결함 수정 —
/// preedit 2자 이상에서 앞부분이 사라지지 않는다).
#[test]
fn word_mode_cancel_recommits_full_preedit() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(true);
    e.preedit_cache = "오늘대한민국".to_string();

    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    let r = e.press_key(KeyCode::Escape, ModifierState::default(), &config);
    assert_eq!(r, InputResult::committed());
    assert_eq!(e.commit_str(), "오늘대한민국");
}

// 대상② — 선택 영역

/// 대상②-거부 4종(불일치·비한글·19자·공백만) → idle 이모지로 폴백(Q8(a)), 선택 텍스트는
/// 건드리지 않는다. "가"*19 는 18자 상한(`HANJA_MAX_KEY_CHARS`) 가드와 사전 미스가
/// 같은 결과(NoMatchSelection)로 수렴해 이 테스트만으로는 어느 쪽이 걸렸는지 구분할 수
/// 없다 — 상한 자체의 조기 반환은 `selection_span_rejects_empty_range_and_normalizes_swapped_offsets`
/// 옆에 남긴 주석대로 별도로 떼어 검증하지 않는다(19자 사전 단어가 존재하지 않는 한
/// 분리 불가능).
#[test]
fn selection_rejects_non_dictionary_and_falls_back_to_idle_emoji() {
    let config = Config::default();
    let cases = ["뷁뷁", "abcd", &"가".repeat(19), "   "];
    for sel in cases {
        let mut e = create_test_engine();
        e.set_surrounding_text(sel.to_string(), 0, u32::try_from(sel.chars().count()).unwrap_or(u32::MAX));
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        assert!(!e.is_hanja_mode(), "{sel:?} 는 한자 팝업으로 이어지면 안 된다");
        assert!(e.is_emoji_popup_active(), "{sel:?} → idle 이모지 폴백(Q8a)");
    }
}

// 출력 형식

/// 서식 3종 × 단어 확정 — 대상①(RecentWord) 교체 페이로드에도 동일하게 적용된다.
/// 기대값은 리터럴(`format.render()` 미사용, 위 테스트와 같은 이유).
#[test]
fn hanja_output_format_applies_to_word_replacement_payload() {
    let cases = [
        (HanjaOutputFormat::Hanja, "大韓民國"),
        (HanjaOutputFormat::HangulHanja, "대한민국(大韓民國)"),
        (HanjaOutputFormat::HanjaHangul, "大韓民國(대한민국)"),
    ];
    for (format, expected_body) in cases {
        let mut config = Config::default();
        config.engine.korean.hanja_output_format = format;
        let mut e = InputEngine::new(&config);
        e.set_input_category(InputCategory::Korean);
        e.set_hanja_word_replace_capable(true);
        type_keys(&mut e, &config, &DAEHANMINGUK);
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        assert_eq!(e.get_hanja_target(), "대한민국");
        let first = e.get_hanja_candidates()[0].0.clone();
        assert_eq!(first, "大韓民國", "{format:?}: 사전 첫 후보");

        e.press_key(KeyCode::Num1, ModifierState::default(), &config);
        let rep = e.take_hanja_replacement().expect("교체 페이로드");
        assert_eq!(rep.text, expected_body, "{format:?}");
        assert_eq!(rep.delete_chars, 3);
    }
}

// 즐겨찾기

/// 단어 키("대한민국")로도 즐겨찾기 토글이 동작하고, `HanjaCandidatesReordered.target`
/// 이 "대한민국" 이다. 시험에서 엔진의 즐겨찾기는 메모리 전용이라 실제 파일은 안 바뀐다.
/// 한 앱에서 등록한 즐겨찾기가 이미 떠 있던 다른 앱(엔진)의 다음 팝업에 보인다.
#[test]
fn bookmark_from_other_engine_shows_on_next_popup() {
    let path = std::env::temp_dir().join(format!("unim-bm-engines-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let config = Config::default();
    let mut engines = [create_test_engine(), create_test_engine()];
    for e in &mut engines {
        e.hanja_bookmarks = crate::hanja::HanjaBookmarkStore::load_from_path(Some(path.clone()));
        e.set_input_category(InputCategory::Korean);
        e.set_word_mode(true);
        e.preedit_cache = "국가".to_string();
    }
    let [a, b] = &mut engines;
    a.press_key(KeyCode::F9, ModifierState::default(), &config);
    let second = a.get_hanja_candidates()[1].0.clone();
    assert!(a.toggle_hanja_bookmark(1).expect("토글 성공").1);
    b.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(b.get_hanja_candidates()[0].0, second);
    assert!(b.hanja_bookmark_states()[0] && !b.hanja_bookmark_states()[1]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn bookmark_toggle_on_word_target_reorders_and_restores() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(true);
    e.preedit_cache = "대한민국".to_string();
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "대한민국");

    let original = e.hanja_bookmark_states()[0];
    let (idx, state, was) = e.toggle_hanja_bookmark(0).expect("토글 성공");
    assert_eq!(was, original);
    assert_eq!(state, !original);
    match e.take_popup_action() {
        Some(PopupAction::HanjaCandidatesReordered { target, .. }) => {
            assert_eq!(target, "대한민국");
        }
        other => panic!("HanjaCandidatesReordered 예상, got {other:?}"),
    }

    // 상태 원복.
    e.toggle_hanja_bookmark(idx).expect("복원 토글");
    assert_eq!(e.hanja_bookmark_states()[0], original);
}

// 비밀번호 게이트(fail-closed) — §2.8
// "진입 시 버퍼 비움" 은 `buffer_resets_on_documented_conditions` 이, "chord 비번
// 게이트" 는 `chord_idle_flush_does_not_fill_buffer_while_password_blocked` 이 각각
// 이미 커버한다.

/// pull 경로(`GetHanjaCandidates` = `start_hanja_conversion` 직접 호출)는 `press_key`
/// 의 영문 강제를 거치지 않으므로 함수 자체에서 차단한다.
#[test]
fn password_blocks_pull_path_start_hanja_conversion() {
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_content_purpose(ContentPurpose::Password);
    e.preedit_cache = "국".to_string(); // 프런트가 실수로 조합 중처럼 보이게 하더라도

    let r = e.start_hanja_conversion();
    assert_eq!(r, InputResult::consumed());
    assert!(!e.is_hanja_mode());
}

/// 팝업이 열린 채 비밀번호 목적이 도착하면 재커밋 없이 닫는다(비번 필드에 원문 재삽입
/// 금지) — 정리가 `flush_preedit` 보다 먼저여야 한다(§2.8).
#[test]
fn password_during_open_popup_closes_without_recommit() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    type_keys(&mut e, &config, &DAEHANMINGUK);
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert!(e.is_hanja_mode());

    e.take_popup_action(); // 진입 시 ShowHanja 드레인 — 관심사는 비번 진입 뒤 액션.
    e.set_content_purpose(ContentPurpose::Password);
    // "대한민" 은 진입 전 이미 커밋된 것 — 비밀번호 진입은 거기에 재커밋 텍스트를
    // 추가하지 않는다(원문 재삽입 금지).
    assert_eq!(e.commit_str(), "대한민", "재커밋 없이 닫혀야 한다");
    assert!(!e.is_hanja_mode());
    // 데몬은 이 액션으로 HidePopup 을 보낸다 — 없으면 팝업 창이 비번 필드 위에 남는다.
    assert!(
        matches!(e.take_popup_action(), Some(PopupAction::HidePopup)),
        "비밀번호 진입은 HidePopup 을 남겨야 한다"
    );
}

/// 위와 동일하되 대상①(`RecentWord`) 팝업 — 호스트 플래그 true 로 교체 페이로드가
/// 걸려 있는 상태에서 비밀번호 목적이 도착해도 페이로드를 남기지 않고 닫혀야 한다.
#[test]
fn password_during_open_recent_word_popup_closes_without_replacement_payload() {
    let config = Config::default();
    let mut e = setup_recent_word_pending(&config);
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert!(e.is_hanja_mode());
    assert_eq!(e.hanja_source(), HanjaSource::RecentWord);

    e.set_content_purpose(ContentPurpose::Password);
    assert_eq!(e.commit_str(), "대한민", "재커밋 없이 닫혀야 한다");
    assert!(!e.is_hanja_mode());
    assert!(e.take_hanja_replacement().is_none(), "비밀번호 진입은 교체 페이로드를 남기지 않는다");
}

/// 목적 통지보다 먼저 온 선택 스냅샷은 비밀번호 진입 시 즉시 제거된다(잔류 방지).
#[test]
fn password_entry_clears_stale_selection_snapshot() {
    let mut e = create_test_engine();
    e.set_surrounding_text("대한민국".to_string(), 0, 4);
    assert!(e.has_selection());

    e.set_content_purpose(ContentPurpose::Password);
    assert!(!e.has_selection());
    assert_eq!(e.surrounding_text().0, "");
}

// surrounding preedit 포함 관측 학습 (LibreOffice VCL — §2.2.3)

/// Writer 실측 시퀀스까지 진행해 학습이 끝난 엔진을 만든다:
/// ㅅ(1/1) → 서(1/1) → 섯(1/1) → "서" 확정 + 사(2/2).
fn writer_sequence_until_sa(config: &Config) -> InputEngine {
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_hanja_word_replace_capable(true);
    type_keys(&mut e, config, &[KeyCode::T]);
    assert_eq!(e.preedit_str(), "ㅅ");
    e.set_surrounding_text("ㅅ".to_string(), 1, 1);
    assert!(!e.learned_includes_preedit(), "보고 한 건으로는 학습하지 않는다");
    type_keys(&mut e, config, &[KeyCode::J]);
    assert_eq!(e.preedit_str(), "서");
    e.set_surrounding_text("서".to_string(), 1, 1);
    assert!(e.learned_includes_preedit(), "ㅅ→서: 끝 글자가 다르고 앞부분 동일 → 학습");
    type_keys(&mut e, config, &[KeyCode::T]);
    assert_eq!(e.preedit_str(), "섯", "ㅅ 은 받침으로 붙는다");
    e.set_surrounding_text("섯".to_string(), 1, 1);
    type_keys(&mut e, config, &[KeyCode::K]);
    assert_eq!(e.commit_str(), "서", "ㅅ 이 다음 음절로 넘어가며 '서' 확정");
    assert_eq!(e.preedit_str(), "사");
    e.set_surrounding_text("서사".to_string(), 2, 2);
    e
}

/// preedit 미포함 앱: preedit 이 바뀌어도 before 가 안 변하므로 학습되지 않는다.
#[test]
fn preedit_excluding_app_is_never_learned() {
    let config = Config::default();
    let mut e = create_test_engine();
    e.set_input_category(InputCategory::Korean);
    e.set_hanja_word_replace_capable(true);
    type_keys(&mut e, &config, &[KeyCode::T]);
    e.set_surrounding_text(String::new(), 0, 0); // 빈 문서 + preedit ㅅ
    type_keys(&mut e, &config, &[KeyCode::J]);
    e.set_surrounding_text(String::new(), 0, 0);
    assert!(!e.learned_includes_preedit());

    // "서" 확정 뒤 preedit ㅅ→사: before 는 "서" 로 고정.
    type_keys(&mut e, &config, &[KeyCode::T]);
    e.set_surrounding_text("서".to_string(), 1, 1);
    type_keys(&mut e, &config, &[KeyCode::K]);
    e.set_surrounding_text("서".to_string(), 1, 1);
    assert!(!e.learned_includes_preedit());
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert_eq!(e.get_hanja_target(), "서사", "접두 서 ← before 끝 일치(종전 경로, 학습 불필요)");
}

/// 드리프트 보강: 학습 모드에서 조합 중이 아닌 보고의 before 가 최근 버퍼로 끝나지 않으면
/// 버퍼를 비운다(엉뚱한 글자 삭제 방지). 미학습 컨텍스트는 건드리지 않는다.
#[test]
fn learned_mode_clears_recent_on_drifted_idle_report() {
    let config = Config::default();
    let mut e = writer_sequence_until_sa(&config);
    // 조합 종료 후 버퍼에 "서사" 가 쌓이고, 늦은 보고가 다른 위치를 가리킨다.
    e.press_key(KeyCode::Enter, ModifierState::default(), &config);
    e.recent_clear();
    e.recent_push_char('서');
    e.recent_push_char('사');
    assert_eq!(e.recent_syllables(), "서사");
    assert!(!e.is_composing());
    e.set_surrounding_text("서사".to_string(), 2, 2);
    assert_eq!(e.recent_syllables(), "서사", "끝이 일치하면 유지");
    e.set_surrounding_text("가나다".to_string(), 3, 3);
    assert_eq!(e.recent_syllables(), "", "드리프트 → 비움(1자 안전 방향)");

    // 미학습 컨텍스트는 종전대로(비우지 않음).
    let mut e2 = create_test_engine();
    e2.set_input_category(InputCategory::Korean);
    e2.recent_push_char('서');
    e2.recent_push_char('사');
    e2.set_surrounding_text("가나다".to_string(), 3, 3);
    assert_eq!(e2.recent_syllables(), "서사");
}
