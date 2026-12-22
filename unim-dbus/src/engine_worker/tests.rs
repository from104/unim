use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use crate::notify_task::NotifyOut;
use crate::service::DeferOutcome;
use unim::config::{CommitUnit, Config, ContentPurpose};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState, UNIM_KEY_REPEAT_MASK, UNIM_REPEAT_AWARE_MASK};
use unim::notify::{Lang, NotifyEvent, NotifyGate};
use unim::typefix_blacklist::Direction;
use super::rebuild::korean_context_fingerprint;
use super::{client_tag_from_frontend, client_tag_from_window_id, drain_commit, external_commit_blocked, new_daemon_engine, reset_engine_and_capture_commit};
use super::atf_undo::{RecentCorrection, atf_active_for_field, effective_reverse_delete, find_retrigger_layouts, observe_rollback_event, undo_delete_chars};
use super::clock::mono_ms;
use super::focus::apply_content_type;
use super::hanja_pull::{cancel_hanja_if_active, defer_due, popup_open, select_hanja_outcome, start_hanja_pull};
use super::key_path::echo_preedit_if_untouched;
use super::key_repeat::{RepeatKeyKind, VOICE_REPEAT_INFER_WINDOW, infer_repeat_fallback, infer_repeat_within, should_suppress_repeat, voice_key_is_repeat};
use super::notify_hub::{NotifyHub, purpose_transition_event};
use super::word_gate::{WordGateVerdict, desired_word_mode, word_gate_verdict};

/// 데몬 런타임과 동일하게 `client_name` 에 `window_id` 를 그대로 전달하는 테스트 헬퍼.
fn dwm(cu: CommitUnit, window_id: &str, app_id: &str, apps: &[&str], chord: bool) -> bool {
    let apps: Vec<String> = apps.iter().map(std::string::ToString::to_string).collect();
    desired_word_mode(cu, window_id, window_id, app_id, &apps, chord)
}

/// `dwm` 의 verdict 판(강등 **사유**까지 검증). `dwm` 과 동일하게 `window_id` 를
/// `client_name` 에 그대로 전달한다.
fn wgv(
    cu: CommitUnit,
    window_id: &str,
    app_id: &str,
    apps: &[&str],
    chord: bool,
) -> WordGateVerdict {
    let apps: Vec<String> = apps.iter().map(std::string::ToString::to_string).collect();
    word_gate_verdict(cu, window_id, window_id, app_id, &apps, chord)
}

// === drain_commit: 응답 배출 규칙 ===
//
// 설정 리로드가 조합 중에 끼어들면 조합 글자가 commit_buffer 로 flush 되고
// 그 **다음 키**는 `commit_changed=false` 로 끝난다. 배출을 `commit_changed`
// 로 게이트하면 그 글자가 통째로 사라진다(2026-09-03 실측). 그래서 판정은
// 버퍼 자체다 — 아래 시험이 그 계약을 직접 못박는다.
// (`src/input_engine/tests_composition.rs` 의 시험은 엔진 상태만 못박는다.)

/// 버퍼가 비어 있지 않으면 **`commit_changed` 와 무관하게** 배출하고 비운다.
///
/// 리로드 flush 를 `rebuild_korean_context()` 로 그대로 재현한 뒤, 그 다음 키
/// (Enter — 조합이 없으니 `not_consumed`)를 처리하고 배출을 확인한다.
#[test]
fn drain_commit_after_reload_flush_emits_and_clears() {
    let config = Config::default();
    let mut engine = InputEngine::new(&config);
    let modifier = ModifierState::default();
    engine.set_input_category(unim::config::InputCategory::Korean);
    engine.press_key(KeyCode::R, modifier, &config); // ㄱ
    engine.press_key(KeyCode::K, modifier, &config); // 가
    assert_eq!(engine.preedit_str(), "가");

    // 설정 리로드 경로 — 조합이 commit_buffer 로 flush 된다.
    engine.rebuild_korean_context(&config);
    assert_eq!(engine.commit_str(), "가");

    // 그 다음 키는 commit_changed 가 서지 않는다.
    let result = engine.press_key(KeyCode::Enter, modifier, &config);
    assert!(!result.commit_changed, "이 경로에서는 commit_changed 가 서지 않는다");

    // 그래도 배출된다 — 이것이 이 헬퍼의 존재 이유다.
    assert_eq!(drain_commit(&mut engine).as_deref(), Some("가"));
    // 그리고 비워진다 — 두 번 배출되면 글자가 중복 입력된다.
    assert_eq!(engine.commit_str(), "");
    assert_eq!(drain_commit(&mut engine), None);
}

/// 한국어 컨텍스트와 무관한 설정 변경은 지문을 바꾸지 않는다
/// (= 리로드가 조합을 끊지 않는다).
#[test]
fn fingerprint_ignores_unrelated_config_changes() {
    let base = Config::default();
    let fp = korean_context_fingerprint(&base);

    let mut c = base.clone();
    c.engine.auto_typefix.enabled = !c.engine.auto_typefix.enabled;
    c.engine.toggle_keys = vec!["Hangul".to_string()];
    c.engine.mode_sharing = unim::config::ModeSharingMode::PerApp;
    // GUI 전용 캐시 — 데몬은 읽지 않는다.
    c.engine
        .korean
        .layout_rule_sets
        .insert("ko_2bulstd".to_string(), vec!["x".to_string()]);
    assert_eq!(korean_context_fingerprint(&c), fp);
}

