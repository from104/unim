// tests_chord_compose.rs
//! `chord_compose` 단위 테스트.
//!
//! anmatae 자판의 combinations를 기반으로 `compose_chord` 알고리즘 정합성을 검증한다.
//! 외부 상태 의존 없음 — 순수 함수 테스트.

#[cfg(test)]
mod tests {
    use crate::hangul::composer::CombinedJamoMap;
    use crate::hangul::jamo::{Cho, JamoEnum};
    use crate::input_engine::chord_compose::{compose_chord, ChordEntry, ChordEntryKind};
    use crate::keystroke::profile::builtin::KO_3BUL_ANMATAE;
    use crate::keystroke::profile::build_combined_jamo_map;
    use crate::keystroke::profile::loader::parse_profile_str;

    // ── fixture ──────────────────────────────────────────────────────────────

    /// anmatae 자판 `CombinedJamoMap` 생성.
    fn make_anmatae_combined_jamo() -> CombinedJamoMap {
        let profile = parse_profile_str(KO_3BUL_ANMATAE).expect("anmatae profile parse");
        build_combined_jamo_map(&profile).expect("anmatae combined_jamo build")
    }

    fn cho_entry(c: Cho, order: u8) -> ChordEntry {
        ChordEntry {
            kind: ChordEntryKind::Jamo(JamoEnum::Cho(c)),
            input_order: order,
            meta: crate::hangul::composer::JamoMeta::default(),
        }
    }

    // A. 초성 결합

    /// `cho_2_reverse_combine`: [ㅎ, ㄱ] → permutation으로 ㅋ 성공
    #[test]
    fn cho_2_reverse_combine() {
        let map = make_anmatae_combined_jamo();
        // 역순 입력
        let entries = vec![cho_entry(Cho::H, 0), cho_entry(Cho::G, 1)];
        let result = compose_chord(&entries, &map);

        assert_eq!(result.cho, Some(Cho::K), "역순 ㅎ+ㄱ → permutation → ㅋ");
        assert!(result.inject_to_preedit);
    }

    // I. 단일 자모 각 영역
}
