//! UI 와 무관한 표시·검증 규칙. Slint 화면 코드(app.rs)가 호출한다.

use unim::keystroke::profile::{
    ContextCondition, GalmaAlt, KeyMeta, LayoutProfile, LocalizedText, ProfileRegistry,
};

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
    if let (Some(c), None) = (it.next(), it.next())
        && matches!(c as u32, 0x1100..=0x1112 | 0x1161..=0x1175)
            && let Some(scope @ (JamoScope::Cho | JamoScope::Jung)) = infer_scope(c)
                && let Some(n) = canonical_char(scope, c) {
                    return n.to_string();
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

/// 갈마들이 칸에 적은 글 → 명세 표기(모음은 호환 자모, 받침은 첫가끝). 빈 칸은 `Ok(None)`.
fn galma_cell(scope: Scope, text: &str) -> Result<Option<String>, ()> {
    let mut it = text.trim().chars();
    let Some(c) = it.next() else { return Ok(None) };
    if it.next().is_some() {
        return Err(());
    }
    let i = jamo_catalog::index_of_combo_char(scope, c).ok_or(())?;
    let e = jamo_catalog::entry_at(scope, i).ok_or(())?;
    Ok(Some(jamo_catalog::combo_char(scope, e).to_string()))
}

/// 키 메타 대화상자의 갈마들이 입력 → 저장할 값. 잘못 적었으면 첫 문제(i18n 키).
///
/// 받침은 `ㅎ` 처럼 호환 자모로 적어도 첫가끝 받침으로 바꾼다.
pub fn parse_galma(
    on: bool,
    context_alt_on: bool,
    [vowel_cell, final_cell, join_cell]: [&str; 3],
) -> Result<Option<GalmaAlt>, &'static str> {
    if !on {
        return Ok(None);
    }
    let vowel = |t: &str| galma_cell(Scope::Jung, t).map_err(|()| "key_meta_err_galma_vowel");
    let g = GalmaAlt {
        jung: vowel(vowel_cell)?,
        jong: galma_cell(Scope::Jong, final_cell).map_err(|()| "key_meta_err_galma_final")?,
        jung_join: vowel(join_cell)?,
    };
    if context_alt_on && !g.is_empty() {
        return Err("key_meta_err_galma_context");
    }
    Ok(Some(g))
}