/// 한국어 컨텍스트를 실제로 바꾸는 필드는 전부 지문을 바꾼다.
#[test]
fn fingerprint_tracks_korean_context_fields() {
    let base = Config::default();
    let fp = korean_context_fingerprint(&base);

    let mut layout = base.clone();
    layout.engine.korean.layout = "ko_3bul390".to_string();
    assert_ne!(korean_context_fingerprint(&layout), fp, "자판");

    let mut rules = base.clone();
    rules.engine.korean.active_rule_sets = Some(vec![]);
    assert_ne!(korean_context_fingerprint(&rules), fp, "active_rule_sets");

    let mut bidir = base.clone();
    bidir.engine.korean.bidirectional_combine = Some(true);
    assert_ne!(korean_context_fingerprint(&bidir), fp, "모아치기");

    let mut chord = base.clone();
    chord.engine.korean.chord_window_ms = Some(60);
    assert_ne!(korean_context_fingerprint(&chord), fp, "chord_window_ms");

    let mut unit = base.clone();
    unit.engine.korean.commit_unit = CommitUnit::Word;
    assert_ne!(korean_context_fingerprint(&unit), fp, "commit_unit");

    let mut apps = base.clone();
    apps.engine.korean.word_mode_apps = vec!["gedit".to_string()];
    assert_ne!(korean_context_fingerprint(&apps), fp, "word_mode_apps");

    let mut pull = base.clone();
    pull.engine.korean.vowel_pull.stretch_cancel = false;
    assert_ne!(korean_context_fingerprint(&pull), fp, "vowel_pull.stretch_cancel");

    let mut unpack = base.clone();
    unpack.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::On;
    assert_ne!(korean_context_fingerprint(&unpack), fp, "unpack_lone_double");
    unpack.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::Off;
    assert_ne!(korean_context_fingerprint(&unpack), fp, "unpack_lone_double off");

    let mut eng = base.clone();
    eng.engine.english.layout = "dvorak".to_string();
    assert_ne!(korean_context_fingerprint(&eng), fp, "영어 자판");
}

// === korean_context_fingerprint: 재구성 필요 판정 ===

fn mk_rc(direction: Direction, erasure: bool, switch: bool) -> RecentCorrection {
    RecentCorrection {
        ascii: "speed".to_string(),
        direction,
        korean_layout: "ko_3bul390".to_string(),
        english_layout: "qwerty".to_string(),
        corrected_at: Instant::now(),
        erasure_observed: erasure,
        mode_switch_observed: switch,
    }
}

/// ATF 게이트: 비밀번호/PIN 필드에서는 `enabled` 와 무관하게 항상 비활성,
/// 그 외 목적에서는 `enabled` 를 그대로 따른다(런타임 AND-게이트, config 불변).
/// 외부 입력원(음성) 커밋은 비밀번호·PIN 필드에서만 막는다.
#[test]
fn external_commit_blocks_password_and_pin_only() {
    assert!(external_commit_blocked(ContentPurpose::Password));
    assert!(external_commit_blocked(ContentPurpose::Pin));
    for p in [
        ContentPurpose::Normal,
        ContentPurpose::Email,
        ContentPurpose::Number,
        ContentPurpose::Url,
    ] {
        assert!(!external_commit_blocked(p), "{p:?}");
    }
}

#[test]
fn atf_gate_blocks_password_and_pin_only() {
    // 비번/PIN: enabled 든 아니든 차단.
    assert!(!atf_active_for_field(true, ContentPurpose::Password));
    assert!(!atf_active_for_field(false, ContentPurpose::Password));
    assert!(!atf_active_for_field(true, ContentPurpose::Pin));
    // 일반 필드(및 비-비밀번호 목적): enabled 를 그대로 따름.
    assert!(atf_active_for_field(true, ContentPurpose::Normal));
    assert!(!atf_active_for_field(false, ContentPurpose::Normal));
    assert!(atf_active_for_field(true, ContentPurpose::Email));
    assert!(atf_active_for_field(true, ContentPurpose::Number));
    assert!(atf_active_for_field(true, ContentPurpose::Url));
    assert!(atf_active_for_field(true, ContentPurpose::Terminal));
}

#[test]
fn echo_preedit_only_when_key_consumed_without_touching_composition() {
    // 음성 토글처럼 소비만 하고 조합은 그대로 → 현재 preedit 에코
    assert_eq!(
        echo_preedit_if_untouched(true, None, None, "하"),
        (Some("하".to_string()), None)
    );
    // 조합이 없으면 None 유지, 수식키 단독(미소비)도 None 유지
    assert_eq!(echo_preedit_if_untouched(true, None, None, ""), (None, None));
    assert_eq!(echo_preedit_if_untouched(false, None, None, "하"), (None, None));
    // 엔진이 이미 preedit/commit 을 채웠으면 건드리지 않는다(BS 로 비운 "" 포함)
    assert_eq!(
        echo_preedit_if_untouched(true, Some(String::new()), None, "하"),
        (Some(String::new()), None)
    );
    assert_eq!(
        echo_preedit_if_untouched(true, None, Some("가".into()), "나"),
        (None, Some("가".into()))
    );
}

