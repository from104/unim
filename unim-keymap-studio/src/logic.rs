//! UI 와 무관한 표시·검증 규칙. Slint 화면 코드(app.rs)가 호출한다.

use unim::keystroke::profile::{ContextCondition, KeyMeta, LayoutProfile, LocalizedText};

use crate::helpers::jamo_catalog::{self, Scope};
use crate::state::editor_state::{validate_key_id, KeyIdError};
use crate::state::ComboKind;

/// 두벌식 계열 `type` 인지.
pub fn is_2bul_type(t: &str) -> bool {
    t.starts_with("2bul")
}

/// 한 글자 라벨이 첫가끝 초성·중성이면 호환 자모로 바꾼다. 그 밖의 라벨은 그대로.
pub fn normalize_label(label: &str) -> String {
    use unim_keymap_common::normalize::{canonical_char, infer_scope, JamoScope};
    let mut it = label.chars();
    if let (Some(c), None) = (it.next(), it.next()) {
        if matches!(c as u32, 0x1100..=0x1112 | 0x1161..=0x1175) {
            if let Some(scope @ (JamoScope::Cho | JamoScope::Jung)) = infer_scope(c) {
                if let Some(n) = canonical_char(scope, c) {
                    return n.to_string();
                }
            }
        }
    }
    label.to_string()
}

pub fn scope_from_index(i: i32) -> Scope {
    match i {
        0 => Scope::Cho,
        1 => Scope::Jung,
        _ => Scope::Jong,
    }
}

pub fn scope_to_index(s: Scope) -> i32 {
    match s {
        Scope::Cho => 0,
        Scope::Jung => 1,
        Scope::Jong => 2,
    }
}

pub fn scope_of_kind(kind: ComboKind) -> Scope {
    match kind {
        ComboKind::Cho => Scope::Cho,
        ComboKind::Jung => Scope::Jung,
        ComboKind::Jong => Scope::Jong,
    }
}

pub fn kind_from_index(i: i32) -> ComboKind {
    match i {
        0 => ComboKind::Cho,
        1 => ComboKind::Jung,
        _ => ComboKind::Jong,
    }
}

/// 조합 첫 글자로 스코프를 추정한다(규칙 세트 조합 편집의 초기 스코프).
pub fn infer_combo_scope(ch: char) -> Option<Scope> {
    [Scope::Cho, Scope::Jung, Scope::Jong]
        .into_iter()
        .find(|&s| jamo_catalog::index_of_combo_char(s, ch).is_some())
}

pub const WHEN_VARIANTS: [ContextCondition; 9] = [
    ContextCondition::Empty,
    ContextCondition::Composing,
    ContextCondition::ChoseongOnly,
    ContextCondition::JungseongOnly,
    ContextCondition::ChoJungFilled,
    ContextCondition::JongseongFilled,
    ContextCondition::LastIsCho,
    ContextCondition::LastIsJung,
    ContextCondition::LastIsJong,
];

pub const WHEN_KEYS: [&str; 9] = [
    "key_meta_when_empty",
    "key_meta_when_composing",
    "key_meta_when_choseong_only",
    "key_meta_when_jungseong_only",
    "key_meta_when_cho_jung_filled",
    "key_meta_when_jongseong_filled",
    "key_meta_when_last_is_cho",
    "key_meta_when_last_is_jung",
    "key_meta_when_last_is_jong",
];

pub fn when_index(c: &ContextCondition) -> usize {
    WHEN_VARIANTS.iter().position(|v| v == c).unwrap_or(0)
}

pub fn when_label(c: &ContextCondition) -> String {
    rust_i18n::t!(WHEN_KEYS[when_index(c)]).to_string()
}

/// 키 메타 대화상자 입력의 첫 문제(i18n 키). 문제가 없으면 None.
pub fn input_problem(
    key: &str,
    existing: &[String],
    editing: Option<&str>,
    context_alt_on: bool,
    to: &str,
    fallback: &str,
) -> Option<&'static str> {
    if let Err(e) = validate_key_id(key, existing, editing) {
        return Some(match e {
            KeyIdError::Empty => "key_meta_key_required",
            KeyIdError::NotSingleChar => "key_meta_err_not_single",
            KeyIdError::Unusable => "key_meta_err_unusable",
            KeyIdError::Duplicate => "key_meta_err_duplicate",
        });
    }
    if context_alt_on && (to.is_empty() || fallback.is_empty()) {
        return Some("key_meta_err_context_empty");
    }
    None
}

