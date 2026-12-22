//! 상용구 엔진 시험 — 확정 글 꼬리 추적, 트리거 확장, 되돌리기.

use std::sync::Arc;

use super::test_helpers::create_test_engine;
use super::{InputEngine, SnippetReplaceKind, SnippetReplacement};
use crate::config::{Config, ContentPurpose, InputCategory};
use crate::keycode::{KeyCode, ModifierState};
use crate::snippet::{Snippet, SnippetIndex};

fn index(pairs: &[(&str, &str)]) -> Arc<SnippetIndex> {
    let v: Vec<Snippet> = pairs
        .iter()
        .map(|(a, t)| Snippet {
            abbr: a.to_string(),
            text: t.to_string(),
            created_at: 0,
            updated_at: 0,
        })
        .collect();
    Arc::new(SnippetIndex::from_snippets(&v))
}

fn engine(cat: InputCategory, pairs: &[(&str, &str)]) -> InputEngine {
    let mut e = create_test_engine();
    e.set_input_category(cat);
    e.set_snippet_index(index(pairs));
    e.set_snippet_enabled(true);
    e.set_snippet_replace_capable(true);
    e.set_snippet_register_capable(true);
    e
}

const M: ModifierState = ModifierState {
    shift: false,
    control: false,
    alt: false,
    super_key: false,
    caps_lock: false,
    num_lock: false,
};

fn shift() -> ModifierState {
    ModifierState {
        shift: true,
        ..M
    }
}

/// 키를 치고, 키마다 확정을 비워(호스트 drain 흉내) 마지막 키의 페이로드를 돌려준다.
fn press(e: &mut InputEngine, c: &Config, keys: &[KeyCode]) -> Option<SnippetReplacement> {
    let mut last = None;
    for &k in keys {
        e.press_key(k, M, c);
        last = e.take_snippet_replacement();
        e.commit_buffer.clear();
    }
    last
}

use KeyCode::*;

#[test]
fn english_abbr_expands_on_second_dot() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("addr", "서울시 종로구")]);
    assert!(press(&mut e, &c, &[A, D, D, R, Period]).is_none());
    let r = press(&mut e, &c, &[Period]).expect("확장");
    assert_eq!(r.kind, SnippetReplaceKind::Expand);
    // 문서엔 "addr." 이 있고 두 번째 '.' 은 이번 확정(호스트가 버림).
    assert_eq!(r.delete_text, "addr.");
    assert_eq!(r.delete_chars, 5);
    assert_eq!(r.insert, "서울시 종로구");
    assert_eq!(e.snippet_tail(), "서울시 종로구");
}

#[test]
fn korean_abbr_after_composition_commits() {
    // 2벌식 "주소" = w n t h, '.' 이 조합을 확정하며 "소." 를 한 번에 확정한다.
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("주소", "서울특별시")]);
    assert!(press(&mut e, &c, &[W, N, T, H, Period]).is_none());
    let r = press(&mut e, &c, &[Period]).expect("확장");
    assert_eq!(r.delete_text, "주소.");
    assert_eq!(r.insert, "서울특별시");
}

#[test]
fn needs_boundary_before_abbr() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    assert!(press(&mut e, &c, &[B, A, D, Period, Period]).is_none(), "낱말 안");
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    let r = press(&mut e, &c, &[B, Space, A, D, Period, Period]).expect("공백 뒤");
    assert_eq!(r.delete_text, "ad.");
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    assert!(press(&mut e, &c, &[Comma, A, D, Period, Period]).is_some(), "구두점 뒤");
}

#[test]
fn enter_is_line_start_but_other_passthrough_is_unknown() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[B, Enter]);
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_some(), "줄 시작");
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[B, Left]);
    assert!(
        press(&mut e, &c, &[A, D, Period, Period]).is_none(),
        "커서 이동 뒤에는 앞 글을 모른다"
    );
}

#[test]
fn backspace_edits_tail() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    // "ax" → BS → "a" → "ad.."
    let r = press(&mut e, &c, &[A, X, Backspace, D, Period, Period]).expect("확장");
    assert_eq!(r.delete_text, "ad.");
    // 꼬리 앞까지 지우면 경계를 모른다
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Backspace]);
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_none());
}

#[test]
fn ellipsis_does_not_trigger_twice() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_some());
    // 확장된 "X" 뒤에 바로 ".." 을 쳐도 "X" 는 약어(2자 이상)가 아니다.
    assert!(press(&mut e, &c, &[Period, Period]).is_none());
}

