pub mod category;
pub mod english;
pub mod keyboard_map;
pub mod keystrokes_to_korean;
pub mod korean_to_keystrokes;
pub mod profile;

pub use english::{cached_english_keymap, english_layout_doc, resolve_english_layout, user_english_layouts};
pub use keyboard_map::{EnglishKeymap, Key, KeyboardMap, Keystroke};

/// 사용자 자판 폴더의 지문을 다시 확인하는 최소 간격.
pub const FP_RECHECK: std::time::Duration = std::time::Duration::from_secs(1);

const EN_QWERTY: &str = include_str!("keymap/en_qwerty.json");
const EN_DVORAK: &str = include_str!("keymap/en_dvorak.json");
const EN_COLEMAK: &str = include_str!("keymap/en_colemak.json");
const EN_COLEMAK_DH: &str = include_str!("keymap/en_colemak_dh.json");
const EN_WORKMAN: &str = include_str!("keymap/en_workman.json");
const KO_2BULSTD: &str = include_str!("keymap/ko_2bulstd.json");
const KO_2BUL_NOSHIFT: &str = include_str!("keymap/ko_2bul_noshift.json");
const KO_3BUL390: &str = include_str!("keymap/ko_3bul390.json");
const KO_3BUL391: &str = include_str!("keymap/ko_3bul391.json");
const KO_3BUL_NOSHIFT: &str = include_str!("keymap/ko_3bul_noshift.json");
const KO_ANMATAE: &str = include_str!("keymap/ko_3bul_anmatae.json");
const KO_3BUL_P3: &str = include_str!("keymap/ko_3bul_p3.json");
const KO_3BUL_P2: &str = include_str!("keymap/ko_3bul_p2.json");
const KO_3BUL_SIN3_P2: &str = include_str!("keymap/ko_3bul_sin3_p2.json");
const KO_3BUL_87: &str = include_str!("keymap/ko_3bul_87.json");
const KO_3BUL_89: &str = include_str!("keymap/ko_3bul_89.json");
const KO_3BUL_SUN1990: &str = include_str!("keymap/ko_3bul_sun1990.json");
const KO_3BUL_95: &str = include_str!("keymap/ko_3bul_95.json");
const KO_3BUL_2011: &str = include_str!("keymap/ko_3bul_2011.json");
const KO_3BUL_2012: &str = include_str!("keymap/ko_3bul_2012.json");
const KO_3BUL_314: &str = include_str!("keymap/ko_3bul_314.json");
const KO_3BUL_2014: &str = include_str!("keymap/ko_3bul_2014.json");
const KO_3BUL_2015: &str = include_str!("keymap/ko_3bul_2015.json");
const KO_3BUL_2015M: &str = include_str!("keymap/ko_3bul_2015m.json");
const KO_3BUL_2015P: &str = include_str!("keymap/ko_3bul_2015p.json");
const KO_3BUL_18NA: &str = include_str!("keymap/ko_3bul_18na.json");
const KO_3BUL_SIN3_1995: &str = include_str!("keymap/ko_3bul_sin3_1995.json");
const KO_3BUL_SIN3_2003: &str = include_str!("keymap/ko_3bul_sin3_2003.json");
const KO_3BUL_SIN3_2012: &str = include_str!("keymap/ko_3bul_sin3_2012.json");
const KO_3BUL_SIN3_2015: &str = include_str!("keymap/ko_3bul_sin3_2015.json");

