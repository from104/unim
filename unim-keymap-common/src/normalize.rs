//! 조합 자모 표기 정규화 — 첫가끝 자모(U+1100…)와 호환 자모(U+3131…)를 한 규약으로 모은다.
//!
//! 엔진의 빌더는 두 표기를 모두 받지만(`ㄱ`=`ᄀ`), 편집기 드롭다운은 한 규약(초·중성=호환,
//! 종성=첫가끝)만 알아서 가져온 자판의 첫가끝 초·중성이 "찾을 수 없음 → 첫 항목(ㄱ)" 으로
//! 조용히 깨졌다. 편집기는 불러올 때·저장할 때 이 모듈로 같은 규약에 맞춘다.
//!
//! 규약(빌트인과 같다): 초성·중성 = 호환 자모, 종성 = 첫가끝 자모. 표에 없는 문자(옛한글 등)는
//! 그대로 둔다 — 엔진이 받아들이는지는 저장 전 검증([`crate::serializable::validate_profile`])이 본다.

use std::collections::HashMap;
use std::sync::OnceLock;

use unim::hangul::jamo::{Cho, Jamo, Jong, Jung};
use unim::keystroke::profile::{CombinationsBlock, LayoutProfile, RawTriple};

/// 조합 항목의 자모 범주.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JamoScope {
    Cho,
    Jung,
    Jong,
}

type Table = HashMap<char, char>;

/// 표기 → 규약 표기. 두 표기(첫가끝·호환) 모두 키로 넣는다.
fn build_table<J: Jamo + Copy>(from_seq: impl Fn(i32) -> Option<J>, to_compat: bool) -> Table {
    let mut m = Table::new();
    for i in 0..256 {
        let Some(j) = from_seq(i) else { break };
        let canon = if to_compat { j.get_unicode_compat() } else { j.get_unicode() };
        m.insert(j.get_unicode(), canon);
        m.insert(j.get_unicode_compat(), canon);
    }
    m
}

fn table(scope: JamoScope) -> &'static Table {
    static CHO: OnceLock<Table> = OnceLock::new();
    static JUNG: OnceLock<Table> = OnceLock::new();
    static JONG: OnceLock<Table> = OnceLock::new();
    match scope {
        JamoScope::Cho => CHO.get_or_init(|| build_table(Cho::from_sequence, true)),
        JamoScope::Jung => JUNG.get_or_init(|| build_table(Jung::from_sequence, true)),
        JamoScope::Jong => JONG.get_or_init(|| build_table(Jong::from_sequence, false)),
    }
}

/// 한 글자를 범주 규약으로 바꾼다. 표에 없으면 `None`.
#[must_use]
pub fn canonical_char(scope: JamoScope, ch: char) -> Option<char> {
    table(scope).get(&ch).copied()
}

/// 문자열의 첫 글자를 범주 규약으로 바꾼다(엔진 빌더가 첫 글자만 읽는다). 표에 없으면 원본 그대로.
fn canonical_str(scope: JamoScope, s: &str) -> String {
    let mut it = s.chars();
    match it.next().and_then(|c| canonical_char(scope, c)) {
        Some(c) => {
            let rest: String = s.chars().skip(1).collect();
            format!("{c}{rest}")
        }
        None => s.to_string(),
    }
}

/// 첫 글자의 코드포인트로 범주를 추정(엔진 빌더 `infer_scope` 와 같은 규칙). 모호하면 `None`.
#[must_use]
pub fn infer_scope(ch: char) -> Option<JamoScope> {
    match ch as u32 {
        0x1100..=0x1112 | 0x3131..=0x314E => Some(JamoScope::Cho),
        0x1161..=0x1175 | 0x314F..=0x3163 => Some(JamoScope::Jung),
        0x11A8..=0x11FF => Some(JamoScope::Jong),
        _ => None,
    }
}

/// 조합 한 항목을 범주 규약으로 맞춘다.
pub fn normalize_triple(scope: JamoScope, t: &mut RawTriple) {
    t.first = canonical_str(scope, &t.first);
    t.second = canonical_str(scope, &t.second);
    t.result = canonical_str(scope, &t.result);
}

fn normalize_block(block: &mut CombinationsBlock) {
    for t in &mut block.cho {
        normalize_triple(JamoScope::Cho, t);
    }
    for t in &mut block.jung {
        normalize_triple(JamoScope::Jung, t);
    }
    for t in &mut block.jong {
        normalize_triple(JamoScope::Jong, t);
    }
}

/// 프로필의 기본 조합·규칙 세트 조합 전부를 한 규약으로 맞춘다. 의미는 바뀌지 않는다.
pub fn normalize_profile_jamo(profile: &mut LayoutProfile) {
    if let Some(block) = profile.combinations.as_mut() {
        normalize_block(block);
    }
    for rs in profile.rule_sets.values_mut() {
        for t in &mut rs.combinations {
            if let Some(scope) = t.first.chars().next().and_then(infer_scope) {
                normalize_triple(scope, t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::keystroke::profile::parse_profile_str;

    #[test]
    fn conjoining_cho_jung_become_compat() {
        assert_eq!(canonical_char(JamoScope::Cho, '\u{1100}'), Some('ㄱ'));
        assert_eq!(canonical_char(JamoScope::Cho, 'ㄱ'), Some('ㄱ'));
        assert_eq!(canonical_char(JamoScope::Jung, '\u{1169}'), Some('ㅗ'));
        assert_eq!(canonical_char(JamoScope::Jung, 'ㅗ'), Some('ㅗ'));
    }

    #[test]
    fn jong_goes_to_conjoining() {
        assert_eq!(canonical_char(JamoScope::Jong, '\u{11A8}'), Some('\u{11A8}'));
        assert_eq!(canonical_char(JamoScope::Jong, 'ㄱ'), Some('\u{11A8}'));
    }

    #[test]
    fn unknown_chars_are_kept() {
        // 옛한글 초성(U+1113)은 표에 없으면 그대로 둔다.
        let mut t = RawTriple { first: "\u{1113}".into(), second: "x".into(), result: String::new() };
        normalize_triple(JamoScope::Cho, &mut t);
        assert_eq!(t.first, "\u{1113}");
        assert_eq!(t.second, "x");
    }

    #[test]
    fn profile_normalization_covers_base_and_rule_sets() {
        let json = r#"{
            "schema_version": 1, "language": "korean", "name": "norm_t", "type": "3bul",
            "layout": {"upper": {"1st":[],"2nd":[],"3rd":[],"4th":[]},
                       "lower": {"1st":[],"2nd":[],"3rd":[],"4th":[]}},
            "combinations": {
                "cho": [{"first": "ᄀ", "second": "ᄀ", "result": "ᄁ"}],
                "jung": [{"first": "ᅩ", "second": "ᅡ", "result": "ᅪ"}],
                "jong": []
            },
            "rule_sets": {"s": {"active": true, "combinations": [
                {"first": "ᄀ", "second": "ᄀ", "result": "ᄁ"}]}}
        }"#;
        let mut p = parse_profile_str(json).unwrap();
        normalize_profile_jamo(&mut p);
        let c = p.combinations.as_ref().unwrap();
        assert_eq!((c.cho[0].first.as_str(), c.cho[0].result.as_str()), ("ㄱ", "ㄲ"));
        assert_eq!(c.jung[0].result, "ㅘ");
        let rs = &p.rule_sets["s"].combinations[0];
        assert_eq!((rs.first.as_str(), rs.second.as_str(), rs.result.as_str()), ("ㄱ", "ㄱ", "ㄲ"));
    }
}