#[test]
fn undo_with_shift_backspace() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "주소")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    let r = e.press_key(Backspace, shift(), &c);
    assert!(r.consumed);
    let u = e.take_snippet_replacement().expect("되돌리기");
    assert_eq!(u.kind, SnippetReplaceKind::Undo);
    assert_eq!(u.delete_text, "주소");
    assert_eq!(u.insert, "ad..");
    assert_eq!(e.snippet_tail(), " ad..");
    // 두 번째 Shift+Backspace 는 앱으로 간다.
    let r = e.press_key(Backspace, shift(), &c);
    assert!(!r.consumed);
    assert!(e.take_snippet_replacement().is_none());
}

#[test]
fn undo_window_closes_after_other_key_but_not_shift_alone() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).unwrap();
    e.press_key(LeftShift, shift(), &c); // 수정자 단독은 창을 닫지 않는다
    assert!(e.press_key(Backspace, shift(), &c).consumed);

    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).unwrap();
    press(&mut e, &c, &[B]);
    assert!(!e.press_key(Backspace, shift(), &c).consumed);
}

#[test]
fn custom_trigger_and_undo_keys() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    assert!(e.set_snippet_trigger(";;"));
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_none());
    let mut e2 = engine(InputCategory::English, &[("ad", "X")]);
    e2.set_snippet_trigger(";;");
    assert!(press(&mut e2, &c, &[Space, A, D, Semicolon, Semicolon]).is_some());
    // 잘못된 트리거는 기본값으로
    assert!(!e.set_snippet_trigger("a."));
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_some());
    // 되돌리기 끄기
    e.set_snippet_undo_keys(&[]);
    assert!(!e.press_key(Backspace, shift(), &c).consumed);
}

#[test]
fn disabled_incapable_or_password_does_nothing() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_snippet_enabled(false);
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_none());
    assert_eq!(e.snippet_tail(), "");

    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_snippet_replace_capable(false);
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_none());

    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_content_purpose(ContentPurpose::Password);
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_none());
    assert_eq!(e.snippet_tail(), "", "비밀번호 칸에서는 꼬리를 모으지 않는다");
}

#[test]
fn ctrl_combo_and_reset_clear_tail() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A]);
    e.press_key(V, ModifierState { control: true, ..M }, &c);
    e.commit_buffer.clear();
    assert!(press(&mut e, &c, &[D, Period, Period]).is_none());

    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, Period]);
    e.reset();
    assert!(press(&mut e, &c, &[Period]).is_none());
}

#[test]
fn mode_toggle_keeps_tail() {
    // 한/영 전환은 문서를 바꾸지 않는다 — "주" 를 친 뒤 전환해 "ab" 를 쳐도 이어진다.
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("ab", "X")]);
    press(&mut e, &c, &[Space]);
    e.set_input_category(InputCategory::English);
    assert!(press(&mut e, &c, &[A, B, Period, Period]).is_some());
}

#[test]
fn tail_is_capped() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    for _ in 0..200 {
        press(&mut e, &c, &[B]);
    }
    assert_eq!(e.snippet_tail().chars().count(), super::SNIPPET_TAIL_CAP);
    // 상한에서 잘린 앞 글자가 'b'(경계 아님)이므로 "bbb…ad.." 는 여전히 낱말 안
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_none());
    press(&mut e, &c, &[Space]);
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_some());
}

#[test]
fn jamo_abbr_types_as_registered() {
    // 2벌식 R T → 'ㄱ' 'ㅅ'. 겹받침 'ㄳ' 으로 합쳐지면 약어 "ㄱㅅ" 은 맞지 않는다.
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("ㄱㅅ", "감사합니다"), ("ㄳ", "겹")]);
    let r = press(&mut e, &c, &[Space, R, T, Period, Period]);
    let r = r.expect("자모 약어 확장");
    // 2026-12-20 실측: 2벌식 표준은 'ㄱ' 'ㅅ' 을 따로 확정한다.
    assert_eq!(r.delete_text, "ㄱㅅ.");
    assert_eq!(r.insert, "감사합니다");
}

#[test]
fn external_flush_on_mode_switch_feeds_tail() {
    // 한글 조합 "가" 중에 호스트가 한/영을 바꾸면(flush) 문서에 "가" 가 들어간다.
    // 꼬리가 이를 모르면 "가ad.." 를 경계 뒤 "ad" 로 오인한다.
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("ad", "X")]);
    press(&mut e, &c, &[Space, R, K]);
    e.set_input_category(InputCategory::English);
    e.commit_buffer.clear();
    assert_eq!(e.snippet_tail(), " 가");
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_none());
}