#[must_use]
pub fn get_keymap_json(name: &str) -> &'static str {
    match name {
        "en_qwerty" => EN_QWERTY,
        "en_dvorak" => EN_DVORAK,
        "en_colemak" => EN_COLEMAK,
        "en_colemak_dh" => EN_COLEMAK_DH,
        "en_workman" => EN_WORKMAN,
        "ko_2bul_noshift" | "2bul_noshift" => KO_2BUL_NOSHIFT,
        "ko_3bul390" | "390" | "3bul390" => KO_3BUL390,
        "ko_3bul391" | "391" | "3bul391" => KO_3BUL391,
        "ko_3bul_noshift" | "noshift" | "3bul_noshift" => KO_3BUL_NOSHIFT,
        "ko_3bul_anmatae" | "ko_anmatae" | "anmatae" | "anmatae_2003" => KO_ANMATAE,
        "ko_3bul_p3" => KO_3BUL_P3,
        "ko_3bul_p2" => KO_3BUL_P2,
        "ko_3bul_sin3_p2" => KO_3BUL_SIN3_P2,
        "ko_3bul_87" => KO_3BUL_87,
        "ko_3bul_89" => KO_3BUL_89,
        "ko_3bul_sun1990" => KO_3BUL_SUN1990,
        "ko_3bul_95" => KO_3BUL_95,
        "ko_3bul_2011" => KO_3BUL_2011,
        "ko_3bul_2012" => KO_3BUL_2012,
        "ko_3bul_314" => KO_3BUL_314,
        "ko_3bul_2014" => KO_3BUL_2014,
        "ko_3bul_2015" => KO_3BUL_2015,
        "ko_3bul_2015m" => KO_3BUL_2015M,
        "ko_3bul_2015p" => KO_3BUL_2015P,
        "ko_3bul_18na" => KO_3BUL_18NA,
        "ko_3bul_sin3_1995" => KO_3BUL_SIN3_1995,
        "ko_3bul_sin3_2003" => KO_3BUL_SIN3_2003,
        "ko_3bul_sin3_2012" => KO_3BUL_SIN3_2012,
        "ko_3bul_sin3_2015" => KO_3BUL_SIN3_2015,
        // "ko_2bulstd" | "2bul" 과 모르는 이름은 표준 두벌식
        _ => KO_2BULSTD,
    }
}

use crate::hangul::input_context::{ComposerType, HangulInputContext};

// ── 사용자 자판 해석 ─────────────────────────────────────────────────────────
//
// `get_keymap_json` 은 내장 이름만 알고 모르는 이름은 두벌식으로 떨어뜨린다. 사용자가
// `~/.config/unim/layouts/` 에 만든 자판(`my390` 등)은 한글 컨텍스트(`build_korean_context`)
// 에서는 레지스트리로 제대로 해석되지만, 키→자모 맵·key_meta·3벌식 여부는 이 함수로
// 같은 프로필에서 나와야 한다. 내장 이름(사용자 덮어쓰기 없음)은 기존 정적 JSON 경로를
// 그대로 타서 바이트 동일하다.

/// 한 자판 이름을 해석한 결과 — 키→자모 맵, `key_meta` 맵, 3벌식 여부.
pub struct ResolvedKoreanKeymap {
    pub keyboard_map: std::collections::HashMap<char, crate::hangul::jamo::JamoEnum>,
    pub key_meta: std::collections::HashMap<char, profile::KeyMeta>,
    pub is_three_bul: bool,
    /// 자모가 없는 자리의 글자: 영문 자판이 내는 글자 → 한글 상태에서 나오는 QWERTY 자리의 글자. 둘이 같으면
    /// 넣지 않는다. 엔진(`korean_key_char`)과 글자열 변환이 같은 부호를 내게 한다.
    pub symbols: std::collections::HashMap<char, char>,
    /// 조합 규칙 `(앞, 뒤, 결과)` 전부 — 기본 `combinations` + 모든 규칙세트의 조합·재해석.
    /// 키열 탐색(`typefix::syllable_keystrokes`)의 가지치기용이라 비활성 규칙세트도 포함한다.
    pub combos: Vec<(String, String, String)>,
}

fn collect_combos(p: &profile::LayoutProfile) -> Vec<(String, String, String)> {
    let mut v: Vec<(String, String, String)> = Vec::new();
    let mut push = |t: &profile::RawTriple| {
        v.push((t.first.clone(), t.second.clone(), t.result.clone()));
    };
    if let Some(c) = &p.combinations {
        c.cho.iter().chain(&c.jung).chain(&c.jong).for_each(&mut push);
    }
    for rs in p.rule_sets.values() {
        rs.combinations.iter().for_each(&mut push);
    }
    for rs in p.rule_sets.values() {
        for r in &rs.reinterpret {
            v.push((r.from.clone(), r.input.clone(), r.to.clone()));
        }
    }
    v
}