/// `ignore_key_repeat` 억제 판정: aware 비트 우선(REPEAT 유무로 결정),
/// unaware 는 inferred 폴백, 대상은 토글키 또는 (한글모드 문자키)뿐, off 면 항상 통과.
#[test]
fn should_suppress_repeat_matrix() {
    const AWARE: u32 = UNIM_REPEAT_AWARE_MASK;
    const REPEAT: u32 = UNIM_KEY_REPEAT_MASK;

    // ① config off → 무엇이든 억제 안 함.
    assert!(!should_suppress_repeat(false, AWARE | REPEAT, true, RepeatKeyKind::Toggle, true));
    // ② aware + repeat + 토글키 → 억제.
    assert!(should_suppress_repeat(true, AWARE | REPEAT, false, RepeatKeyKind::Toggle, false));
    // ③ aware + repeat + 한글모드 문자키 → 억제.
    assert!(should_suppress_repeat(true, AWARE | REPEAT, false, RepeatKeyKind::Char, true));
    // ④ aware + repeat + 영문모드 문자키 → 통과.
    assert!(!should_suppress_repeat(true, AWARE | REPEAT, false, RepeatKeyKind::Char, false));
    // ⑤ aware 만(REPEAT 비트 없음) → 폴백 무시, is_repeat=false 로 통과.
    assert!(!should_suppress_repeat(true, AWARE, true, RepeatKeyKind::Toggle, true));
    // ⑥ unaware(AWARE 비트 없음) + inferred + 한글 문자키 → 폴백 억제.
    assert!(should_suppress_repeat(true, 0, true, RepeatKeyKind::Char, true));
    // ⑦ 편집키(비문자·비토글) 반복 → 통과.
    assert!(!should_suppress_repeat(true, AWARE | REPEAT, true, RepeatKeyKind::Other, false));
    // ⑧ 토글키이면서 문자키면 토글키로 본다(영문 모드에서도 억제).
    assert!(should_suppress_repeat(true, AWARE | REPEAT, false, RepeatKeyKind::of(true, true), false));
    assert!(matches!(RepeatKeyKind::of(false, true), RepeatKeyKind::Char));
    assert!(matches!(RepeatKeyKind::of(false, false), RepeatKeyKind::Other));
}

/// 음성 단축키 반복 판정: aware 는 비트가 결정(추정 무시), unaware 는 추정값.
#[test]
fn voice_key_repeat_aware_bit_wins_unaware_uses_inference() {
    const AWARE: u32 = UNIM_REPEAT_AWARE_MASK;
    const REPEAT: u32 = UNIM_KEY_REPEAT_MASK;
    assert!(voice_key_is_repeat(AWARE | REPEAT, false));
    assert!(!voice_key_is_repeat(AWARE, true));
    assert!(!voice_key_is_repeat(0, false));
    assert!(voice_key_is_repeat(0, true));
}

/// 홀드의 첫 반복은 500ms 이상 뒤에 온다 — 음성 창(1초)은 잡고 80ms 창은 놓친다.
#[test]
fn voice_repeat_window_covers_first_repeat_delay() {
    let t0 = Instant::now();
    let last = (28u32, t0);
    let first_repeat = t0 + Duration::from_millis(660);
    assert!(infer_repeat_within(Some(&last), 28, first_repeat, VOICE_REPEAT_INFER_WINDOW));
    assert!(!infer_repeat_fallback(Some(&last), 28, first_repeat));
    // 다른 키·창 밖은 새 눌림.
    assert!(!infer_repeat_within(Some(&last), 29, first_repeat, VOICE_REPEAT_INFER_WINDOW));
    let later = t0 + Duration::from_millis(1500);
    assert!(!infer_repeat_within(Some(&last), 28, later, VOICE_REPEAT_INFER_WINDOW));
}

#[test]
fn reverse_delete_guarded_in_word_mode() {
    // word 라이브 조합(replace_composition=true): 문서에 확정문이 없으므로
    // 삭제를 0으로 강제해 조합 이전 텍스트의 오삭제(P0 데이터 손실)를 막는다.
    assert_eq!(effective_reverse_delete(true, 5), 0);
    assert_eq!(effective_reverse_delete(true, 1), 0);
    assert_eq!(effective_reverse_delete(true, 0), 0);
}

#[test]
fn reverse_delete_passthrough_in_syllable_mode() {
    // 음절 모드(replace_composition=false): 확정 텍스트가 실존하므로
    // real_delete 를 그대로 통과 — 기존 경로와 바이트 동일.
    assert_eq!(effective_reverse_delete(false, 5), 5);
    assert_eq!(effective_reverse_delete(false, 1), 1);
    assert_eq!(effective_reverse_delete(false, 0), 0);
}

#[test]
fn undo_delete_guarded_for_live_word_composition() {
    // 순방향 word(corrected 가 라이브 조합): 문서 확정분이 없으므로 삭제 0으로
    // 강제 — Ctrl+Z 가 조합 이전 문서 텍스트를 오삭제(P0)하지 않는다.
    assert_eq!(undo_delete_chars(true, "안녕"), 0);
    assert_eq!(undo_delete_chars(true, ""), 0);
    // 음절 순방향·역방향(corrected 가 실제 확정문): corrected 글자 수 그대로 삭제.
    assert_eq!(undo_delete_chars(false, "안녕"), 2);
    assert_eq!(undo_delete_chars(false, "hello"), 5);
    assert_eq!(undo_delete_chars(false, ""), 0);
}

