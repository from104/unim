//! 상용구 엔진 시험 — 확정 글 꼬리 추적, 트리거 확장, 되돌리기.

use std::sync::Arc;

use super::test_helpers::create_test_engine;
use super::types::{
    SURROUNDING_HINT_POINTER_APP, SURROUNDING_HINT_POINTER_PLAIN, SURROUNDING_HINT_POINTER_SELECT,
};
use super::{InputEngine, SnippetReplacement};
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
fn ellipsis_does_not_trigger_twice() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ad", "X")]);
    assert!(press(&mut e, &c, &[Space, A, D, Period, Period]).is_some());
    // 확장된 "X" 뒤에 바로 ".." 을 쳐도 "X" 는 약어(2자 이상)가 아니다.
    assert!(press(&mut e, &c, &[Period, Period]).is_none());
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
fn undo_after_tsf_style_expand_at_field_start() {
    use KeyCode::*;
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("학교", "학교에 다녀오겠습니다.")]);
    e.reset();
    press_tsf_style(&mut e, &c, "", &[G, K, R, R, Y, Period, Period]).expect("확장");
    let r = e.press_key(Backspace, shift(), &c);
    assert!(r.consumed, "되돌리기 소비");
}

/// 커서 앞 글을 한 번도 알려 주지 않는 앱(터미널)에서는 앞 글을 모르는 첫 낱말도 확장한다.
/// 글을 알려 주는 앱과, 앞에 낱말이 이어지는 것이 확실한 경우는 그대로 거부한다.
#[test]
fn silent_app_expands_first_word_when_context_is_unknown() {
    let c = Config::default();
    let ctrl = ModifierState { control: true, ..M };
    let silent = || {
        let mut e = engine(InputCategory::English, &[("ad", "X")]);
        e.set_snippet_trust_silent_app(true);
        e
    };
    let abbr = [A, D, Period, Period];

    // 포커스 이동·클릭, 방향키, Ctrl 조합 뒤. 지우는 것은 방금 친 글뿐이다.
    let mut e = silent();
    e.snippet_reset_after("");
    assert_eq!(press(&mut e, &c, &abbr).expect("포커스 뒤").delete_text, "ad.");
    press(&mut e, &c, &[B, Left]);
    assert!(press(&mut e, &c, &abbr).is_some(), "방향키 뒤");
    press(&mut e, &c, &[B]);
    e.press_key(C, ctrl, &c);
    assert!(press(&mut e, &c, &abbr).is_some(), "Ctrl 조합 뒤");

    // 클릭은 꼬리를 끊는다: 클릭 전 글자는 이어지지도, 다음 약어를 막지도 않는다.
    for hint in [
        SURROUNDING_HINT_POINTER_PLAIN,
        SURROUNDING_HINT_POINTER_SELECT,
        SURROUNDING_HINT_POINTER_APP,
    ] {
        let mut e = silent();
        press(&mut e, &c, &[Space, A]);
        e.surrounding_hint(hint, 0, 0);
        assert!(press(&mut e, &c, &[D, Period, Period]).is_none(), "약어 중간 클릭 {hint}");
        e.surrounding_hint(hint, 0, 0);
        assert!(press(&mut e, &c, &abbr).is_some(), "낱말 뒤 클릭 {hint}");
    }

    // 낱말 안이 확실하면 거부한다.
    let mut e = silent();
    e.snippet_reset_after("");
    assert!(press(&mut e, &c, &[B, A, D, Period, Period]).is_none(), "이어 친 낱말");
    e.snippet_reset_after("가");
    assert!(press(&mut e, &c, &abbr).is_none(), "밖에서 들어간 글 뒤");

    // 첫 글자 뒤에야 글을 알려 온 앱도 트리거 때는 알려 주는 앱으로 본다.
    let mut e = silent();
    e.snippet_reset_after("");
    press(&mut e, &c, &[A]);
    e.set_surrounding_text("ba".into(), 2, 2);
    assert!(press(&mut e, &c, &[D, Period, Period]).is_none(), "글을 알려 주는 앱");
    // 알려 준 적이 있으면 엔진 재생성(Reset)을 건너서도 기억하고, 포커스가 바뀌면 잊는다.
    let mut again = silent();
    again.restore_surrounding_word_carry(e.surrounding_word_carry());
    again.snippet_reset_after("");
    assert!(press(&mut again, &c, &abbr).is_none(), "Reset 뒤");
    again.surrounding_word_focus_in();
    again.snippet_reset_after("");
    assert!(press(&mut again, &c, &abbr).is_some(), "다른 칸");
}

/// 한글 조합 중에 친 Enter 도 줄을 끝낸다 — 다음 줄 첫 낱말을 확장한다.
#[test]
fn enter_while_composing_starts_a_line() {
    let c = Config::default();
    let mut e = engine(InputCategory::Korean, &[("주소", "X")]);
    press(&mut e, &c, &[R, K, Enter]);
    let r = press(&mut e, &c, &[W, N, T, H, Period, Period]).expect("줄 시작");
    assert_eq!(r.delete_text, "주소.");
}