#[test]
fn toggle_inside_press_key_is_not_double_counted() {
    // 토글 키가 키 안에서 set_input_category 를 불러도 flush 글은 한 번만 붙는다.
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("ad", "X")]);
    press(&mut e, &c, &[Space, R, K]);
    let k = *e.toggle_keys.first().expect("기본 전환키");
    e.press_key(k, M, &c);
    e.commit_buffer.clear();
    assert_eq!(e.input_category(), InputCategory::English, "전환됨");
    assert_eq!(e.snippet_tail(), " 가");
}

#[test]
fn surrounding_decides_boundary_after_reset() {
    let c = Config::default();
    // 앱이 커서 앞 글자로 공백을 알려 줬다 → 경계
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.reset();
    e.set_surrounding_text("hello ".into(), 6, 6);
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_some());
    // 커서 앞이 글자 → 낱말 안
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.reset();
    e.set_surrounding_text("hello".into(), 5, 5);
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_none());
    // 칸 맨 앞 → 경계
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.reset();
    e.set_surrounding_text(String::new(), 0, 0);
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_some());
    // surrounding 없음 → 모름(확장 안 함)
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.reset();
    assert!(press(&mut e, &c, &[A, D, Period, Period]).is_none());
}

#[test]
fn undo_restores_start_boundary() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    // 새 엔진: 꼬리 맨 앞이 경계
    press(&mut e, &c, &[A, D, Period, Period]).expect("확장");
    assert!(e.press_key(Backspace, shift(), &c).consumed);
    e.take_snippet_replacement();
    // 되돌린 "ad.." 를 지우고 다시 쳐도 맨 앞 경계가 유지된다.
    press(&mut e, &c, &[Backspace, Backspace]);
    assert!(press(&mut e, &c, &[Period, Period]).is_some());
}

#[test]
fn register_hotkey_carries_selection() {
    let c = Config::default();
    let ctrl_shift = ModifierState { control: true, shift: true, ..M };
    let mut e = engine(InputCategory::English, &[]);
    e.set_surrounding_text("내 주소는 서울".into(), 2, 4);
    assert!(e.press_key(F8, ctrl_shift, &c).consumed);
    assert_eq!(e.take_snippet_register().as_deref(), Some("주소"));
    // 선택 없음
    e.set_surrounding_text("abc".into(), 3, 3);
    assert!(e.press_key(F8, ctrl_shift, &c).consumed);
    assert_eq!(e.take_snippet_register().as_deref(), Some(""));
    // 비밀번호 칸: 앱으로
    e.set_content_purpose(ContentPurpose::Password);
    assert!(!e.press_key(F8, ctrl_shift, &c).consumed);
    assert!(e.take_snippet_register().is_none());
    // config 에서 끄면 소비하지 않는다
    let mut off = Config::default();
    off.engine.snippet.enabled = false;
    let mut e = engine(InputCategory::English, &[]);
    e.set_snippet_config(&off);
    assert!(!e.press_key(F8, ctrl_shift, &off).consumed);
}

#[test]
fn atf_is_blocked_while_typing_registered_abbr() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("gksr", "X")]);
    press(&mut e, &c, &[Space, G, K]);
    assert!(e.snippet_blocks_atf(), "약어 앞부분");
    press(&mut e, &c, &[S, R]);
    assert!(e.snippet_blocks_atf());
    press(&mut e, &c, &[Q]);
    assert!(!e.snippet_blocks_atf(), "약어에서 벗어남");
    // 한글 preedit 포함
    let mut e = engine(InputCategory::Korean, &[("주소", "X")]);
    press(&mut e, &c, &[Space, W, N, T]);
    assert!(e.snippet_blocks_atf(), "꼬리 '주' + preedit 'ㅅ'");
}

#[test]
fn config_sets_trigger_and_undo_keys() {
    let mut c = Config::default();
    c.engine.snippet.trigger = ";;".into();
    c.engine.snippet.undo_keys = vec!["Ctrl+Backspace".into()];
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_snippet_config(&c);
    assert!(press(&mut e, &c, &[Space, A, D, Semicolon, Semicolon]).is_some());
    assert!(!e.press_key(Backspace, shift(), &c).consumed);
    // 확장 상태가 위에서 닫혔으므로 다시 확장 후 Ctrl+Backspace
    assert!(press(&mut e, &c, &[Space, A, D, Semicolon, Semicolon]).is_some());
    assert!(e.press_key(Backspace, ModifierState { control: true, ..M }, &c).consumed);
}