#[test]
fn word_gate_verdict_maps_each_reason() {
    use WordGateVerdict::*;
    // 음절 설정 — 사유는 SyllableConfigured(다른 강등보다 우선 표기).
    assert_eq!(wgv(CommitUnit::Syllable, "gedit:1", "gedit", &[], false), SyllableConfigured);
    // 모아치기 활성(Word) — ChordActive.
    assert_eq!(wgv(CommitUnit::Word, "gedit:1", "gedit", &[], true), ChordActive);
    // 프런트 제외: XIM FocusIn 접두.
    assert_eq!(wgv(CommitUnit::Word, "xim-win-0x1a3", "xim-win-0x1a3", &[], false), FrontendExcluded);
    // 프런트 제외: ibus 접두.
    assert_eq!(wgv(CommitUnit::Word, "ibus-firefox-3", "ibus-firefox-3", &[], false), FrontendExcluded);
    // 터미널(reverse-DNS 변형) — TerminalDenied.
    assert_eq!(
        wgv(CommitUnit::Word, "com.mitchellh.ghostty:1", "com.mitchellh.ghostty", &[], false),
        TerminalDenied
    );
    // Smart + 화이트리스트 미포함 — NotInWordModeApps.
    assert_eq!(wgv(CommitUnit::Smart, "gedit:1", "gedit", &[], false), NotInWordModeApps);
    // 일반 앱 Word — Allowed.
    assert_eq!(wgv(CommitUnit::Word, "gedit:19", "gedit", &[], false), Allowed);
    // Smart + 화이트리스트 포함 — Allowed.
    assert_eq!(wgv(CommitUnit::Smart, "soffice:2", "soffice", &["soffice"], false), Allowed);
    // desired_word_mode 는 verdict==Allowed 위임임을 교차 검증(진리표 동치).
    assert_eq!(
        wgv(CommitUnit::Word, "gedit:19", "gedit", &[], false) == Allowed,
        dwm(CommitUnit::Word, "gedit:19", "gedit", &[], false)
    );
    assert_eq!(
        wgv(CommitUnit::Word, "com.mitchellh.ghostty:1", "com.mitchellh.ghostty", &[], false)
            == Allowed,
        dwm(CommitUnit::Word, "com.mitchellh.ghostty:1", "com.mitchellh.ghostty", &[], false)
    );
}

#[test]
fn find_retrigger_layouts_requires_threshold_met() {
    // 플래그 없으면 매칭 안 됨
    let list = vec![mk_rc(Direction::Reverse, false, false)];
    assert_eq!(
        find_retrigger_layouts(&list, "speed", Direction::Reverse),
        None
    );

    // 역방향: switch만 세팅되어도 매칭 → 레이아웃 반환
    let list = vec![mk_rc(Direction::Reverse, false, true)];
    assert_eq!(
        find_retrigger_layouts(&list, "speed", Direction::Reverse),
        Some(("ko_3bul390".to_string(), "qwerty".to_string()))
    );

    // 순방향: switch만 세팅 → AND 미달 → 매칭 안 됨
    let list = vec![mk_rc(Direction::Forward, false, true)];
    assert_eq!(
        find_retrigger_layouts(&list, "speed", Direction::Forward),
        None
    );

    // 순방향: BS + switch 모두 → 매칭
    let list = vec![mk_rc(Direction::Forward, true, true)];
    assert!(find_retrigger_layouts(&list, "speed", Direction::Forward).is_some());
}

#[test]
fn observe_rollback_event_sets_flags_only() {
    // 회귀 테스트: observation은 플래그만 세팅, blacklist에는 영향 없음.
    let mut recent: HashMap<u32, Vec<RecentCorrection>> = HashMap::new();
    recent.insert(9, vec![mk_rc(Direction::Reverse, false, false)]);

    observe_rollback_event(&mut recent, 9, false, true);
    let list = recent.get(&9).unwrap();
    assert_eq!(list.len(), 1, "관찰은 엔트리를 제거하지 않는다");
    assert!(!list[0].erasure_observed);
    assert!(list[0].mode_switch_observed);

    observe_rollback_event(&mut recent, 9, true, false);
    let list = recent.get(&9).unwrap();
    assert!(list[0].erasure_observed);
    assert!(list[0].mode_switch_observed);
}

// 주의: 재트리거 등록 경로의 end-to-end 테스트는 작성하지 않는다.
// 성공 시 `Blacklist::save_to_default_path()`가 실제 사용자
// `~/.config/unim/typefix-blacklist.json`을 덮어써 기존 엔트리를 파괴하기 때문이다.
// 로직은 `rollback_threshold_met` + `find_retrigger_layouts` + `observe_rollback_event`의
// 순수 함수 검증으로 충분히 커버된다.

// === 한자 단어 배선 (HANJA_WORD_SPEC §2.7·§2.8·§4.1) ===

/// 두벌식 "대한민국" 11키 (e o g k s a l s r n r).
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

/// 음절 모드로 "대한민국" 을 치고 확정분("대한민")을 데몬처럼 배출한 뒤 한자키(F9).
fn daemon_engine_in_word_popup(config: &Config) -> InputEngine {
    let m = ModifierState::default();
    let mut e = new_daemon_engine(config, "gtk4-test");
    e.set_input_category(unim::config::InputCategory::Korean);
    for k in DAEHANMINGUK {
        e.press_key(k, m, config);
    }
    assert_eq!(drain_commit(&mut e).as_deref(), Some("대한민"));
    assert_eq!(e.preedit_str(), "국");
    e.press_key(KeyCode::F9, m, config);
    e.take_popup_action();
    e
}