/// 영문으로 친 `before` 뒤에서 `wnth` → `주소` 교정이 일어난 상태를 만들고 트리거를 친다.
fn typefix_then_trigger(before: &[KeyCode]) -> Option<SnippetReplacement> {
    use KeyCode::{Period, H, N, T, W};
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("주소", "서울")]);
    press(&mut e, &c, before);
    press(&mut e, &c, &[W, N, T, H]);
    // 호스트가 하는 교정: 엔진을 비우고 마지막 음절만 재생해 조합으로 남긴다.
    let mark = e.snippet_mark();
    e.reset();
    e.set_input_category(InputCategory::Korean);
    press(&mut e, &c, &[T, H]);
    e.snippet_follow_typefix(&mark, 4, "주");
    press(&mut e, &c, &[Period, Period])
}

#[test]
fn trigger_right_after_typefix_expands_corrected_word() {
    use KeyCode::{A, Space};
    // 앱이 커서 앞 글을 알려 주지 않아도(터미널) 교정된 낱말을 안다.
    for before in [&[][..], &[A, Space][..]] {
        let r = typefix_then_trigger(before).expect("확장");
        assert_eq!((r.delete_text.as_str(), r.insert.as_str()), ("주소.", "서울"));
    }
    // 교정된 글 앞이 낱말이면 확장하지 않는다.
    assert!(typefix_then_trigger(&[A]).is_none());
}

/// 교정이 남긴 조합("소")을 호스트가 확정한 뒤에도 낱말 전체를 안다. 앞부분("주")만 맞는 약어로
/// 확장하지 않는다.
#[test]
fn trigger_after_host_commits_typefix_preedit() {
    use KeyCode::{Period, H, N, T, W};
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("주소", "서울"), ("주", "틀림")]);
    press(&mut e, &c, &[W, N, T, H]);
    let mark = e.snippet_mark();
    e.reset();
    e.set_input_category(InputCategory::Korean);
    press(&mut e, &c, &[T, H]);
    e.snippet_follow_typefix(&mark, 4, "주");
    e.preedit_committed_by_host();
    assert_eq!((e.preedit_str(), e.snippet_tail()), ("", "주소"));
    let r = press(&mut e, &c, &[Period, Period]).expect("확장");
    assert_eq!((r.delete_text.as_str(), r.insert.as_str()), ("주소.", "서울"));
}

#[test]
fn typefix_longer_than_tail_forgets_it() {
    let c = Config::default();
    let mut e = engine(InputCategory::English, &[("ab", "x")]);
    press(&mut e, &c, &[KeyCode::B]);
    let mark = e.snippet_mark();
    e.snippet_follow_typefix(&mark, 3, "ab");
    assert_eq!(e.snippet_tail(), "");
    assert!(press(&mut e, &c, &[KeyCode::Period, KeyCode::Period]).is_none());
}

/// 순아래 두벌식 끌어오기로 고친 앞 글자를 꼬리도 따라간다(하꾜 는 확장, 옛 글 학하꾜 는 아님).
#[test]
fn vowel_pull_rewrites_the_tail() {
    use KeyCode as K;
    let mut c = Config::default();
    c.engine.korean.layout = "ko_2bul_noshift".into();
    let run = |abbr: &str, undo: bool| {
        let mut e = InputEngine::new(&c);
        e.set_input_category(InputCategory::Korean);
        e.set_snippet_index(index(&[(abbr, "본문")]));
        e.set_snippet_enabled(true);
        e.set_snippet_replace_capable(true);
        e.set_vowel_pull_retract_capable(true);
        press(&mut e, &c, &[K::G, K::K, K::R, K::R, K::Y, K::Y]);
        if undo {
            press(&mut e, &c, &[K::Backspace]);
        }
        press(&mut e, &c, &[K::Period, K::Period]).map(|r| r.delete_text)
    };
    assert_eq!(run("하꾜", false).as_deref(), Some("하꾜."));
    assert_eq!(run("학하꾜", false), None);
    assert_eq!(run("학교", true).as_deref(), Some("학교."));
}

/// 꼬리를 잃은 뒤 끌어오면 앞 글을 모른다 — 글을 알려 주지 않는 앱에서도 남은 글을 낱말 전체로 보지 않는다.
#[test]
fn vowel_pull_without_a_tail_is_not_a_word_start() {
    use KeyCode as K;
    let mut c = Config::default();
    c.engine.korean.layout = "ko_2bul_noshift".into();
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::Korean);
    e.set_snippet_index(index(&[("하꾜", "본문")]));
    e.set_snippet_enabled(true);
    e.set_snippet_replace_capable(true);
    e.set_snippet_trust_silent_app(true);
    e.set_vowel_pull_retract_capable(true);
    press(&mut e, &c, &[K::G, K::K, K::R, K::R, K::Y]);
    e.snippet_note_pointer();
    press(&mut e, &c, &[K::Y]);
    assert!(press(&mut e, &c, &[K::Period, K::Period]).is_none());
}
