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

/// 상용구 교체 전에 커서 앞 글을 확인하는 방법.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailCheck {
    /// 문서와 대조될 때만 바꾼다.
    Document,
    /// 문서가 글을 숨기면 엔진이 기억한 꼬리를 믿는다(CUAS 문서 + 캐럿 감시 동작 + 제외 창 아님).
    TrustHidden,
}

/// 숨긴 문서에서 합성 입력으로 지우거나 넣을 글자 수 상한. 합성 키는 앱이 하나씩 처리하므로
/// 길면 느리고, 그 사이 다른 입력이 끼어들기 쉽다.
pub const MAX_HIDDEN_CHARS: usize = 500;

/// 숨긴 문서에서 트리거 글자들을 이어 친 것으로 볼 최대 간격(ms). 늦게 친 트리거는 확장하지 않는다.
pub const TRIGGER_GAP_MS: u32 = 250;

/// 이어서 빠르게 친 키 수를 센다. 시각(ms, 32비트에서 넘어 0 으로 돌아간다)은 터미널이면 키를 처리한 때
/// (`GetTickCount`), 아니면 누른 때(`GetMessageTime`)다. 메시지를 꺼내는 도중에 키를 넘기는 앱(Windows
/// Terminal·콘솔)에서는 앞 메시지의 시각이 나와, 트리거가 아니라 약어와 트리거 사이를 재게 된다.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyPace {
    last_ms: u32,
    run: u32,
}

impl KeyPace {
    pub const NEW: Self = Self { last_ms: 0, run: 0 };

    /// 수정자가 아닌 키 하나를 적는다.
    #[must_use]
    pub fn next(self, now_ms: u32) -> Self {
        let near = self.run > 0 && now_ms.wrapping_sub(self.last_ms) <= TRIGGER_GAP_MS;
        Self {
            last_ms: now_ms,
            run: if near { self.run.saturating_add(1) } else { 1 },
        }
    }

    /// 방금 친 `trigger_chars` 글자가 모두 제한 간격 안에서 이어졌는가.
    #[must_use]
    pub fn trigger_in_time(self, trigger_chars: usize) -> bool {
        self.run as usize >= trigger_chars
    }
}

/// 문서가 확정된 글을 숨겨 대조할 수 없는가. `seen` 은 `(글, cursor, anchor)`, 못 읽었으면 `None`.
/// 선택이 보이면 첫 Backspace 가 선택을 지우므로 숨긴 것으로 치지 않고 대조에 맡긴다.
#[must_use]
pub fn tail_hidden(seen: Option<(&str, u32, u32)>, collapsed: bool, expected: &str) -> bool {
    seen.is_none_or(|(text, cursor, anchor)| {
        (collapsed || cursor == anchor)
            && (doc_hidden(text, cursor, expected)
                // 지울 글 전체가 조합으로 떠 있는 경우(한 글자 트리거). 앞이 숨겨졌는지 알 수 없다.
                || (collapsed && text == expected && text.chars().count() == cursor as usize))
    })
}

/// 숨긴 문서에서 지울 글자 수. 합성 입력으로 안전하게 바꿀 수 없는 글은 거부한다.
///
/// 줄바꿈·탭 같은 제어 문자는 메신저에서 전송·칸 이동이 될 수 있어 넣지 않는다.
///
/// # Errors
///
/// 거부하면 이유 코드를 돌려준다.
pub fn hidden_delete_count(plan: &ReplacePlan) -> Result<usize, &'static str> {
    if plan.insert.chars().chain(plan.expected.chars()).any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err("hidden_control");
    }
    let n = plan.expected.chars().count();
    if n > MAX_HIDDEN_CHARS || plan.insert.chars().count() > MAX_HIDDEN_CHARS {
        return Err("hidden_too_long");
    }
    Ok(n)
}

/// 글을 읽을 수 없어도 상용구를 켜지 않기로 한 옛 입력칸(표준 `Edit`·`WinForms`)인가.
#[must_use]
pub fn is_excluded_legacy_class(class: &str) -> bool {
    class.eq_ignore_ascii_case("Edit") || class.starts_with("WindowsForms10.")
}

/// Windows Terminal·콘솔 창인가. 글을 읽을 수 없지만 합성 Backspace 가 커서 앞 글자를 지운다.
#[must_use]
pub fn is_terminal_class(class: &str) -> bool {
    class.eq_ignore_ascii_case("CASCADIA_HOSTING_WINDOW_CLASS")
        || class.eq_ignore_ascii_case("ConsoleWindowClass")
}

/// 포인터가 움직였는가. 손 떨림 같은 2픽셀 이하는 움직임으로 치지 않는다. 위치를 모르면 움직인
/// 것으로 본다.
#[must_use]
pub fn pointer_moved(before: Option<(i32, i32)>, now: Option<(i32, i32)>) -> bool {
    match (before, now) {
        (Some((x0, y0)), Some((x1, y1))) => x0.abs_diff(x1) > 2 || y0.abs_diff(y1) > 2,
        _ => true,
    }
}