/// 컨텍스트 파괴 시 `HidePopup` 판정 — 한자 팝업이 열려 있으면 true, 평소 타이핑은 false
/// (열려 있지 않은데 내면 경로 무관 구독자가 다른 앱의 팝업까지 닫는다).
#[test]
fn popup_open_tracks_hanja_popup() {
    let config = Config::default();
    let mut idle = new_daemon_engine(&config, "gtk4-test");
    idle.set_input_category(unim::config::InputCategory::Korean);
    idle.press_key(KeyCode::R, ModifierState::default(), &config);
    assert!(!popup_open(&idle), "조합 중이라도 팝업이 없으면 false");
    let e = daemon_engine_in_word_popup(&config);
    assert!(popup_open(&e));
}

#[test]
fn client_tag_mapping_and_reset_carry() {
    assert_eq!(client_tag_from_frontend("GTK3"), "gtk3");
    assert_eq!(client_tag_from_frontend("GTK4"), "gtk4");
    assert_eq!(client_tag_from_frontend("Qt5"), "qt5");
    assert_eq!(client_tag_from_frontend("Qt6"), "qt6");
    assert_eq!(client_tag_from_frontend("GNOME"), "gnome");
    assert_eq!(client_tag_from_frontend("XIM"), "xim");
    assert_eq!(client_tag_from_frontend("Wayland"), "wayland");
    assert_eq!(client_tag_from_frontend("Unknown"), "unknown");
    assert_eq!(client_tag_from_window_id("ibus-firefox-3"), "ibus");
    assert_eq!(client_tag_from_window_id("gtk4-test"), "unknown");

    // Reset/FocusOut 재생성 경로(reset_engine_and_capture_commit)가 꼬리표를 잃지 않는다.
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_client_tag("qt6");
    let _ = reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
    assert_eq!(e.client_tag(), "qt6");
    let ibus = new_daemon_engine(&config, "ibus-firefox-3");
    assert_eq!(ibus.client_tag(), "ibus");
}

/// R10 — FocusOut/Reset 재생성 전에 판정 보류가 취소된다. 보류가 사라지면 타이머가 깨워도 `Idle`.
#[test]
fn reset_cancels_deferred_hanja_and_due_is_idle() {
    use unim::input_engine::{
        SURROUNDING_CAP_POINTER_HINTS, SURROUNDING_CAP_REPLACE, SURROUNDING_HINT_POINTER_PLAIN,
    };
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "w");
    e.set_surrounding_word_caps(SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_POINTER_HINTS);
    e.set_now_ms(mono_ms());
    e.set_surrounding_text("국어교육".to_string(), 4, 4);
    e.surrounding_hint(SURROUNDING_HINT_POINTER_PLAIN, 0, 0); // 낡음
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert!(e.deferred_hanja_deadline().is_some(), "낡음 → 보류");
    // 기한 전이면 타이머는 같은 기한으로 계속 대기를 요청한다.
    assert!(matches!(defer_due(&mut e), DeferOutcome::Wait { .. }));
    let _ = reset_engine_and_capture_commit(&mut e, &config, true, false, "w");
    assert!(e.deferred_hanja_deadline().is_none());
    assert!(matches!(defer_due(&mut e), DeferOutcome::Idle));
}

/// FocusOut/Reset 재생성 전 캡처는 팝업 진입 당시 preedit("국")만 되돌린다 —
/// target("대한민국")을 재커밋하면 이미 앱에 있는 "대한민" 이 중복된다(§2.7 원칙).
#[test]
fn reset_capture_recommits_only_preedit_for_word_target() {
    let config = Config::default();
    let mut e = daemon_engine_in_word_popup(&config);
    let captured = reset_engine_and_capture_commit(&mut e, &config, false, false, "gtk4-test");
    assert_eq!(captured.as_deref(), Some("국"));
    assert!(!e.is_hanja_mode());
}

/// 재생성(Reset/FocusOut) 뒤에도 비밀번호 칸 판정이 유지된다 — 프런트는 리셋 뒤
/// 목적을 재전송하지 않으므로, 잃으면 클릭 한 번에 ATF 게이트·영문 강제가 풀린다.
/// 칸을 벗어나면 영문 강제 이전 모드(한국어)로 복구돼야 한다.
#[test]
fn reset_engine_keeps_password_purpose_and_saved_mode() {
    use unim::config::{ContentPurpose, InputCategory};
    let config = Config::default();
    for preserve_mode in [true, false] {
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_input_category(InputCategory::Korean);
        e.set_content_purpose(ContentPurpose::Password);
        assert_eq!(e.input_category(), InputCategory::English);
        let _ = reset_engine_and_capture_commit(&mut e, &config, preserve_mode, false, "gtk4-test");
        assert_eq!(e.content_purpose(), ContentPurpose::Password, "preserve={preserve_mode}");
        assert_eq!(e.input_category(), InputCategory::English, "preserve={preserve_mode}");
        if preserve_mode {
            e.set_content_purpose(ContentPurpose::Normal);
            assert_eq!(e.input_category(), InputCategory::Korean);
        }
    }
}

