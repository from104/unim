//! 상용구 TSF 쪽 **플랫폼 중립** 순수 판정.
//!
//! `key_handler`/`text_service` 는 `#[cfg(windows)]` 안에 있어 Linux 에서 컴파일되지 않으므로,
//! COM 이 필요 없는 판정(교체 계획·문서 대조·소비 판정)만 여기로 분리해 Linux 에서
//! `cargo test -p unim-tsf` 로 검증한다.
//!
//! 배경 — TSF 는 엔진이 보지 못하는 키(OnTestKeyDown 미소비 키)와 마우스 클릭으로 캐럿이
//! 옮겨져도 엔진의 확정 글 꼬리가 낡는다. 그래서 교체 전에 **문서에서 커서 앞 글을 읽어**
//! 엔진이 말한 `delete_text` 와 대조하고, 맞지 않으면 문서를 건드리지 않는다(fail-closed).
//! 사용자 평문은 로그에 남기지 않는다 — 여기 함수들은 글자 수·이유 코드만 돌려준다.

use unim::input_engine::SnippetReplacement;

/// 대조·삭제를 허용하는 커서 앞 글자 수 상한. 문서 읽기 창(UTF-16 4096 유닛)보다 작게 잡아
/// 창 경계에서 잘린 읽기가 우연히 일치하는 일을 막는다. 이보다 긴 되돌리기는 하지 않는다.
pub const MAX_VERIFY_CHARS: usize = 3000;

/// 한 번 교체에 필요한 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacePlan {
    /// 문서에서 커서 앞에 있어야 하는 글(= 엔진 `delete_text` + 문서 안 조합 글).
    pub expected: String,
    /// 넣을 글.
    pub insert: String,
}

/// 엔진 페이로드와 문서 안 조합 글로 교체 계획을 세운다.
///
/// - `preedit_in_doc`: 이 키 직전 문서 안에 조합(미확정)으로 떠 있던 글. 엔진은 이 글을 이번 키의
///   확정으로 보고 `delete_text` 에서 뺐지만 문서에는 있으므로 함께 지운다. 오버레이 조합·영문
///   보유·조합 없음이면 빈 문자열.
/// - 비-BMP 글자(UTF-16 서로게이트)가 지울 글에 있으면 거부한다 — TSF `ShiftStart` 는 UTF-16
///   유닛을, 합성 입력 폴백(BS)은 글자 하나를 센다. 두 경로가 갈리는 글은 지우지 않는다.
///
/// # Errors
///
/// 실패하면 `&'static str` 를 돌려준다.
pub fn plan_replace(
    rep: &SnippetReplacement,
    preedit_in_doc: &str,
) -> Result<ReplacePlan, &'static str> {
    let expected = format!("{}{}", rep.delete_text, preedit_in_doc);
    if expected.chars().any(|c| (c as u32) > 0xFFFF) {
        return Err("non_bmp");
    }
    if expected.chars().count() > MAX_VERIFY_CHARS {
        return Err("too_long");
    }
    if expected.is_empty() && rep.insert.is_empty() {
        return Err("noop");
    }
    Ok(ReplacePlan {
        expected,
        insert: rep.insert.clone(),
    })
}

/// 문서 글 `doc_before`(커서 앞) 끝이 `expected` 와 같은지 본다. 줄바꿈은 `\n`·`\r\n`·`\r` 를
/// 같은 것으로 본다(엔진의 내용은 `\n`, 앱 문서는 `\r\n` 일 수 있다). 같으면 **문서에서 지울
/// 글자 수**(실제 문서 기준)를 돌려준다.
#[must_use]
pub fn match_before_cursor(doc_before: &str, expected: &str) -> Option<usize> {
    let mut doc = doc_before.chars().rev().peekable();
    let mut consumed = 0usize;
    for e in expected.chars().rev() {
        let c = doc.next()?;
        consumed += 1;
        if e == '\n' {
            match c {
                '\n' => {
                    if doc.peek() == Some(&'\r') {
                        doc.next();
                        consumed += 1;
                    }
                }
                '\r' => {}
                _ => return None,
            }
        } else if c != e {
            return None;
        }
    }
    Some(consumed)
}