/// 키 메타 한 줄 요약.
pub fn meta_summary(meta: &KeyMeta) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = meta.vowel_combine_head {
        parts.push(format!("vowel_combine_head={v}"));
    }
    if let Some(ca) = &meta.context_alt {
        parts.push(format!(
            "context_alt({}→{}/{})",
            when_label(&ca.when),
            ca.to,
            ca.fallback
        ));
    }
    parts.join("  ·  ")
}

/// 자판 선택 목록·헤더에 쓰는 이름: 표시 이름이 있으면 `표시 이름 (name)`.
pub fn label_for_profile(profile: &LayoutProfile) -> String {
    let display = match &profile.metadata.display_name {
        Some(LocalizedText::Single(s)) => Some(s.clone()),
        Some(LocalizedText::Map(map)) => {
            let loc = rust_i18n::locale();
            let loc_str: &str = &loc;
            map.get(loc_str)
                .or_else(|| map.get("ko"))
                .or_else(|| map.get("en"))
                .cloned()
        }
        None => None,
    };
    match display {
        Some(s) if !s.is_empty() => format!("{} ({})", s, profile.name),
        _ => profile.name.clone(),
    }
}

/// 새 자판의 빈 틀. 행 길이는 유지해 격자를 그대로 편집할 수 있게 한다.
pub fn blank_layout(
    mut p: LayoutProfile,
    name: String,
    language: &str,
    layout_type: String,
) -> LayoutProfile {
    p.name = name;
    p.language = language.to_string();
    p.layout_type = layout_type;
    p.schema_version = 1;
    p.metadata = Default::default();
    p.inherits = None;
    p.combinations = None;
    p.rule_sets.clear();
    p.active_rule_sets = None;
    p.key_meta = None;
    p.moachigi = None;
    p.unpack_lone_double_on_space = None;
    for rows in [&mut p.layout.lower, &mut p.layout.upper] {
        for v in [
            &mut rows.row1,
            &mut rows.row2,
            &mut rows.row3,
            &mut rows.row4,
        ] {
            for s in v.iter_mut() {
                s.clear();
            }
        }
    }
    p
}

/// 쉼표로 구분한 태그 문자열을 목록으로.
pub fn parse_tags(text: &str) -> Vec<String> {
    text.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conjoining_labels_become_compat() {
        assert_eq!(normalize_label("\u{1100}"), "ㄱ");
        assert_eq!(normalize_label("\u{1161}"), "ㅏ");
        assert_eq!(normalize_label("ㄱ"), "ㄱ");
        assert_eq!(normalize_label("a"), "a");
        assert_eq!(normalize_label(""), "");
        // 종성 첫가끝은 그대로(키 라벨 규약).
        assert_eq!(normalize_label("\u{11A8}"), "\u{11A8}");
    }

    #[test]
    fn two_beol_types() {
        assert!(is_2bul_type("2bul"));
        assert!(!is_2bul_type("3bul"));
    }

    #[test]
    fn input_problem_order() {
        let existing = vec!["a".to_string()];
        assert_eq!(
            input_problem("", &existing, None, false, "", ""),
            Some("key_meta_key_required")
        );
        assert_eq!(
            input_problem("ab", &existing, None, false, "", ""),
            Some("key_meta_err_not_single")
        );
        assert_eq!(
            input_problem(" ", &existing, None, false, "", ""),
            Some("key_meta_err_unusable")
        );
        assert_eq!(
            input_problem("a", &existing, None, false, "", ""),
            Some("key_meta_err_duplicate")
        );
        assert_eq!(
            input_problem("a", &existing, Some("a"), false, "", ""),
            None
        );
        assert_eq!(
            input_problem("b", &existing, None, true, "x", ""),
            Some("key_meta_err_context_empty")
        );
        assert_eq!(input_problem("b", &existing, None, true, "x", "y"), None);
    }

    #[test]
    fn tags_are_trimmed() {
        assert_eq!(
            parse_tags(" a, ,b ,"),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn combo_scope_inference() {
        assert!(infer_combo_scope('ㄱ') == Some(Scope::Cho));
        assert!(infer_combo_scope('ㅗ') == Some(Scope::Jung));
        assert!(infer_combo_scope('\u{11A8}').is_some());
        assert!(infer_combo_scope('a').is_none());
    }
}