/// `IBus` 호환 컨텍스트는 교체 채널(`auto_typefix`)을 소비하지 않으므로 능력을 끈다 —
/// target 은 preedit("국")만, 교체 페이로드 없음(단음절 commit 으로 확정).
#[test]
fn ibus_context_engine_disables_hanja_word_replacement() {
    let config = Config::default();
    let m = ModifierState::default();
    let mut e = new_daemon_engine(&config, "ibus-firefox-3");
    e.set_input_category(unim::config::InputCategory::Korean);
    for k in DAEHANMINGUK {
        e.press_key(k, m, &config);
    }
    assert_eq!(drain_commit(&mut e).as_deref(), Some("대한민"));
    e.press_key(KeyCode::F9, m, &config);
    assert!(e.is_hanja_mode());
    assert_eq!(e.get_hanja_target(), "국");
    assert!(e.take_hanja_replacement().is_none());
    // 재생성 경로(FocusOut/Reset)도 같은 판정을 따른다.
    let _ = reset_engine_and_capture_commit(&mut e, &config, false, false, "ibus-ctx-3");
    e.set_input_category(unim::config::InputCategory::Korean);
    for k in DAEHANMINGUK {
        e.press_key(k, m, &config);
    }
    let _ = drain_commit(&mut e);
    e.press_key(KeyCode::F9, m, &config);
    assert_eq!(e.get_hanja_target(), "국");
}

/// 팝업 중 비밀번호 목적 도착 → 팝업을 재커밋 없이 닫고 true(서비스가 `HidePopup` 발행).
/// 이미 비번이면 멱등(false), 없는 컨텍스트도 false.
#[test]
fn apply_content_type_password_closes_popup_without_recommit() {
    let config = Config::default();
    let mut contexts = HashMap::new();
    contexts.insert(7, daemon_engine_in_word_popup(&config));
    let mut kb = HashMap::new();
    let mut undo = HashMap::new();
    let mut recent = HashMap::new();
    let pw = ContentPurpose::Password as u32;

    assert!(apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 7, pw));
    let e = contexts.get_mut(&7).unwrap();
    assert!(!e.is_hanja_mode());
    assert_eq!(drain_commit(e), None, "비번 필드에 원문 재커밋 금지");
    assert_eq!(e.preedit_str(), "");
    assert!(e.take_popup_action().is_none(), "HidePopup 은 응답으로 이미 드레인");

    assert!(!apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 7, pw));
    assert!(!apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 99, pw));
}

// ───────────── 상황 알림 허브 (NOTIFY_SPEC §2.2·§3.2) ─────────────

fn hub_with(cap: usize) -> (NotifyHub, mpsc::Receiver<NotifyOut>) {
    let (tx, rx) = mpsc::channel(cap);
    let hub = NotifyHub {
        tx,
        gate: NotifyGate::new(),
        auto_lang: Lang::Ko,
    };
    (hub, rx)
}

fn cfg_with_events(events: &[&str]) -> Config {
    let mut c = Config::default();
    c.engine.notify.events = events.iter().map(std::string::ToString::to_string).collect();
    c
}

fn kinds(rx: &mut mpsc::Receiver<NotifyOut>) -> Vec<&'static str> {
    let mut v = Vec::new();
    while let Ok(o) = rx.try_recv() {
        v.push(o.kind);
    }
    v
}

#[test]
fn purpose_transition_event_only_on_block_state_change() {
    use ContentPurpose::*;
    let kind = |p, n| purpose_transition_event(p, n, 1, true).map(|e| e.kind.as_str());
    assert_eq!(kind(Normal, Password), Some("password_enter"));
    assert_eq!(kind(Normal, Pin), Some("password_enter"));
    assert_eq!(kind(Password, Normal), Some("password_leave"));
    assert_eq!(kind(Pin, Normal), Some("password_leave"));
    // 차단 상태 불변: 같은 목적 재설정·차단↔차단·비차단↔비차단은 전이가 아니다
    assert_eq!(kind(Password, Password), None);
    assert_eq!(kind(Password, Pin), None);
    assert_eq!(kind(Normal, Normal), None);
}

#[test]
fn hub_unfocused_content_type_never_notifies_but_focus_in_does() {
    use ContentPurpose::*;

    let (mut hub, mut rx) = hub_with(8);
    let cfg = cfg_with_events(&["password_enter", "password_leave"]);
    // GTK: 포커스 없는 비밀번호 위젯이 미리 목적을 보냄 → 알림 없음
    hub.on_content_type_unfocused(9, Some(Normal), Some(Password));
    assert_eq!(kinds(&mut rx), [] as [&str; 0]);
    // 실제로 그 칸에 포커스가 오면 진입 알림 1회
    hub.on_focus_change(&cfg, Some((3, Normal)), 9, Password);
    assert_eq!(kinds(&mut rx), vec!["password_enter"]);
    // 일반 칸으로 옮기면 떠난 칸(9)의 leave — 진입 기록이 9 번 키라 나간다
    hub.on_focus_change(&cfg, Some((9, Password)), 3, Normal);
    assert_eq!(kinds(&mut rx), vec!["password_leave"]);
    // 같은 칸 재진입은 10분 안엔 침묵
    hub.on_focus_change(&cfg, Some((3, Normal)), 9, Password);
    assert_eq!(kinds(&mut rx), [] as [&str; 0]);
}

#[test]
fn hub_password_enter_once_then_leave_after_filtered_record() {
    use ContentPurpose::*;

    let (mut hub, mut rx) = hub_with(8);
    let cfg = cfg_with_events(&["password_enter", "password_leave"]);
    hub.on_content_type(&cfg, 5, Some(Normal), Some(Password));
    assert_eq!(kinds(&mut rx), vec!["password_enter"]);
    // 같은 칸에서 다시 전이해도(10분 안) 진입 알림은 1회뿐
    hub.on_content_type(&cfg, 5, Some(Password), Some(Normal));
    assert_eq!(kinds(&mut rx), vec!["password_leave"]);
    hub.on_content_type(&cfg, 5, Some(Normal), Some(Password));
    assert!(kinds(&mut rx).is_empty(), "같은 칸 재진입은 10분 안엔 침묵");
}