/// 사용자 디렉토리에 같은 이름의 프로필이 있으면 `inherits` 를 해석한 프로필을 돌려준다.
/// 내장 이름이거나 없는 이름이면 `None`(= 정적 내장 경로).
fn resolve_user_profile(
    registry: &profile::ProfileRegistry,
    name: &str,
) -> Option<profile::LayoutProfile> {
    let normalized = crate::layout::normalize_korean_layout_name(name);
    // 컨텍스트 구성(`build_korean_context`)과 같게 정규화한 이름만 조회한다 —
    // 날 별칭(`3bul390`)으로 키맵은 사용자 파일, 조합은 내장이 되는 어긋남을 막는다.
    let found = normalized.as_str();
    if !registry.is_user_override(found) {
        return None;
    }
    let raw = registry.find_raw(found)?;
    match profile::resolve_inherits(&raw, registry) {
        Ok(p) => Some(p),
        // 명세 위반(v4 검증 실패)이면 한글 컨텍스트(`build_korean_context`)도 정적 폴백으로 가므로
        // 키맵도 정적 경로로 맞춘다 — 사용자 키맵 + 폴백 조합기가 섞이지 않게.
        Err(e @ profile::InheritError::Invalid { .. }) => {
            eprintln!("[UNIM] 프로필 '{found}' 검증 실패: {e} → 내장 경로로 폴백");
            None
        }
        Err(e) => {
            eprintln!("[UNIM] 프로필 '{found}' inherits 해석 실패: {e} → 상속 없이 사용");
            Some(raw)
        }
    }
}

/// `{"layout": ...}` 문서 — 자판 맵 생성기가 읽는 최소 형태.
fn layout_doc(p: &profile::LayoutProfile) -> serde_json::Value {
    serde_json::json!({ "layout": serde_json::to_value(&p.layout).unwrap_or_default() })
}

/// 한국어 자판 이름이 3벌식인지 — 사용자 프로필은 `type`, 내장은 기존 이름 규칙.
#[must_use]
pub fn korean_is_three_bul_with(registry: &profile::ProfileRegistry, korean_layout: &str) -> bool {
    match resolve_user_profile(registry, korean_layout) {
        Some(p) => p.is_three_bul(),
        None => crate::layout::is_sebeolsik_layout(korean_layout),
    }
}

/// [`korean_is_three_bul_with`] 의 기본 레지스트리 버전.
#[must_use]
pub fn korean_is_three_bul(korean_layout: &str) -> bool {
    korean_is_three_bul_with(&profile::ProfileRegistry::new(), korean_layout)
}

/// 한국어 자판·영문 자판 키맵 이름으로 키→자모 맵과 `key_meta`·3벌식 여부를 만든다.
/// `english_keymap_name` 은 `config::english_layout_keymap_name` 의 결과.
#[must_use]
pub fn resolve_korean_keymap_with(
    registry: &profile::ProfileRegistry,
    korean_layout: &str,
    english_keymap_name: &str,
) -> ResolvedKoreanKeymap {
    resolve_korean_keymap_with_rules(registry, korean_layout, english_keymap_name, None)
}

/// [`resolve_korean_keymap_with`] 에 설정의 `active_rule_sets` override 를 더한 판.
/// `Some(list)` 면 프로필 기본값 대신 그 목록으로 `key_meta` 를 만든다 — `build_korean_context` 와
/// 같은 해석(없으면 `None` = 프로필 기본값)이라 엔진 조합과 `key_meta` 가 어긋나지 않는다.
pub fn resolve_korean_keymap_with_rules(
    registry: &profile::ProfileRegistry,
    korean_layout: &str,
    english_keymap_name: &str,
    active_override: Option<&[String]>,
) -> ResolvedKoreanKeymap {
    let key_meta_of = |p: &profile::LayoutProfile| match active_override {
        Some(list) => {
            let mut p = p.clone();
            p.active_rule_sets = Some(list.to_vec());
            profile::build_key_meta_char_map(&p)
        }
        None => profile::build_key_meta_char_map(p),
    };
    let ko_user = resolve_user_profile(registry, korean_layout);

    let (is_three_bul, ko_doc, key_meta, combos) = if let Some(p) = &ko_user { (
        p.is_three_bul(),
        layout_doc(p),
        key_meta_of(p),
        collect_combos(p),
    ) } else {
        let json = get_keymap_json(korean_layout);
        let doc = serde_json::from_str(json).unwrap_or_default();
        // 내장 자판도 `inherits` 를 풀어야 조합 목록에 부모 조합이 들어간다
        // (상속 없는 내장은 그대로라 바이트 동일). 키 배열은 내장 JSON 이 다 적고 있다.
        let parsed = profile::parse_profile_str(json).ok().map(|p| {
            if p.inherits.is_none() {
                return p;
            }
            match profile::resolve_inherits(&p, registry) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[UNIM] 내장 프로필 '{}' 상속 해석 실패: {e} → 상속 없이 사용", p.name);
                    p
                }
            }
        });
        let meta = match &parsed {
            Some(p) => key_meta_of(p),
            None => std::collections::HashMap::new(),
        };
        let combos = parsed.as_ref().map(collect_combos).unwrap_or_default();
        (crate::layout::is_sebeolsik_layout(korean_layout), doc, meta, combos)
    };
    let en_doc = english_layout_doc(registry, english_keymap_name);

    let keyboard_map = KeyboardMap::create_keyboard_map_from_values(&en_doc, &ko_doc, is_three_bul);
    let key_meta = key_meta_by_position(key_meta, &en_doc);
    let symbols = symbols_by_position(&en_doc, |c| keyboard_map.contains_key(&c));
    ResolvedKoreanKeymap {
        keyboard_map,
        key_meta,
        is_three_bul,
        symbols,
        combos,
    }
}

