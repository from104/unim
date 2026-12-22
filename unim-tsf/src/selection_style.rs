//! 조합 selection 스타일 순수 판정 — cfg 미게이트(Linux 에서 단위 시험).

/// 조합 selection 을 끝-caret 으로 둘지 정한다(순수 판정 — Linux 에서 단위 시험).
///
/// 규칙(2026-12-13, 메모장 syllable 밑줄 소실 수정):
/// - `word_mode`(Word 단어 모드) → 끝-caret(종전과 동일; 이 모드는 CUAS 에서 이미 꺼진다).
/// - CUAS(`is_cuas`: 폴백 플래그·학습된 CUAS 창·CUAS 문서)는 `standard_doc` 로 끝-caret 이
///   되지 않는다 → 전체 range(CUAS 즉시-terminate 회피 불변식).
/// - 정식 TSF 문서로 **확정**된 경우(`standard_doc`: static flags 에 REGISTERED 가 있고
///   TRANSITORY 가 없음, 메모장·Word) → 끝-caret. 전체 range interim selection 은 `RichEdit`
///   기반 새 메모장에서 속성 밑줄을 덮어 조합 글자가 표시 없이 보이고 WPF 에서는 선택
///   하이라이트로 보이기 때문이다. 끝-caret 이면 밑줄 속성만 남아 Word 모드와 같은 모양이다.
/// - 그 밖·판정 불가 → 전체 range(종전 동작, 위험을 안전한 쪽에 둔다).
#[must_use]
pub fn use_end_caret_selection(word_mode: bool, is_cuas: bool, standard_doc: bool) -> bool {
    word_mode || (!is_cuas && standard_doc)
}

#[cfg(test)]
mod selection_style_tests {
    use super::use_end_caret_selection as f;

    #[test]
    fn word_mode_always_end_caret() {
        assert!(f(true, false, false));
        assert!(f(true, false, true));
        assert!(f(true, true, false));
    }

    #[test]
    fn syllable_standard_doc_uses_end_caret() {
        assert!(f(false, false, true)); // 메모장·WPF syllable
    }

    #[test]
    fn cuas_keeps_full_range() {
        assert!(!f(false, true, true)); // 학습 CUAS 창은 doc 이 표준이어도 전체 range
        assert!(!f(false, true, false));
    }

    #[test]
    fn unknown_keeps_full_range() {
        assert!(!f(false, false, false));
    }
}