#[test]
fn hub_password_transition_recorded_even_when_enter_filtered_out() {
    use ContentPurpose::*;

    // events 에 password_enter 가 없어도 진입 시각은 기록돼 leave 가 나간다(규칙 4·5)
    let (mut hub, mut rx) = hub_with(8);
    let cfg = cfg_with_events(&["password_leave"]);
    hub.on_content_type(&cfg, 5, Some(Normal), Some(Password));
    assert_eq!(kinds(&mut rx), [] as [&str; 0]);
    hub.on_content_type(&cfg, 5, Some(Password), Some(Normal));
    assert_eq!(kinds(&mut rx), vec!["password_leave"]);
}

#[test]
fn hub_destroy_context_clears_password_record() {
    use ContentPurpose::*;

    let (mut hub, mut rx) = hub_with(8);
    let cfg = cfg_with_events(&["password_enter", "password_leave"]);
    hub.on_content_type(&cfg, 9, Some(Normal), Some(Password));
    assert_eq!(kinds(&mut rx), vec!["password_enter"]);
    // 컨텍스트 파괴 → 진입 기록이 사라져 이후 leave 는 "들어온 적 없는 칸" 이라 침묵
    hub.gate.on_destroy(9);
    hub.on_content_type(&cfg, 9, Some(Password), Some(Normal));
    assert!(kinds(&mut rx).is_empty(), "파괴 뒤엔 진입 기록이 없어 leave 미발화");
}

#[test]
fn hub_content_type_ignores_missing_context() {
    let (mut hub, mut rx) = hub_with(8);
    let cfg = Config::default();
    hub.on_content_type(&cfg, 1, None, None);
    hub.on_content_type(&cfg, 1, Some(ContentPurpose::Normal), None);
    assert_eq!(kinds(&mut rx), [] as [&str; 0]);
}

#[test]
fn hub_dispatch_never_blocks_when_channel_full() {
    // 용량 1 채널에 2건 — 두 번째는 폐기되고 워커는 멈추지 않는다(try_send)
    let (mut hub, mut rx) = hub_with(1);
    let cfg = cfg_with_events(&["mode_changed"]);
    let evs = vec![
        NotifyEvent::mode_changed(1, true),
        NotifyEvent::mode_changed(1, false),
    ];
    hub.dispatch(evs, ContentPurpose::Normal, &cfg);
    assert_eq!(kinds(&mut rx).len(), 1);
}

#[test]
fn hub_dispatch_closed_channel_is_harmless() {
    let (mut hub, rx) = hub_with(1);
    drop(rx);
    let cfg = cfg_with_events(&["mode_changed"]);
    hub.dispatch(vec![NotifyEvent::mode_changed(1, true)], ContentPurpose::Normal, &cfg);
}

#[test]
fn hub_dispatch_disabled_sends_nothing_and_password_discards_text() {
    let (mut hub, mut rx) = hub_with(8);
    let mut cfg = cfg_with_events(&["atf_corrected", "atf_suppressed"]);
    // 비밀번호 상태에서는 텍스트 종류 폐기(§2.3 대책 3)
    hub.dispatch(
        vec![NotifyEvent::atf_suppressed(1, "secret")],
        ContentPurpose::Password,
        &cfg,
    );
    assert_eq!(kinds(&mut rx), [] as [&str; 0]);
    cfg.engine.notify.enabled = false;
    hub.dispatch(
        vec![NotifyEvent::atf_suppressed(2, "word")],
        ContentPurpose::Normal,
        &cfg,
    );
    assert_eq!(kinds(&mut rx), [] as [&str; 0]);
}

/// 한/영 전환 차단은 엔진 getter 로 읽는다 — 워커가 `press_key` 직후 읽는 계약 확인.
#[test]
fn last_toggle_blocked_read_right_after_press_key_in_password_field() {
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_content_purpose(ContentPurpose::Password);
    let m = ModifierState::default();
    let toggle = KeyCode::from_evdev_keycode(100); // 오른쪽 Alt (한/영 기본 키)
    assert!(e.is_toggle_key(toggle), "기본 설정에서 이 키가 한/영 토글이어야 한다");
    e.press_key(toggle, m, &config);
    assert!(e.last_toggle_blocked());
    e.press_key(KeyCode::A, m, &config);
    assert!(!e.last_toggle_blocked(), "다음 키에서 false 로 리셋");
}

// === 대상③ 커서 주변 단어 배선 (HANJA_WORD_SPEC v1.6 §2.4b·§4.6) ===