/// 내장 QWERTY 배열 — `key_meta` 글쇠 이름의 기준.
static QWERTY_DOC: std::sync::LazyLock<serde_json::Value> =
    std::sync::LazyLock::new(|| serde_json::from_str(get_keymap_json("en_qwerty")).unwrap_or_default());

/// 자리마다 (QWERTY 글자, 지금 영문 자판의 글자).
fn chars_by_position(en_doc: &serde_json::Value) -> Vec<(char, Option<char>)> {
    let cell = |doc: &serde_json::Value, case: &str, row: &str, i: usize| -> Option<char> {
        doc["layout"][case][row].get(i)?.as_str()?.chars().next()
    };
    let mut out = Vec::new();
    for case in ["lower", "upper"] {
        for row in ["1st", "2nd", "3rd", "4th"] {
            let len = QWERTY_DOC["layout"][case][row].as_array().map_or(0, Vec::len);
            out.extend((0..len).filter_map(|i| Some((cell(&QWERTY_DOC, case, row, i)?, cell(en_doc, case, row, i)))));
        }
    }
    out
}

/// [`ResolvedKoreanKeymap::symbols`] 를 만든다. 두 자리에서 나오는 글자는 어느 자리인지 알 수 없어 빼고,
/// 빈칸은 글의 띄어쓰기라 바꾸지 않는다.
fn symbols_by_position(
    en_doc: &serde_json::Value,
    mapped: impl Fn(char) -> bool,
) -> std::collections::HashMap<char, char> {
    let mut places: std::collections::HashMap<char, Option<char>> = std::collections::HashMap::new();
    for (place, typed) in chars_by_position(en_doc) {
        if let Some(typed) = typed.filter(|&c| c != ' ' && !mapped(c)) {
            places.entry(typed).and_modify(|p| *p = None).or_insert(Some(place));
        }
    }
    places.into_iter().filter_map(|(typed, place)| Some((typed, place.filter(|&p| p != typed)?))).collect()
}

/// `key_meta` 의 글쇠 이름은 QWERTY 자리 이름이다(`LAYOUT_PROFILE_V5.md` §3). 엔진은 영문 자판이 낸
/// 글자로 키를 찾으므로, 그 자리에서 지금 영문 자판이 내는 글자로 옮긴다. QWERTY 면 그대로다.
/// 지금 영문 자판에 그 자리가 없으면 칠 수 없는 글쇠라 버린다.
fn key_meta_by_position(
    meta: std::collections::HashMap<char, profile::KeyMeta>,
    en_doc: &serde_json::Value,
) -> std::collections::HashMap<char, profile::KeyMeta> {
    if meta.is_empty() {
        return meta;
    }
    let to_en: std::collections::HashMap<char, Option<char>> = chars_by_position(en_doc).into_iter().collect();
    meta.into_iter()
        .filter_map(|(k, v)| Some((to_en.get(&k).copied().unwrap_or(Some(k))?, v)))
        .collect()
}