/// 키를 누른 시각(`GetMessageTime`)이 이동을 알아챈 시각(`GetTickCount`)보다 늦지 않은가.
///
/// 앱이 멈춘 사이 쌓인 키는 클릭보다 먼저 눌렀어도 뒤에 처리된다. 포인터·버튼은 처리하는 순간의
/// 상태라, 알아챈 시각 이전에 누른 키는 클릭 앞뒤를 가릴 수 없어 모두 의심한다.
#[must_use]
pub fn pressed_before(key_ms: u32, noticed_ms: u32) -> bool {
    noticed_ms.wrapping_sub(key_ms).cast_signed() >= 0
}

/// 메시지 시각이 늦는 창에서, 이동을 알아챈 뒤 이만큼(ms) 지나 처리한 키는 그 뒤에 친 것으로 본다.
/// 멈췄던 앱이 쌓인 키를 몰아 처리하는 간격보다 길고, 빠른 타자의 키 간격보다 짧다.
pub const LATE_CLOCK_SLACK_MS: u32 = 30;

/// 이동을 알아챈 뒤 처리하는 키를 아직 의심해야 하는가.
///
/// `late_clock`: 터미널처럼 `GetMessageTime` 이 한 단계 앞 메시지의 시각을 주는 창. 메시지 시각만 보면
/// 이동 뒤 둘째 키까지 의심하게 되어 처리 시각으로 푼다.
#[must_use]
pub fn still_suspect(key_ms: u32, handled_ms: u32, noticed_ms: u32, late_clock: bool) -> bool {
    pressed_before(key_ms, noticed_ms)
        && !(late_clock && handled_ms.wrapping_sub(noticed_ms) > LATE_CLOCK_SLACK_MS)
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

/// 등록 창에 넘길 선택 글 상한(글자). 코어 `snippet::MAX_TEXT_CHARS` 와 같다. 이보다 길면 넘기지
/// 않는다. 약어 한도(32자)를 넘는 글은 등록 창이 약어 칸에 보이고 거절한다.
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
/// 종전에는 ATF 가 영문 글쇠를 볼 때만 소비했다(소비하지 않으면 대부분의 앱이 `OnKeyDown` 을
/// 부르지 않아 엔진이 영문 글자를 못 본다). 상용구는 영문으로 친 약어도 보아야 하므로, 켜져
/// 있고(`snippet_enabled` — 색인이 비면 호스트가 꺼 둔다) 비밀번호 칸이 아니면 소비한다.
/// 영문 자판이 QWERTY 가 아니면 교정·상용구가 꺼져 있어도 소비한다([`remaps_english`]).
///
/// 비밀번호·PIN 칸(`secret`)에서는 소비하지 않는다. 그 칸의 영문 자판은 `char_hook` 이 맡는다.
/// UNIM 설정 창(`own_gui`)에서는 글자를 바꿔 넣어야 할 때만 소비하고, 그 밖에는 앱이 직접 받는다.
#[must_use]
pub fn english_char_consumed(
    engine_config: &unim::config::EngineConfig,
    snippet_enabled: bool,
    secret: bool,
    own_gui: bool,
) -> bool {
    let atf = &engine_config.auto_typefix;
    !secret
        && (remaps_english(&engine_config.english.layout)
            || (!own_gui && (atf.watches_english() || snippet_enabled)))
}

/// 영문 자판이 글자 자리를 바꾸는가(Colemak·Dvorak·사용자 영문 자판). 앱에 키를 그대로 넘기면
/// Windows 자판(QWERTY)대로 들어가므로 엔진이 글자를 넣어야 한다.
#[must_use]
pub fn remaps_english(layout: &str) -> bool {
    let layout = layout.trim().to_ascii_lowercase();
    !matches!(layout.as_str(), "" | "en_qwerty" | unim::config::ENGLISH_LAYOUT_QWERTY)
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
    fn hidden_tail_is_trusted_only_when_nothing_contradicts() {
        assert!(tail_hidden(None, false, "주소."));
        assert!(tail_hidden(Some(("", 0, 0)), false, "주소."));
        // 조합 글자만 보이는 문서.
        assert!(tail_hidden(Some(("소", 1, 0)), true, "주소"));
        assert!(tail_hidden(Some(("주소", 2, 0)), true, "주소"));
        // 조합이 없는데 글이 그대로 읽히면 숨긴 문서가 아니다(빈 칸에 약어만 친 경우).
        assert!(!tail_hidden(Some(("주소..", 4, 4)), false, "주소.."));
        // 선택이 있거나 다른 글이 보이면 믿지 않는다.
        assert!(!tail_hidden(Some(("소", 1, 0)), false, "주소"));
        assert!(!tail_hidden(Some(("hello", 5, 5)), false, "주소."));
    }

    #[test]
    fn hidden_replace_rejects_control_and_long_text() {
        let plan = |d: &str, i: &str| plan_replace(&rep(d, i), "").unwrap();
        assert_eq!(hidden_delete_count(&plan("주소.", "서울시")), Ok(3));
        assert_eq!(hidden_delete_count(&plan("주소.", "가\n나")), Err("hidden_control"));
        assert_eq!(hidden_delete_count(&plan("주소.", "가\t나")), Err("hidden_control"));
        assert_eq!(hidden_delete_count(&plan("주소.", "가\u{2028}나")), Err("hidden_control"));
        let ok = "가".repeat(MAX_HIDDEN_CHARS);
        assert_eq!(hidden_delete_count(&plan("주소.", &ok)), Ok(3));
        let long = format!("{ok}가");
        assert_eq!(hidden_delete_count(&plan("주소.", &long)), Err("hidden_too_long"));
        assert_eq!(hidden_delete_count(&plan(&long, "주소..")), Err("hidden_too_long"));
    }

    #[test]
    fn trigger_must_be_typed_within_the_gap() {
        // 약어는 천천히 쳐도 되고 트리거 글자 사이만 본다.
        let slow_abbr = KeyPace::default().next(0).next(2000);
        let first = slow_abbr.next(4000);
        assert!(first.next(4000 + TRIGGER_GAP_MS).trigger_in_time(2));
        assert!(!first.next(4001 + TRIGGER_GAP_MS).trigger_in_time(2));
        // 한 글자 트리거는 간격이 없다.
        assert!(first.trigger_in_time(1));
        // 시각이 0 으로 돌아가도 간격은 맞다.
        assert!(KeyPace::default().next(u32::MAX - 9).next(100).trigger_in_time(2));
    }

    #[test]
    fn legacy_classes_stay_off() {
        assert!(is_excluded_legacy_class("Edit"));
        assert!(is_excluded_legacy_class("WindowsForms10.EDIT.app.0.141b42a_r8_ad1"));
        assert!(!is_excluded_legacy_class("RichEdit50W"));
        assert!(!is_excluded_legacy_class("Qt51517QWindowIcon"));
    }

    #[test]
    fn terminal_classes() {
        assert!(is_terminal_class("CASCADIA_HOSTING_WINDOW_CLASS"));
        assert!(is_terminal_class("ConsoleWindowClass"));
        assert!(!is_terminal_class("Qt51517QWindowIcon"));
        assert!(!is_terminal_class(""));
    }

    #[test]
    fn pointer_jitter_is_not_a_move() {
        assert!(!pointer_moved(Some((10, 10)), Some((12, 8))));
        assert!(pointer_moved(Some((10, 10)), Some((13, 10))));
        assert!(pointer_moved(Some((10, 10)), Some((10, 7))));
        // 모르면 움직인 것으로 본다.
        assert!(pointer_moved(None, Some((10, 10))));
        assert!(pointer_moved(Some((10, 10)), None));
    }

    #[test]
    fn keys_queued_before_a_noticed_click_stay_suspect() {
        assert!(pressed_before(1000, 1500));
        assert!(pressed_before(1500, 1500));
        assert!(!pressed_before(1501, 1500));
        // 시각이 0 으로 돌아가도 앞뒤가 맞다.
        assert!(pressed_before(u32::MAX - 5, 10));
        assert!(!pressed_before(10, u32::MAX - 5));
    }

    #[test]
    fn late_clock_forgives_the_second_key() {
        // 1000 에 이동을 알아챘고, 60ms 뒤 키의 메시지 시각은 앞 키의 것이다.
        assert!(!still_suspect(1000, 1060, 1000, true));
        assert!(still_suspect(1000, 1060, 1000, false));
        // 같은 키의 두 번째 확인, 몰아 처리한 쌓인 키는 계속 의심한다.
        assert!(still_suspect(1000, 1001, 1000, true));
        assert!(still_suspect(u32::MAX, 20, u32::MAX, true));
        assert!(!still_suspect(u32::MAX, 31, u32::MAX, true));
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
        let mut c = unim::config::Config::default().engine;
        c.auto_typefix.enabled = true;
        c.auto_typefix.forward = true;
        assert!(english_char_consumed(&c, false, false, false));
        c.auto_typefix.forward = false;
        // 역방향만 켜도 고친 영어에 붙인 조사를 보아야 한다.
        assert!(english_char_consumed(&c, false, false, false));
        c.auto_typefix.reverse = false;
        assert!(english_char_consumed(&c, true, false, false));
        assert!(!english_char_consumed(&c, false, false, false));
        // 오타 교정과 상용구가 모두 꺼져도 Colemak 등은 엔진이 글자를 넣어야 한다.
        c.english.layout = "colemak".to_string();
        assert!(english_char_consumed(&c, false, false, false));
        assert!(!remaps_english("qwerty") && !remaps_english("QWERTY") && !remaps_english("en_qwerty") && !remaps_english(""));
        // 비밀번호 칸에서는 어느 이유로도 소비하지 않는다. 설정 창은 자판이 글자를 바꿀 때만 소비한다.
        c.auto_typefix.forward = true;
        assert!(!english_char_consumed(&c, true, true, false));
        assert!(english_char_consumed(&c, true, false, true));
        c.english.layout = "qwerty".to_string();
        assert!(!english_char_consumed(&c, true, false, true));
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