/// 엔진 재생성(FocusOut/Reset)은 대상③ 능력·낡음·선택 표시를 이월한다 — 능력을 잃으면
/// 대상③ 이 조용히 꺼지고, 낡음을 잃으면 문서가 바뀐 뒤에도 대상③ 이 열린다.
#[test]
fn reset_engine_carries_surrounding_word_state() {
    use unim::input_engine::{
        SURROUNDING_CAP_REPLACE, SURROUNDING_CAP_SELECTION_RELIABLE,
        SURROUNDING_HINT_POINTER_SELECT,
    };
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "gtk4-test");
    let caps = SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_SELECTION_RELIABLE;
    e.set_surrounding_word_caps(caps);
    e.set_surrounding_text("국어교육".to_string(), 4, 4);
    assert!(!e.surrounding_stale());
    e.surrounding_hint(SURROUNDING_HINT_POINTER_SELECT, 0, 0);
    assert!(e.surrounding_stale() && e.selection_possible());

    reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
    assert_eq!(e.surrounding_word_caps(), caps);
    assert!(e.surrounding_stale());
    assert!(e.selection_possible());

    // 재커밋 텍스트가 있으면(조합 중 Reset) 낡음으로 표시한다.
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_surrounding_word_caps(caps);
    e.set_input_category(unim::config::InputCategory::Korean);
    for k in [KeyCode::R, KeyCode::N, KeyCode::R] {
        e.press_key(k, ModifierState::default(), &config);
    }
    e.set_surrounding_text("국어교육".to_string(), 4, 4);
    assert!(!e.surrounding_stale());
    let captured = reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
    assert_eq!(captured.as_deref(), Some("국"));
    assert!(e.surrounding_stale());
}

/// 대상③ 마우스 확정(`SelectHanja`)은 `ReplaceSurrounding` 결과(앞 a·뒤 b·expect)로 나가고
/// 교체 채널로 취급된다(키스트로크 버퍼 폐기 대상).
#[test]
fn select_hanja_surrounding_word_outcome_is_replace_surrounding() {
    use crate::service::{ReplaceSurrounding, SelectHanjaOutcome};
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_surrounding_word_caps(0x3);
    e.set_surrounding_text("국어교육".to_string(), 2, 2);
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    e.take_popup_action();
    assert_eq!(e.surrounding_word_span(), Some((2, 2)));

    let (outcome, replaced) = select_hanja_outcome(&mut e, 0);
    assert!(replaced);
    assert_eq!(
        outcome,
        SelectHanjaOutcome::ReplaceSurrounding(ReplaceSurrounding {
            delete_before: 2,
            delete_after: 2,
            commit_text: "國語敎育".to_string(),
            expect_text: "국어교육".to_string(),
        })
    );
    assert_eq!(drain_commit(&mut e), None, "CommitText 로는 나가지 않는다");
}

/// pull 경로에서 대상③ 후보가 소진되면 `closed_popup` — 서비스가 `HidePopup` 을 낸다.
#[test]
fn get_hanja_candidates_reports_closed_popup_on_exhaust() {
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_surrounding_word_caps(0x3);
    e.set_surrounding_text("국어교육".to_string(), 4, 4);
    // 후보 3건(국어교육·교육·육) — 열기와 순환은 닫힘이 아니다.
    for _ in 0..3 {
        assert!(!start_hanja_pull(&mut e));
        assert!(e.is_hanja_mode());
    }
    assert!(start_hanja_pull(&mut e), "소진 호출이 팝업을 닫았다");
    assert!(!e.is_hanja_mode());
    // 대상 없음 호출(이미 닫힘)은 닫힘이 아니다.
    assert!(!start_hanja_pull(&mut e));
}

/// 한자 모드가 아닐 때 늦게 도착한 `CancelHanja` 는 이모지 팝업 상태를 지우지 않는다.
#[test]
fn late_cancel_hanja_keeps_emoji_popup() {
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "ibus-test");
    e.press_key(KeyCode::F9, ModifierState::default(), &config);
    assert!(!e.is_hanja_mode());
    assert!(e.is_emoji_popup_active());
    assert_eq!(cancel_hanja_if_active(&mut e), None);
    assert!(e.is_emoji_popup_active(), "이모지 팝업 상태가 보존된다");
}

/// 한자 모드였다면 종전처럼 정리하고 Some 을 돌려준다.
#[test]
fn cancel_hanja_if_active_cleans_hanja_mode() {
    let config = Config::default();
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_surrounding_word_caps(0x3);
    e.set_surrounding_text("국어교육".to_string(), 4, 4);
    assert!(!start_hanja_pull(&mut e));
    assert!(e.is_hanja_mode());
    assert!(cancel_hanja_if_active(&mut e).is_some());
    assert!(!e.is_hanja_mode());
}

/// `CancelHanja` RPC 가 원문을 재확정하면 그 글은 낱말 안 앞 글자다 — 이어 친 쌍자음을 풀지 않는다.
#[test]
fn cancel_hanja_recommit_counts_as_text_for_lone_double_unpack() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".into();
    config.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::On;
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_input_category(unim::config::InputCategory::Korean);
    let m = ModifierState::default();
    e.press_key(KeyCode::K, m, &config);
    e.press_key(KeyCode::F, m, &config);
    e.start_hanja_conversion();
    assert!(e.is_hanja_mode());
    assert_eq!(cancel_hanja_if_active(&mut e).as_deref(), Some("가"));
    e.clear_commit();
    for k in [KeyCode::K, KeyCode::K, KeyCode::Space] {
        e.press_key(k, m, &config);
    }
    assert_eq!(e.commit_str(), "ㄲ ", "앞 글자가 있으면 풀지 않는다");
    // 비교: 재확정이 없으면(리셋 직후) 풀어쓴다.
    let mut e = new_daemon_engine(&config, "gtk4-test");
    e.set_input_category(unim::config::InputCategory::Korean);
    e.reset();
    for k in [KeyCode::K, KeyCode::K, KeyCode::Space] {
        e.press_key(k, m, &config);
    }
    assert_eq!(e.commit_str(), "ㄱㄱ ");
}