/// [`resolve_korean_keymap_with`] 의 기본 레지스트리(`~/.config/unim/layouts/`) 버전.
#[must_use]
pub fn resolve_korean_keymap(korean_layout: &str, english_keymap_name: &str) -> ResolvedKoreanKeymap {
    resolve_korean_keymap_with(&profile::ProfileRegistry::new(), korean_layout, english_keymap_name)
}


/// Converts a string to a vector of `Keystroke`s based on a given keyboard layout.
#[must_use]
pub fn string_to_keystrokes(s: &str, _layout: &str) -> Vec<Keystroke> {
    // This is a simplified version. For now, we assume standard mapping or raw chars.
    // In a full implementation, this would use a reverse keymap for the English layout.
    s.chars()
        .map(|c| Keystroke {
            key: Key::Raw(c),
            shifted: c.is_uppercase(),
        })
        .collect()
}

/// Converts a vector of `Keystroke`s to a string based on a given keyboard layout.
#[must_use]
pub fn keystrokes_to_string(keystrokes: &[Keystroke], layout: &str) -> String {
    let is_three_bul = layout.starts_with("ko_3");
    let composer_type = if is_three_bul {
        ComposerType::ThreeBul
    } else {
        ComposerType::TwoBul
    };

    let mut context = HangulInputContext::new(composer_type);

    let en_json = get_keymap_json(if layout.contains("dvorak") {
        "en_dvorak"
    } else {
        "en_qwerty"
    });
    let ko_json = get_keymap_json(layout);

    let keyboard_map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, is_three_bul);

    for ks in keystrokes {
        match ks.key {
            Key::Raw(c) | Key::Char(c) => {
                if let Some(jamo) = keyboard_map.get(&c) {
                    context.process_jamo(*jamo);
                } else {
                    context.append_to_committed(c);
                }
            }
            Key::Ctrl(_) => {}
        }
    }

    context.commit();
    context.get_committed().to_string()
}