/// 자모 한 글자를 화면에 보일 호환 자모로(`ᇂ` → `ㅎ`). 표에 없으면 그대로.
pub fn compat_label(scope: Scope, text: &str) -> String {
    text.chars()
        .next()
        .and_then(|c| jamo_catalog::index_of_combo_char(scope, c))
        .and_then(|i| jamo_catalog::entry_at(scope, i))
        .map_or_else(|| text.to_string(), |e| e.compat.to_string())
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
    if let Some(g) = &meta.galma {
        let cells: Vec<String> = [
            ("key_meta_galma_jung", Scope::Jung, &g.jung),
            ("key_meta_galma_jong", Scope::Jong, &g.jong),
            ("key_meta_galma_join", Scope::Jung, &g.jung_join),
        ]
        .into_iter()
        .filter_map(|(k, s, v)| Some(format!("{} {}", rust_i18n::t!(k), compat_label(s, v.as_ref()?))))
        .collect();
        parts.push(if cells.is_empty() {
            rust_i18n::t!("key_meta_galma_off").to_string()
        } else {
            format!("{}({})", rust_i18n::t!("key_meta_galma_name"), cells.join(", "))
        });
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

/// 사본의 표시 이름. 다른 자판이 이미 쓰는 이름이면 「사본」(영어 이름은 copy)과 번호를 붙여
/// 목록에서 원본과 구별되게 한다. 아무도 안 쓰는 이름이면 그대로 둔다.
pub fn copy_display_name(text: &LocalizedText, own_name: &str, registry: &ProfileRegistry) -> LocalizedText {
    let taken: Vec<LocalizedText> = registry
        .list_names()
        .iter()
        .filter(|n| *n != own_name)
        .filter_map(|n| registry.find_raw(n)?.metadata.display_name)
        .collect();
    let clashes = |t: &LocalizedText| {
        let mine = display_texts(t);
        taken.iter().flat_map(display_texts).any(|s| mine.contains(&s))
    };
    if !clashes(text) {
        return text.clone();
    }
    let numbered = |n: usize| match text {
        LocalizedText::Single(s) => {
            // 언어 표시가 없는 이름은 글자를 보고 고른다(`QWERTY` 에 한글이 붙지 않게).
            let word = if s.chars().any(|c| ('가'..='힣').contains(&c)) { "사본" } else { "copy" };
            LocalizedText::Single(with_copy_suffix(s, word, n))
        }
        LocalizedText::Map(m) => LocalizedText::Map(
            m.iter()
                .map(|(lang, s)| {
                    let word = if lang == "ko" { "사본" } else { "copy" };
                    (lang.clone(), with_copy_suffix(s, word, n))
                })
                .collect(),
        ),
    };
    (1..100).map(numbered).find(|t| !clashes(t)).unwrap_or_else(|| text.clone())
}

fn display_texts(text: &LocalizedText) -> Vec<&str> {
    let all: Vec<&str> = match text {
        LocalizedText::Single(s) => vec![s],
        LocalizedText::Map(m) => m.values().map(String::as_str).collect(),
    };
    all.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect()
}

/// `이름 사본`, `이름 사본 2` … 이미 붙은 꼬리는 떼고 다시 붙인다.
fn with_copy_suffix(s: &str, word: &str, n: usize) -> String {
    let s = s.trim();
    if s.is_empty() {
        return String::new();
    }
    let head = s.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
    let base = head.strip_suffix(word).filter(|b| b.ends_with(' ')).map_or(s, str::trim_end);
    if n == 1 { format!("{base} {word}") } else { format!("{base} {word} {n}") }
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
    p.metadata = unim::keystroke::profile::schema::LayoutMetadata::default();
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

/// 자판 유형 선택 목록. `known` 은 알려진 유형들(중복 가능). 돌려주는 값은 정렬·중복 제거한 목록과
/// 현재 값의 위치이고, 목록에 없거나 비어 있으면 위치는 `목록.len()` 이다(= "직접 입력").
pub fn type_choices(known: &[String], current: &str) -> (Vec<String>, usize) {
    let mut list: Vec<String> = known.iter().filter(|t| !t.is_empty()).cloned().collect();
    list.sort();
    list.dedup();
    let idx = list.iter().position(|t| t == current).unwrap_or(list.len());
    (list, idx)
}

/// 상속 대상 선택 목록. 첫 칸은 "상속 없음"(빈 문자열)이다. 알려진 이름은 받은 순서를 지키고,
/// 목록에 없는 현재 값은 끝에 덧붙여 잃지 않게 한다. 돌려주는 위치는 현재 값의 칸.
pub fn inherits_choices(known: &[String], current: &str) -> (Vec<String>, usize) {
    let mut list = vec![String::new()];
    for n in known {
        if !n.is_empty() && !list.contains(n) {
            list.push(n.clone());
        }
    }
    if !current.is_empty() && !list.iter().any(|n| n == current) {
        list.push(current.to_string());
    }
    let idx = list.iter().position(|n| n == current).unwrap_or(0);
    (list, idx)
}

/// 설명 한 줄 요약: 우선 언어 글이 공백뿐이면 건너뛰고 다른 언어를 쓴다. 줄바꿈·연속 공백은 한 칸으로 줄인다.
pub fn one_line_desc(primary: &str, secondary: &str) -> String {
    let one = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let p = one(primary);
    if p.is_empty() { one(secondary) } else { p }
}

/// 태그 입력(쉼표 구분 가능)을 기존 목록에 더한다. 이미 있는 태그는 건너뛴다.
pub fn add_tags(existing: &[String], input: &str) -> Vec<String> {
    let mut out = existing.to_vec();
    for t in parse_tags(input) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// 태그를 `max_cost` 글자 안팎으로 줄 나눔한다. 한 줄에 칩 하나는 항상 들어간다.
/// 돌려주는 값은 줄마다 (태그, 원래 위치).
pub fn wrap_tags(tags: &[String], max_cost: usize) -> Vec<Vec<(String, usize)>> {
    let mut rows: Vec<Vec<(String, usize)>> = Vec::new();
    let mut used = 0usize;
    for (i, t) in tags.iter().enumerate() {
        // 한글 같은 전각 글자는 폭이 두 배로 센다.
        let cost = t.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum::<usize>() + 5;
        if rows.is_empty() || used + cost > max_cost {
            rows.push(Vec::new());
            used = 0;
        }
        rows.last_mut().unwrap().push((t.clone(), i));
        used += cost;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_desc_skips_blank_primary() {
        assert_eq!(one_line_desc("  \n ", "English  desc"), "English desc");
        assert_eq!(one_line_desc("가\n나   다", "x"), "가 나 다");
        assert_eq!(one_line_desc("", ""), "");
    }

    #[test]
    fn copies_get_a_display_name_of_their_own() {
        let dir = std::env::temp_dir().join(format!("unim-studio-copy-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, shown: &str| {
            let mut p = ProfileRegistry::builtin_only().find_raw("ko_3bul390").unwrap();
            p.name = name.into();
            p.metadata.display_name = Some(LocalizedText::Single(shown.into()));
            let json = unim_keymap_common::serializable::to_pretty_json(&p).unwrap();
            std::fs::write(dir.join(format!("{name}.json")), json).unwrap();
        };
        let named = |shown: &str, own: &str| {
            let mut reg = ProfileRegistry::with_user_dir(dir.clone());
            reg.scan();
            copy_display_name(&LocalizedText::Single(shown.into()), own, &reg).resolve("ko").to_string()
        };
        assert_eq!(named("세벌식 390", "a"), "세벌식 390 사본");
        put("a", "세벌식 390 사본");
        assert_eq!(named("세벌식 390", "b"), "세벌식 390 사본 2");
        assert_eq!(named("세벌식 390 사본", "b"), "세벌식 390 사본 2");
        // 같은 파일에 다시 저장하거나 직접 지은 이름이면 건드리지 않는다.
        assert_eq!(named("세벌식 390 사본", "a"), "세벌식 390 사본");
        assert_eq!(named("내 390", "b"), "내 390");
        put("q", "QWERTY-X");
        assert_eq!(named("QWERTY-X", "b"), "QWERTY-X copy");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn type_choices_keep_unknown_current_as_custom() {
        let known: Vec<String> = ["3bul", "2bul", "3bul", ""].iter().map(std::string::ToString::to_string).collect();
        let (list, idx) = type_choices(&known, "2bul");
        assert_eq!(list, vec!["2bul", "3bul"]);
        assert_eq!(idx, 0);
        // 목록에 없는 값은 직접 입력 칸(= len)이 된다. 값 자체는 호출자가 그대로 둔다.
        let (list, idx) = type_choices(&known, "my-type");
        assert_eq!(idx, list.len());
        let (_, idx) = type_choices(&known, "");
        assert_eq!(idx, 2);
    }

    #[test]
    fn inherits_choices_preserve_current() {
        let known: Vec<String> = ["ko_a", "ko_b"].iter().map(std::string::ToString::to_string).collect();
        let (list, idx) = inherits_choices(&known, "");
        assert_eq!((list.clone(), idx), (vec![String::new(), "ko_a".into(), "ko_b".into()], 0));
        let (_, idx) = inherits_choices(&known, "ko_b");
        assert_eq!(idx, 2);
        // 목록에 없는 기존 값은 끝에 보존한다.
        let (list, idx) = inherits_choices(&known, "gone");
        assert_eq!(list.last().map(String::as_str), Some("gone"));
        assert_eq!(idx, list.len() - 1);
    }

    #[test]
    fn tags_add_dedup_and_wrap() {
        let base = vec!["a".to_string(), "b".to_string()];
        assert_eq!(add_tags(&base, " b, c ,, d"), vec!["a", "b", "c", "d"]);
        assert_eq!(add_tags(&base, "  "), base);
        let tags: Vec<String> = (0..6).map(|i| format!("tag-number-{i}")).collect();
        let rows = wrap_tags(&tags, 40);
        assert!(rows.len() > 1);
        assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), 6);
        assert_eq!(rows[0][0].1, 0);
        assert_eq!(wrap_tags(&[], 40), [] as [std::vec::Vec<(std::string::String, usize)>; 0]);
        // 전각 글자는 두 배로 센다: 같은 글자 수라도 한글 태그가 먼저 줄을 바꾼다.
        let ascii: Vec<String> = vec!["abcdef".into(); 3];
        let hangul: Vec<String> = vec!["가나다라마바".into(); 3];
        assert_eq!(wrap_tags(&ascii, 34).len(), 1);
        assert_eq!(wrap_tags(&hangul, 34).len(), 2);
        // 아주 긴 태그 하나도 한 줄에 칩 하나는 들어간다.
        assert_eq!(wrap_tags(&["x".repeat(200)], 34).len(), 1);
    }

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
    fn galma_input_is_normalized_and_checked() {
        let g = parse_galma(true, false, ["", "ㅎ", "ㅣ"]).unwrap().unwrap();
        assert_eq!((g.jung, g.jong.as_deref(), g.jung_join.as_deref()), (None, Some("\u{11C2}"), Some("ㅣ")));
        assert_eq!(parse_galma(false, true, ["x", "x", "x"]), Ok(None));
        // 모두 비우면 끄는 표시라 `context_alt` 와 함께 있어도 된다.
        assert_eq!(parse_galma(true, true, ["", "", ""]), Ok(Some(GalmaAlt::default())));
        assert_eq!(parse_galma(true, false, ["ㅎ", "", ""]), Err("key_meta_err_galma_vowel"));
        assert_eq!(parse_galma(true, false, ["", "ㅏ", ""]), Err("key_meta_err_galma_final"));
        assert_eq!(parse_galma(true, true, ["", "ㅎ", ""]), Err("key_meta_err_galma_context"));
        assert_eq!(compat_label(Scope::Jong, "\u{11C2}"), "ㅎ");
    }

    #[test]
    fn combo_scope_inference() {
        assert!(infer_combo_scope('ㄱ') == Some(Scope::Cho));
        assert!(infer_combo_scope('ㅗ') == Some(Scope::Jung));
        assert!(infer_combo_scope('\u{11A8}').is_some());
        assert!(infer_combo_scope('a').is_none());
    }
}