/// 앱이 확정된 글을 보여 주지 않는가 — 문서 전체가 비었거나 `expected` 의 끝부분(떠 있는
/// 조합)만 보인다(CUAS 브리지 문서).
///
/// 커서 뒤에 글이 보이면 숨긴 문서가 아니라 캐럿이 앞으로 옮겨진 것이다(Chrome 에서 글 맨 앞을
/// 클릭한 경우 — 글자 수로 되돌리면 원문이 맨 앞에 끼어든다).
///
/// 조합 글은 엔진이 아니라 문서에서 본 것으로 판단한다. `OnTestKeyDown` 과 `OnKeyDown` 사이에 단어
/// 모드가 꺼지면 엔진 조합이 비어(옛 메모장 실측) 두 판정이 어긋나기 때문이다.
#[must_use]
pub fn doc_hidden(text: &str, cursor: u32, expected: &str) -> bool {
    text.chars().count() <= cursor as usize && text != expected && expected.ends_with(text)
}

/// 읽은 문서(`ReadHanjaSurrounding` 결과)가 교체 계획과 맞는지 본다.
///
/// - `collapsed`: 읽을 때 선택을 무시했는가(조합 중). false 인데 선택이 있으면 거부 —
///   앱이 선택을 대체하는 입력이라 꼬리가 맞지 않는다.
/// - 돌려주는 값은 문서 기준 삭제 글자 수.
///
/// # Errors
///
/// 실패하면 `&'static str` 를 돌려준다.
pub fn verify_before_cursor(
    text: &str,
    cursor: u32,
    anchor: u32,
    collapsed: bool,
    expected: &str,
) -> Result<usize, &'static str> {
    if !collapsed && cursor != anchor {
        return Err("selection");
    }
    if expected.is_empty() {
        return Ok(0);
    }
    let before: String = text.chars().take(cursor as usize).collect();
    if u32::try_from(before.chars().count()).unwrap_or(u32::MAX) < cursor {
        return Err("short_read");
    }
    match_before_cursor(&before, expected).ok_or("mismatch")
}

/// 진단용: `doc_before` 끝과 `expected` 끝이 뒤에서부터 몇 글자 같은가(줄바꿈 정규화 없음).
#[must_use]
pub fn trailing_match_len(doc_before: &str, expected: &str) -> usize {
    doc_before
        .chars()
        .rev()
        .zip(expected.chars().rev())
        .take_while(|(a, b)| a == b)
        .count()
}

/// 문서 읽기 창 크기(UTF-16 유닛, `composition::HANJA_SURROUNDING_WINDOW` 와 같다).
const READ_WINDOW_UNITS: usize = 4096;

/// 등록 창에 넘길 선택 글 상한(글자). 코어 `snippet::MAX_TEXT_CHARS` 와 같다.
pub const MAX_SELECTION_CHARS: usize = unim::snippet::MAX_TEXT_CHARS;

/// `read_selection_text` 결과(`surrounding_text` = 선택 끝까지, `cursor` = 끝, `anchor` = 시작)에서
/// 선택 글을 뽑는다. 선택이 없거나, 읽기 창이 잘렸을 수 있거나, 너무 길면 `None`.
///
/// 시작·끝 오프셋은 각각 따로 읽은 창에서 센 값이라, 창이 잘리면 서로 어긋난다 — 앞 글 전체가
/// 창에 들어온 때(UTF-16 4096 유닛 미만)에만 믿는다.
#[must_use]
pub fn selection_from_read(surrounding_text: &str, cursor: u32, anchor: u32) -> Option<String> {
    if anchor >= cursor {
        return None;
    }
    if surrounding_text.chars().count() != cursor as usize {
        return None;
    }
    if surrounding_text.encode_utf16().count() >= READ_WINDOW_UNITS {
        return None;
    }
    let sel: String = surrounding_text
        .chars()
        .skip(anchor as usize)
        .take((cursor - anchor) as usize)
        .collect();
    if sel.is_empty() || sel.chars().count() > MAX_SELECTION_CHARS {
        return None;
    }
    Some(sel)
}

/// 영문 모드 글자 키를 엔진이 소비해야 하는가.
///
/// 종전에는 ATF 순방향이 켜져 있을 때만 소비했다(소비하지 않으면 대부분의 앱이 `OnKeyDown` 을
/// 부르지 않아 엔진이 영문 글자를 못 본다). 상용구는 영문으로 친 약어도 보아야 하므로, 켜져
/// 있고(`snippet_enabled` — 색인이 비면 호스트가 꺼 둔다) 비밀번호 칸이 아니면 소비한다.
/// `excluded` 는 비밀번호·PIN 칸이거나 UNIM 자체 설정 창일 때 참이다.
#[must_use]
pub fn english_char_consumed(atf_forward_active: bool, snippet_enabled: bool, excluded: bool) -> bool {
    !excluded && (atf_forward_active || snippet_enabled)
}