#[cfg(test)]
mod tests {
    /// 사용자 폴더의 내장 복사본은 내장과 같은 키 맵·`key_meta`·3벌식 판정을 낸다.
    /// (레지스트리를 직접 지정해 환경변수 경합 없이 검증)
    #[test]
    fn user_copy_resolves_same_as_builtin() {
        let dir = std::env::temp_dir().join(format!("unim-ks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let json = KO_3BUL390.replacen("\"name\": \"3bul390\"", "\"name\": \"my390\"", 1);
        assert!(json.contains("my390"));
        std::fs::write(dir.join("my390.json"), json).unwrap();
        let reg = profile::ProfileRegistry::with_user_dir(dir.clone());

        let b = resolve_korean_keymap_with(&reg, "ko_3bul390", "en_qwerty");
        let u = resolve_korean_keymap_with(&reg, "my390", "en_qwerty");
        assert!(b.is_three_bul && u.is_three_bul);
        assert_eq!(b.keyboard_map, u.keyboard_map);
        assert_eq!(b.key_meta.len(), u.key_meta.len());
        assert!(!u.key_meta.is_empty(), "vowel_strict 등 key_meta 가 있어야 함");
        // 2벌식 사용자 자판은 3벌식으로 오판되지 않는다.
        let two = KO_2BULSTD.replacen("\"name\": \"2bulstd\"", "\"name\": \"my2bul\"", 1);
        std::fs::write(dir.join("my2bul.json"), two).unwrap();
        let reg = profile::ProfileRegistry::with_user_dir(dir.clone());
        assert!(!korean_is_three_bul_with(&reg, "my2bul"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;
    use crate::keystroke::profile::builtin::BUILTIN_NAMES;

    /// T1-A: `BUILTIN_NAMES`의 모든 한국어 항목이 `_ => KO_2BULSTD` 폴백을 거치지 않음.
    /// `ko_2bulstd` 자체는 `KO_2BULSTD` 내용을 반환하므로 제외하고, 그 외 한국어 빌트인은
    /// 두벌식 JSON과 다른 내용을 반환해야 한다 (이름 필드로 식별).
    #[test]
    fn all_korean_builtins_avoid_2bulstd_fallback() {
        for name in BUILTIN_NAMES {
            if !name.starts_with("ko_") {
                continue;
            }
            let json = get_keymap_json(name);
            if name == "ko_2bulstd" {
                assert!(
                    json.contains("\"2bulstd\""),
                    "ko_2bulstd should map to KO_2BULSTD content"
                );
            } else {
                assert!(
                    json != KO_2BULSTD,
                    "korean builtin '{name}' fell back to KO_2BULSTD",
                );
            }
        }
    }

    /// T1-D: 4축 정합성 — `BUILTIN_NAMES` 전수에 대해
    /// (a) `get_keymap_json(name) != KO_2BULSTD` (영문/한글 모두 fallback 미발생)
    /// (b) `profile::get_builtin_json(name).is_some()`
    /// (c) 프로필 JSON parse 가능 + `schema_version` 1..=MAX
    /// (d) `combinations` 필드가 있는 경우 비어있지 않은 구조 (한글 빌트인 4종)
    ///     영문 빌트인 5종은 `combinations` 없음을 허용.
    ///
    /// 한 종이라도 누락되면 즉시 회귀로 차단. 영문(`en_workman` 등) 미커버 갭을 막는다.
    /// 내장 두벌식 순아래의 정적 경로: 2벌식, 상속한 조합 + noshift 조합이 모두 실린다.
    /// 명세 위반 사용자 자판은 정적 경로로 폴백한다(사용자 키맵 + 폴백 조합기가 섞이지 않게).
    #[test]
    fn noshift_static_path_and_invalid_user_fallback() {
        let reg = profile::ProfileRegistry::builtin_only();
        let r = resolve_korean_keymap_with(&reg, "ko_2bul_noshift", "en_qwerty");
        assert!(!r.is_three_bul);
        let has = |a: &str, b: &str, c: &str| r.combos.iter().any(|t| t == &(a.into(), b.into(), c.into()));
        assert!(has("ㅗ", "ㅏ", "ㅘ"), "2bulstd 상속분");
        assert!(has("ㄱ", "ㄱ", "ㄲ") && has("ㅕ", "ㅣ", "ㅖ"), "noshift 규칙");

        let dir = std::env::temp_dir().join(format!("unim-ks-invalid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("bad3.json"),
            r#"{"schema_version":4,"language":"korean","name":"bad3","type":"3bul",
                "inherits":"ko_3bul390","layout":{"upper":{},"lower":{}},"supports_vowel_pull":true}"#,
        )
        .unwrap();
        let mut ureg = profile::ProfileRegistry::with_user_dir(dir.clone());
        ureg.scan();
        assert!(ureg.is_user_override("bad3"));
        assert!(resolve_user_profile(&ureg, "bad3").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_names_full_4axis_integrity() {
        use crate::keystroke::profile::builtin::get_builtin_json;
        use crate::keystroke::profile::loader::parse_profile_str;

        for name in BUILTIN_NAMES {
            // (a) keymap fallback 차단 — KO_2BULSTD와 내용이 같으면 ko_2bulstd 본인뿐.
            let keymap = get_keymap_json(name);
            if name == "ko_2bulstd" {
                assert_eq!(
                    keymap, KO_2BULSTD,
                    "ko_2bulstd must map to KO_2BULSTD content",
                );
            } else {
                assert_ne!(
                    keymap, KO_2BULSTD,
                    "builtin '{name}' fell back to KO_2BULSTD via get_keymap_json",
                );
            }

            // (b) profile builtin arm 존재
            let profile_json = get_builtin_json(name)
                .unwrap_or_else(|| panic!("builtin '{name}' missing get_builtin_json arm"));
            assert!(
                !profile_json.is_empty(),
                "{name}: profile JSON must be non-empty"
            );

            // (c) v1+ profile parse 가능 + schema_version >= 1 (v0 schema는 거부)
            let profile = parse_profile_str(profile_json)
                .unwrap_or_else(|e| panic!("builtin '{name}' profile parse failed: {e}"));
            assert!(
                (1..=profile::MAX_SCHEMA_VERSION).contains(&profile.schema_version),
                "{name}: profile must declare a supported schema_version (was {}, v0 schema is rejected)",
                profile.schema_version
            );

            // (d) 한글 빌트인은 combinations 필드 보유(상속하는 내장은 base 에서 받음), 영문은 없음 허용
            if name.starts_with("ko_") {
                assert!(
                    profile.combinations.is_some() || profile.inherits.is_some(),
                    "{name}: korean builtin must have combinations or inherit them"
                );
            }
        }
    }

}