#[test]
fn register_key_needs_capable_host_and_undo_armed_query() {
    let c = Config::default();
    let ctrl_shift = ModifierState { control: true, shift: true, ..M };
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_snippet_register_capable(false);
    assert!(!e.is_snippet_register_key(F8, ctrl_shift));
    assert!(!e.press_key(F8, ctrl_shift, &c).consumed);
    assert!(!e.is_snippet_undo_armed(Backspace, shift()));
    press(&mut e, &c, &[Space, A, D, Period, Period]).unwrap();
    assert!(e.is_snippet_undo_armed(Backspace, shift()));
    assert!(!e.is_snippet_undo_armed(Backspace, M));
}

#[test]
fn atf_is_blocked_after_abbr_plus_partial_trigger() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("dkssud", "X")]);
    press(&mut e, &c, &[Space, D, K, S, S, U, D, Period]);
    assert!(e.snippet_blocks_atf(), "약어 + 트리거 첫 글자");
    // 약어가 아닌 낱말 뒤 '.' 은 막지 않는다
    let mut e = engine(InputCategory::English, &[("dkssud", "X")]);
    press(&mut e, &c, &[Space, D, K, S, Period]);
    assert!(!e.snippet_blocks_atf());
}

#[test]
fn undo_refuses_risky_text_without_document_and_checks_document_when_known() {
    let c = Config::default();
    // 대조할 문서가 없고 줄바꿈이 든 내용 — 되돌리지 않고 키를 앱으로 보낸다.
    let mut e = engine(InputCategory::English, &[("ad", "주소\n서울")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    assert!(!e.is_snippet_undo_armed(Backspace, shift()));
    let r = e.press_key(Backspace, shift(), &c);
    assert!(!r.consumed);
    assert!(e.take_snippet_replacement().is_none());

    // 앱이 알려 준 문서의 커서 앞이 넣은 글과 같으면 줄바꿈이 있어도 되돌린다.
    let mut e = engine(InputCategory::English, &[("ad", "주소\n서울")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    e.set_surrounding_text(" 주소\n서울".into(), 6, 6);
    assert!(e.is_snippet_undo_armed(Backspace, shift()));
    assert!(e.press_key(Backspace, shift(), &c).consumed);
    assert_eq!(e.take_snippet_replacement().unwrap().insert, "ad..");

    // 문서가 다르면(커서를 옮김) 거부한다.
    let mut e = engine(InputCategory::English, &[("ad", "주소")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    e.set_surrounding_text("다른 글".into(), 4, 4);
    assert!(!e.press_key(Backspace, shift(), &c).consumed);
}

#[test]
fn tail_follows_document_when_keys_bypass_the_engine() {
    let c = Config::default();
    // 프런트가 조합 없는 BackSpace 를 앱으로 바로 보냈다(엔진은 못 봄): 문서는 "." 뿐인데
    // 꼬리는 "zqd." 다. 앱이 알려 준 문서로 맞추므로 확장하지 않는다(앞 글을 지우지 않는다).
    let mut e = engine(InputCategory::English, &[("zqd", "X")]);
    press(&mut e, &c, &[Z, Q, D]);
    e.set_surrounding_text(String::new(), 0, 0);
    press(&mut e, &c, &[Period]);
    e.set_surrounding_text(".".into(), 1, 1);
    let r = press(&mut e, &c, &[Period]);
    assert!(r.is_none(), "문서에 약어가 없으면 확장하지 않는다");
    assert_eq!(e.snippet_tail(), "..");

    // 바이패스 키 힌트(BackSpace)도 꼬리에 반영한다.
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, D]);
    e.surrounding_hint(crate::input_engine::types::SURROUNDING_HINT_KEY, 0xff08, 0);
    assert_eq!(e.snippet_tail(), " ad");
    assert!(press(&mut e, &c, &[Period, Period]).is_some());
}

#[test]
fn undo_refused_while_document_has_selection() {
    let c = Config::default();
    // 확장 뒤 앞 글을 선택했다: 지우기가 선택을 먼저 지우므로 되돌리지 않는다.
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    e.set_surrounding_text(" X".into(), 0, 2);
    assert!(!e.is_snippet_undo_armed(Backspace, shift()));
    assert!(!e.press_key(Backspace, shift(), &c).consumed);
    assert!(e.take_snippet_replacement().is_none());

    // 커서 앞 글이 넣은 글보다 짧다(앞부분을 지웠다) — 거부한다.
    let mut e = engine(InputCategory::English, &[("ad", "XYZ")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    e.set_surrounding_text("Z".into(), 1, 1);
    assert!(!e.press_key(Backspace, shift(), &c).consumed);
}

#[test]
fn moved_cursor_rechecks_boundary_before_abbr() {
    let c = Config::default();
    // 칸 맨 앞에서 `ad` 를 친 뒤 `bad` 끝으로 커서를 옮겼다 — 꼬리 글은 같아도 앞 글자가 `b` 다.
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_surrounding_text(String::new(), 0, 0);
    press(&mut e, &c, &[A, D]);
    e.set_surrounding_text("ad\nbad".into(), 6, 6);
    assert!(press(&mut e, &c, &[Period, Period]).is_none(), "`bad` 의 `ad` 는 펼치지 않는다");

    // 경계 뒤로 옮겼으면 펼친다.
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    e.set_surrounding_text(String::new(), 0, 0);
    press(&mut e, &c, &[A, D]);
    e.set_surrounding_text("b ad".into(), 4, 4);
    assert!(press(&mut e, &c, &[Period, Period]).is_some());
}

#[test]
fn password_field_drops_tail_and_undo() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, Period, Period]).expect("확장");
    e.set_content_purpose(ContentPurpose::Password);
    e.set_content_purpose(ContentPurpose::Normal);
    assert_eq!(e.snippet_tail(), "");
    assert!(!e.is_snippet_undo_armed(Backspace, shift()));
}

#[test]
fn host_backspace_pops_tail() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    press(&mut e, &c, &[Space, A, D, X]);
    e.snippet_note_host_backspace();
    assert_eq!(e.snippet_tail(), " ad");
    assert!(press(&mut e, &c, &[Period, Period]).is_some());
}

/// TSF 처럼 첫 키 직전에만 커서 앞 글을 알려 주고 키마다 surrounding 을 비우는 호스트에서
/// 한글 약어를 친다. 첫 글자가 조합으로 시작하므로 경계는 조합을 시작한 키에서 정한 값을 써야 한다.
fn press_tsf_style(
    e: &mut InputEngine,
    c: &Config,
    before: &str,
    keys: &[KeyCode],
) -> Option<SnippetReplacement> {
    let n = u32::try_from(before.chars().count()).unwrap_or(u32::MAX);
    e.set_surrounding_text(before.into(), n, n);
    let mut last = None;
    for &k in keys {
        e.press_key(k, ModifierState::default(), c);
        e.set_surrounding_text(String::new(), 0, 0);
        if let Some(r) = e.take_snippet_replacement() {
            last = Some(r);
        }
    }
    last
}

#[test]
fn korean_abbr_at_field_start_keeps_boundary_through_composition() {
    use KeyCode::*;
    let c = Config::default();
    // 칸 맨 앞
    let mut e = engine(InputCategory::Korean, &[("주소", "서울")]);
    e.reset();
    let r = press_tsf_style(&mut e, &c, "", &[W, N, T, H, Period, Period]).expect("칸 맨 앞에서 확장");
    assert_eq!(r.delete_text, "주소.");
    // 공백 뒤
    let mut e = engine(InputCategory::Korean, &[("주소", "서울")]);
    e.reset();
    assert!(press_tsf_style(&mut e, &c, "가 ", &[W, N, T, H, Period, Period]).is_some());
    // 글자 뒤 — 낱말 안
    let mut e = engine(InputCategory::Korean, &[("주소", "서울")]);
    e.reset();
    assert!(press_tsf_style(&mut e, &c, "가", &[W, N, T, H, Period, Period]).is_none());
}

#[test]
fn reset_during_composition_forgets_pre_key_boundary() {
    use KeyCode::*;
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("주소", "서울")]);
    e.reset();
    e.set_surrounding_text(String::new(), 0, 0);
    e.press_key(W, ModifierState::default(), &c);
    // 조합 중 클릭 등으로 문서가 바뀌었다 — 칸 맨 앞이라는 판단은 버린다.
    e.snippet_reset();
    for k in [N, T, H, Period, Period] {
        e.press_key(k, ModifierState::default(), &c);
    }
    assert!(e.take_snippet_replacement().is_none());
}

#[test]
fn undo_after_tsf_style_expand_at_field_start() {
    use KeyCode::*;
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("학교", "학교에 다녀오겠습니다.")]);
    e.reset();
    press_tsf_style(&mut e, &c, "", &[G, K, R, R, Y, Period, Period]).expect("확장");
    let r = e.press_key(Backspace, shift(), &c);
    assert!(r.consumed, "되돌리기 소비");
}