/// 되돌리기 키(Shift+Backspace)를 `OnTestKeyDown` 에서 소비할지.
///
/// 엔진의 `is_snippet_undo_armed` 는 조합·팝업 상태를 보지 않는다(엔진 `snippet_try_undo` 가
/// 조합 중이면 되돌리지 않는다). 소비해 놓고 엔진이 처리하지 않으면 키가 사라지므로, 엔진이
/// 실제로 처리할 수 있는 상태일 때만 소비한다.
#[must_use]
pub fn undo_key_consumed(armed: bool, busy: UndoBusy) -> bool {
    armed && !busy.composing && !busy.english_hold && !busy.popup
}

/// 되돌리기 키를 엔진이 받지 못하는 상태들.
#[derive(Clone, Copy, Default)]
pub struct UndoBusy {
    /// 조합 중
    pub composing: bool,
    /// 영문 유지(english hold) 중
    pub english_hold: bool,
    /// 후보 팝업이 떠 있음
    pub popup: bool,
}

/// 등록 단축키를 `OnTestKeyDown` 에서 소비할지(팝업 중에는 엔진이 소비하지 않는다).
#[must_use]
pub fn register_key_consumed(is_register_key: bool, popup: bool) -> bool {
    is_register_key && !popup
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::config::Config;
    use unim::input_engine::{InputEngine, SnippetReplaceKind};
    use unim::keycode::{KeyCode, ModifierState};

    fn rep(delete: &str, insert: &str) -> SnippetReplacement {
        SnippetReplacement {
            kind: SnippetReplaceKind::Expand,
            delete_text: delete.to_string(),
            delete_chars: u32::try_from(delete.chars().count()).unwrap_or(u32::MAX),
            insert: insert.to_string(),
        }
    }

    fn mods(ctrl: bool, alt: bool, shift: bool) -> ModifierState {
        ModifierState {
            control: ctrl,
            alt,
            shift,
            super_key: false,
            ..ModifierState::default()
        }
    }

    #[test]
    fn plan_adds_preedit_in_doc() {
        let p = plan_replace(&rep("ab..", "내용"), "").unwrap();
        assert_eq!(p.expected, "ab..");
        // 조합 글("소")이 문서에 있었으면 함께 지운다.
        let p = plan_replace(&rep("a", "내용"), "소").unwrap();
        assert_eq!(p.expected, "a소");
        assert_eq!(p.insert, "내용");
    }

    #[test]
    fn plan_rejects_non_bmp_and_oversize() {
        assert_eq!(plan_replace(&rep("a😀..", "x"), "").unwrap_err(), "non_bmp");
        // 넣을 글에 비-BMP 는 상관없다.
        assert!(plan_replace(&rep("ab..", "😀"), "").is_ok());
        let long = "가".repeat(MAX_VERIFY_CHARS + 1);
        assert_eq!(plan_replace(&rep(&long, "x"), "").unwrap_err(), "too_long");
        let ok = "가".repeat(MAX_VERIFY_CHARS);
        assert!(plan_replace(&rep(&ok, "x"), "").is_ok());
    }

    #[test]
    fn plan_rejects_noop() {
        assert_eq!(plan_replace(&rep("", ""), "").unwrap_err(), "noop");
        // 지울 것이 없고 넣을 것만 있으면 삽입이다.
        assert!(plan_replace(&rep("", "x"), "").is_ok());
    }

    #[test]
    fn match_exact_and_mismatch() {
        assert_eq!(match_before_cursor("hello ab..", "ab.."), Some(4));
        assert_eq!(match_before_cursor("hello ab.", "ab.."), None);
        assert_eq!(match_before_cursor("b..", "ab.."), None);
        assert_eq!(match_before_cursor("anything", ""), Some(0));
    }

    #[test]
    fn match_newline_variants_count_document_chars() {
        // 엔진은 \n, 문서는 \r\n 이면 문서 글자 수로 센다.
        assert_eq!(match_before_cursor("x1\r\n2", "1\n2"), Some(4));
        assert_eq!(match_before_cursor("x1\n2", "1\n2"), Some(3));
        assert_eq!(match_before_cursor("x1\r2", "1\n2"), Some(3));
        // 줄바꿈 자리에 다른 글자가 있으면 불일치.
        assert_eq!(match_before_cursor("x1a2", "1\n2"), None);
    }

    #[test]
    fn verify_requires_collapsed_selection_unless_composing() {
        assert_eq!(verify_before_cursor("ab..", 4, 4, false, "ab.."), Ok(4));
        assert_eq!(
            verify_before_cursor("ab..", 4, 2, false, "ab.."),
            Err("selection")
        );
        // 조합 중 읽기는 선택을 무시했으므로 anchor 가 달라도 본다.
        assert_eq!(verify_before_cursor("ab..", 4, 2, true, "ab.."), Ok(4));
    }

    #[test]
    fn verify_uses_text_up_to_cursor() {
        // 커서 뒤 글(대상③ 읽기)은 대조에서 뺀다.
        assert_eq!(verify_before_cursor("ab..뒤", 4, 4, false, "ab.."), Ok(4));
        assert_eq!(
            verify_before_cursor("ab..뒤", 4, 4, false, "..뒤"),
            Err("mismatch")
        );
        assert_eq!(
            verify_before_cursor("ab", 4, 4, false, "ab.."),
            Err("short_read")
        );
        assert_eq!(verify_before_cursor("", 0, 0, false, "ab.."), Err("mismatch"));
    }

    #[test]
    fn hidden_doc_shows_nothing_or_only_preedit() {
        assert!(doc_hidden("", 0, "안녀"));
        assert!(doc_hidden("녀", 1, "안녀"));
        assert!(!doc_hidden("안녀", 2, "안녀"));
        // 다른 글이 보이면 숨긴 문서가 아니다(캐럿이 옮겨졌다).
        assert!(!doc_hidden("abc", 3, "안녀"));
        // 글 맨 앞을 클릭했다 — 커서 뒤에 글이 보인다.
        assert!(!doc_hidden("abc 안녀", 0, "안녀"));
        assert!(!doc_hidden("hello", 0, "hello"));
        assert!(!doc_hidden("녀", 0, "안녀"));
    }

    #[test]
    fn stale_tail_is_rejected() {
        // 클릭으로 캐럿이 옮겨졌다 — 커서 앞이 `xy.` 로 끝나 엔진이 말한 `ab..` 와 다르다.
        assert_eq!(
            verify_before_cursor("zzzxy.", 6, 6, false, "ab.."),
            Err("mismatch")
        );
    }

    #[test]
    fn selection_extraction() {
        assert_eq!(selection_from_read("앞 선택글", 5, 2).as_deref(), Some("선택글"));
        // 선택 없음.
        assert_eq!(selection_from_read("앞 선택글", 5, 5), None);
        // 길이 불일치(창이 잘렸거나 앱 보고 이상).
        assert_eq!(selection_from_read("앞 선택글", 9, 2), None);
        // 창이 잘렸을 수 있는 긴 앞 글.
        let big = "가".repeat(4096);
        assert_eq!(selection_from_read(&big, 4096, 4000), None);
        // 상한 초과 선택.
        let long = "가".repeat(MAX_SELECTION_CHARS + 1);
        assert_eq!(
            selection_from_read(&long, u32::try_from(long.chars().count()).unwrap_or(u32::MAX), 0),
            None
        );
    }

    #[test]
    fn english_char_consumption_rules() {
        assert!(english_char_consumed(true, false, false));
        assert!(english_char_consumed(false, true, false));
        assert!(!english_char_consumed(false, false, false));
        // 비밀번호 칸·자체 설정 창에서는 상용구 때문에 소비하지 않는다.
        assert!(!english_char_consumed(false, true, true));
        assert!(!english_char_consumed(false, true, true));
    }

    #[test]
    fn undo_and_register_consumption() {
        assert!(undo_key_consumed(true, UndoBusy::default()));
        assert!(!undo_key_consumed(false, UndoBusy::default()));
        assert!(!undo_key_consumed(true, UndoBusy { composing: true, ..UndoBusy::default() }));
        assert!(!undo_key_consumed(true, UndoBusy { english_hold: true, ..UndoBusy::default() }));
        assert!(!undo_key_consumed(true, UndoBusy { popup: true, ..UndoBusy::default() }));
        assert!(register_key_consumed(true, false));
        assert!(!register_key_consumed(true, true));
        assert!(!register_key_consumed(false, false));
    }

    // ── 엔진 기본 상태: IMM32 처럼 상용구를 켜지 않는 호스트에서는 키가 앱으로 간다 ──

    #[test]
    fn engine_defaults_pass_keys_through() {
        let config = Config::default();
        let engine = InputEngine::new(&config);
        assert!(!engine.snippet_enabled());
        // 등록 가능 표시가 없으면 Ctrl+Shift+F8 은 소비 대상이 아니다.
        assert!(!engine.is_snippet_register_key(KeyCode::F8, mods(true, false, true)));
        // 확장 직후가 아니면 Shift+Backspace 는 되돌리기 대상이 아니다.
        assert!(!engine.is_snippet_undo_armed(KeyCode::Backspace, mods(false, false, true)));
    }

    #[test]
    fn tsf_enables_register_key_by_exact_modifiers() {
        let config = Config::default();
        let mut engine = InputEngine::new(&config);
        engine.set_snippet_register_capable(true);
        assert!(engine.is_snippet_register_key(KeyCode::F8, mods(true, false, true)));
        // 정확 일치: 맨 F8·Shift+F8(ATF 토글)·Ctrl+Alt+Shift+F8 은 등록 키가 아니다.
        assert!(!engine.is_snippet_register_key(KeyCode::F8, mods(false, false, false)));
        assert!(!engine.is_snippet_register_key(KeyCode::F8, mods(false, false, true)));
        assert!(!engine.is_snippet_register_key(KeyCode::F8, mods(true, true, true)));
        // 옛 기본값 Ctrl+Alt+S 는 더 이상 등록 키가 아니다(메모장 '모두 저장' 충돌).
        assert!(!engine.is_snippet_register_key(KeyCode::S, mods(true, true, false)));
    }

    /// 호스트가 `snippet_reset` 뒤 커서 앞 글을 먹여 주는 순서(핸들 키 직전 `set_surrounding_text`)가
    /// 경계 판정에 쓰인다 — 줄 머리·공백 뒤면 확장, 낱말 한가운데면 확장 없음.
    fn host_sequence(before: &str) -> Option<SnippetReplacement> {
        use unim::config::InputCategory;
        use unim::snippet::{Snippet, SnippetIndex};
        let config = Config::default();
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::English);
        let sn = [Snippet {
            abbr: "addr".into(),
            text: "서울시".into(),
            created_at: 0,
            updated_at: 0,
        }];
        engine.set_snippet_index(std::sync::Arc::new(SnippetIndex::from_snippets(&sn)));
        engine.set_snippet_enabled(true);
        engine.set_snippet_replace_capable(true);
        engine.snippet_reset();
        let n = u32::try_from(before.chars().count()).unwrap_or(u32::MAX);
        let none = mods(false, false, false);
        let mut last = None;
        for (i, k) in [
            KeyCode::A,
            KeyCode::D,
            KeyCode::D,
            KeyCode::R,
            KeyCode::Period,
            KeyCode::Period,
        ]
        .into_iter()
        .enumerate()
        {
            // 꼬리가 비어 있는 첫 글자 키에서만 호스트가 문서를 읽어 알려 준다.
            if i == 0 {
                engine.set_surrounding_text(before.to_string(), n, n);
            }
            engine.press_key(k, none, &config);
            if i == 0 {
                engine.set_surrounding_text(String::new(), 0, 0);
            }
            last = engine.take_snippet_replacement();
            engine.clear_commit();
        }
        last
    }

    #[test]
    fn host_boundary_feed_decides_expansion() {
        let r = host_sequence("hello ").expect("공백 뒤는 확장");
        assert_eq!(r.kind, SnippetReplaceKind::Expand);
        assert_eq!(r.insert, "서울시");
        assert!(host_sequence("").is_some(), "줄 머리(커서 0)는 경계");
        assert!(host_sequence("ab").is_none(), "낱말 한가운데는 확장 없음");
    }

    #[test]
    fn trailing_match_counts_common_suffix() {
        assert_eq!(trailing_match_len("가 학교.", "학교."), 3);
        assert_eq!(trailing_match_len("", "학교."), 0);
        assert_eq!(trailing_match_len("학교", "학교."), 0);
        assert_eq!(trailing_match_len("교.", "학교."), 2);
    }
}
