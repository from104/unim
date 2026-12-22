//! `LayoutProfile` ↔ JSON 직렬화 헬퍼.
//!
//! `unim::keystroke::profile::RawProfile`은 `Serialize` derive를 갖고 있어 직접
//! JSON으로 쓸 수 있다. 본 모듈은 (1) 런타임 표현 `LayoutProfile`을 `RawProfile`
//! 형태로 역변환하고 (2) 사용자 디렉토리(`~/.config/unim/layouts/{name}.json`)에
//! 저장하는 얇은 래퍼다.
//!
//! 라운드트립 보장:
//! - 빈 `metadata/rule_sets`는 None으로 환원되어 출력 JSON에 노출되지 않는다.
//! - deprecated 필드(`reinterpret`/`scope`/`bidirectional_combine`/`chord_window_ms`)는
//!   `#[serde(skip_serializing)]`로 본체에서 제외됨.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use unim::keystroke::profile::schema::RawProfile;
use unim::keystroke::profile::{
    build_combined_jamo_map, parse_profile_str, resolve_active_rule_set_names, resolve_inherits,
    unpack_lone_double_problem, unpack_lone_double_targets, vowel_pull_problem, LayoutMetadata, LayoutProfile, ProfileRegistry, RuleSet,
};

/// 사용자 자판 폴더 — 엔진의 `ProfileRegistry` 가 읽는 곳과 같다
/// (`UNIM_CONFIG_DIR` 가 있으면 그 아래, 없으면 `dirs::config_dir()` 의 `unim/layouts/`).
#[must_use]
pub fn layout_user_dir() -> Option<PathBuf> {
    unim::paths::config_dir().map(|p| p.join("unim").join("layouts"))
}

/// 프로필 이름이 파일 이름으로 안전한지 — 경로 구분자·`..`·빈 값·허용 밖 문자를 거부한다.
///
/// 허용: 영문 대소문자·숫자·`_`·`-` (1~64자). 저장 경계에서 마지막으로 막는 검증이라
/// 다이얼로그 쪽 검사가 빠져도 `../x` 같은 이름으로 폴더 밖에 쓰지 못한다.
#[must_use]
pub fn is_valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 이름이 자판 폴더 **안**의 파일 이름으로 안전한지 — 경로 구분자·`..`·NUL·제어문자·선행 점·
/// 빈 값만 거른다. 옛 버전이 만든 허용 밖 문자(한글·공백·별칭 등) 이름의 기존 자판을
/// 제자리 저장할 수 있게 [`is_valid_profile_name`] 보다 느슨하다(새 이름은 UI 쪽이 엄격 검사).
#[must_use]
pub fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.contains("..")
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// 사용자 디렉토리의 표준 키맵 저장 위치 — `{layouts}/{name}.json`.
///
/// 이름이 [`is_safe_file_name`] 을 통과하지 못하면 `None`. 결과 디렉토리는 호출자가
/// 필요 시 생성해야 한다.
#[must_use]
pub fn layout_user_path(name: &str) -> Option<PathBuf> {
    if !is_safe_file_name(name) {
        return None;
    }
    layout_user_dir().map(|d| d.join(format!("{name}.json")))
}

/// `LayoutProfile`을 `RawProfile`로 역변환.
///
/// 빈 `metadata/rule_sets`는 None으로 정규화해 직렬화 결과에서 누락되게 한다.
#[must_use]
pub fn to_raw(profile: &LayoutProfile) -> RawProfile {
    let metadata = if is_metadata_empty(&profile.metadata) {
        None
    } else {
        Some(profile.metadata.clone())
    };
    let rule_sets: Option<BTreeMap<String, RuleSet>> = if profile.rule_sets.is_empty() {
        None
    } else {
        Some(profile.rule_sets.clone())
    };

    RawProfile {
        language: profile.language.clone(),
        name: profile.name.clone(),
        r#type: profile.layout_type.clone(),
        layout: profile.layout.clone(),
        // v4 필드를 쓰면 버전을 4 이상으로 올려 저장한다(낮은 버전 + v4 필드는 로더가 거부).
        schema_version: Some(if profile.supports_vowel_pull.is_some()
            || profile.unpack_lone_double_on_space.is_some()
        {
            profile.schema_version.max(4)
        } else {
            profile.schema_version
        }),
        metadata,
        inherits: profile.inherits.clone(),
        combinations: profile.combinations.clone(),
        rule_sets,
        active_rule_sets: profile.active_rule_sets.clone(),
        key_meta: profile.key_meta.clone(),
        supports_moachigi: profile.moachigi.is_some(),
        bidirectional_combine: false,
        chord_window_ms: 0,
        supports_vowel_pull: profile.supports_vowel_pull,
        unpack_lone_double_on_space: profile.unpack_lone_double_on_space,
    }
}

/// `LayoutProfile`을 pretty JSON 문자열로.
///
/// # Errors
///
/// 실패하면 `serde_json::Error` 를 돌려준다.
pub fn to_pretty_json(profile: &LayoutProfile) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&to_raw(profile))
}

/// 사용자 디렉토리에 키맵을 저장. 디렉토리가 없으면 생성.
///
/// `unim::atomic_io::atomic_write`로 같은 디렉터리에 프로세스 고유 tmp 파일을
/// 쓴 뒤 `rename`으로 교체하는 원자적 저장을 사용한다(`config.rs`/
/// `typefix_userdict.rs`/`typefix_blacklist.rs`와 동일한 공유 헬퍼). 저장
/// 도중 전원 단절·OOM-kill이 발생해도 잘린 JSON이 남지 않는다
/// (GAP-config-durability-and-write-races-01).
///
/// # Errors
///
/// 실패하면 `SaveError` 를 돌려준다.
pub fn save_profile_json(profile: &LayoutProfile) -> Result<PathBuf, SaveError> {
    if !is_safe_file_name(&profile.name) {
        return Err(SaveError::InvalidName(profile.name.clone()));
    }
    let path = layout_user_path(&profile.name).ok_or(SaveError::NoConfigDir)?;
    let json = to_pretty_json(profile).map_err(SaveError::Encode)?;
    unim::atomic_io::atomic_write(&path, json).map_err(SaveError::Io)?;
    Ok(path)
}

/// 저장 전 검증 — 엔진이 이 프로필을 거부할지 미리 본다.
///
/// 저장될 JSON 을 엔진과 같은 경로(`parse_profile_str` → `inherits` 해석 → 조합 맵 빌드)로 한 번
/// 돌려 본다. 엔진처럼 실제 활성 규칙 세트만 빌드한다 — 꺼진 세트의 문제는 막지 않고
/// [`inactive_rule_set_warning`] 이 따로 알린다.
/// 거부 사유(옛한글 미지원·알 수 없는 자모·상속 대상 없음 등)를 사람이 읽을 문장으로 돌려준다.
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn validate_profile(profile: &LayoutProfile, registry: &ProfileRegistry) -> Result<(), String> {
    let json = to_pretty_json(profile).map_err(|e| e.to_string())?;
    let parsed = parse_profile_str(&json).map_err(|e| e.to_string())?;
    let resolved = resolve_inherits(&parsed, registry).map_err(|e| e.to_string())?;
    build_combined_jamo_map(&resolved).map_err(|e| e.to_string())?;
    // 끌어오기를 켰는데 대상 쌍초성 규칙이 없으면 엔진은 끌어오기만 끈다 — 저장 전에 알린다.
    if let Some(problem) = vowel_pull_problem(&resolved) {
        return Err(problem);
    }
    // 홀로 쌍자음 풀어쓰기를 켰는데 대상 쌍초성 규칙이 없으면 엔진은 값을 무시한다. 단 지금 꺼진
    // 규칙 세트에 대상 규칙이 있으면 사용자가 그 세트를 켜는 순간 동작하므로 막지 않고
    // [`unpack_lone_double_needs_rule_set`] 이 알린다.
    if let Some(problem) = unpack_lone_double_problem(&resolved)
        && !has_unpack_targets_in_inactive_sets(&resolved) {
            return Err(problem);
        }
    Ok(())
}

/// 꺼진 규칙 세트 하나를 (지금 켜진 세트에 더해) 켜면 홀로 쌍자음 풀어쓰기 대상 쌍초성 규칙이 생기는지.
///
/// 세트를 하나씩 따로 켜 본다. 한꺼번에 켜면 깨진 다른 꺼진 세트 하나 때문에 조합 맵 빌드가 실패해
/// 멀쩡한 쌍초성 세트까지 못 찾는다(깨진 세트는 [`inactive_rule_set_warning`] 이 따로 알린다).
fn has_unpack_targets_in_inactive_sets(resolved: &LayoutProfile) -> bool {
    let active = resolve_active_rule_set_names(resolved);
    resolved
        .rule_sets
        .keys()
        .filter(|name| !active.contains(name))
        .any(|name| {
            let mut one = resolved.clone();
            let mut list = active.clone();
            list.push(name.clone());
            one.active_rule_sets = Some(list);
            !unpack_lone_double_targets(&one).is_empty()
        })
}

/// 홀로 쌍자음 풀어쓰기를 켰는데 지금 활성 규칙 세트에는 대상이 없고 꺼진 규칙 세트에만 있으면
/// 그 사실을 알린다(저장은 허용). 해당 없으면 `None`.
#[must_use]
pub fn unpack_lone_double_needs_rule_set(
    profile: &LayoutProfile,
    registry: &ProfileRegistry,
) -> Option<String> {
    let json = to_pretty_json(profile).ok()?;
    let parsed = parse_profile_str(&json).ok()?;
    let resolved = resolve_inherits(&parsed, registry).ok()?;
    let problem = unpack_lone_double_problem(&resolved)?;
    has_unpack_targets_in_inactive_sets(&resolved).then_some(problem)
}

/// 꺼진 규칙 세트까지 켠다고 가정해 빌드했을 때의 거부 사유. 실제 활성 세트가 멀쩡한데(저장·가져오기는
/// 허용) 꺼진 세트만 깨졌으면 `Some` — 켜는 순간 터질 수 있다는 경고용이다. 문제가 없으면 `None`.
#[must_use]
pub fn inactive_rule_set_warning(profile: &LayoutProfile, registry: &ProfileRegistry) -> Option<String> {
    let json = to_pretty_json(profile).ok()?;
    let parsed = parse_profile_str(&json).ok()?;
    let mut resolved = resolve_inherits(&parsed, registry).ok()?;
    resolved.active_rule_sets = None;
    for rs in resolved.rule_sets.values_mut() {
        rs.active = true;
    }
    build_combined_jamo_map(&resolved).err().map(|e| e.to_string())
}

/// 두벌식(`type` 이 `2bul` 로 시작) 자판은 1행(숫자 행)을 엔진이 읽지 않는다
/// (`keyboard_map.rs`: 2벌식은 2행부터). 그 행에 한글 자모가 적혀 있으면 효과가 없다는 경고용.
#[must_use]
pub fn has_ignored_row1_hangul(profile: &LayoutProfile) -> bool {
    if !profile.layout_type.starts_with("2bul") {
        return false;
    }
    let is_hangul = |c: char| {
        matches!(c as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7A3)
    };
    profile
        .layout
        .upper
        .row1
        .iter()
        .chain(profile.layout.lower.row1.iter())
        .any(|l| l.chars().any(is_hangul))
}

#[derive(Debug)]
pub enum SaveError {
    /// 엔진이 거부할 내용 — 저장하지 않는다. 값은 사유.
    Invalid(String),
    NoConfigDir,
    /// 파일 이름으로 쓸 수 없는 프로필 이름(경로 구분자·`..`·빈 값·허용 밖 문자).
    InvalidName(String),
    Io(io::Error),
    Encode(serde_json::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Invalid(why) => write!(f, "{why}"),
            SaveError::NoConfigDir => write!(f, "could not resolve user config directory"),
            SaveError::InvalidName(n) => write!(f, "invalid profile name: {n:?}"),
            SaveError::Io(e) => write!(f, "io error: {e}"),
            SaveError::Encode(e) => write!(f, "encode error: {e}"),
        }
    }
}

impl std::error::Error for SaveError {}

fn is_metadata_empty(m: &LayoutMetadata) -> bool {
    m.display_name.is_none()
        && m.author.is_none()
        && m.version.is_none()
        && m.license.is_none()
        && m.description.is_none()
        && m.source_url.is_none()
        && m.tags.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::keystroke::profile::{load_builtin_profile, parse_profile_str};

    /// 내장 한글 프로필 6종에 대해 read → serialize → re-parse 라운드트립.
    #[test]
    fn roundtrip_all_korean_builtins() {
        for name in [
            "ko_2bulstd",
            "ko_2bul_noshift",
            "ko_3bul390",
            "ko_3bul391",
            "ko_3bul_noshift",
            "ko_3bul_anmatae",
        ] {
            let original = load_builtin_profile(name)
                .unwrap_or_else(|e| panic!("load {name}: {e:?}"));
            let json = to_pretty_json(&original)
                .unwrap_or_else(|e| panic!("encode {name}: {e:?}"));
            let reparsed = parse_profile_str(&json)
                .unwrap_or_else(|e| panic!("re-parse {name}: {e:?}\n--- JSON ---\n{json}"));

            // 핵심 필드 비교
            assert_eq!(original.name, reparsed.name, "{name}: name");
            assert_eq!(original.language, reparsed.language, "{name}: language");
            assert_eq!(
                original.layout_type, reparsed.layout_type,
                "{name}: layout_type"
            );
            assert_eq!(
                original.schema_version, reparsed.schema_version,
                "{name}: schema_version"
            );
            assert_eq!(original.layout, reparsed.layout, "{name}: layout");
            assert_eq!(
                original.moachigi.is_some(),
                reparsed.moachigi.is_some(),
                "{name}: moachigi 마커"
            );
        }
    }

    /// v4 표시(`schema_version` 4, `supports_vowel_pull`)와 상속이 저장 후에도 남는다.
    /// 적지 않은 값(`None`)은 저장하지 않고, `false` 는 그대로 `false` 로 저장한다.
    #[test]
    fn noshift_roundtrip_keeps_v4_marker() {
        let original = load_builtin_profile("ko_2bul_noshift").unwrap();
        let json = to_pretty_json(&original).unwrap();
        assert!(json.contains("\"schema_version\": 4"));
        assert!(json.contains("\"supports_vowel_pull\": true"));
        assert!(json.contains("\"inherits\": \"ko_2bulstd\""));
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v.get("combinations").is_none(), "자식은 combinations 를 두지 않는다");
        let back = parse_profile_str(&json).unwrap();
        assert_eq!(back.supports_vowel_pull, Some(true));
        assert_eq!(back.rule_sets.len(), original.rule_sets.len());

        let mut off = original.clone();
        off.supports_vowel_pull = Some(false);
        assert!(to_pretty_json(&off).unwrap().contains("\"supports_vowel_pull\": false"));
        let mut unset = original;
        unset.supports_vowel_pull = None;
        assert!(!to_pretty_json(&unset).unwrap().contains("supports_vowel_pull"));
    }

    /// 홀로 쌍자음 풀어쓰기 값: 적으면(`true`·`false` 모두) 저장하고 v4 로 올리며, 안 적으면 생략한다.
    #[test]
    fn unpack_lone_double_roundtrip_keeps_value_and_version() {
        for name in ["ko_2bul_noshift", "ko_3bul_noshift"] {
            let original = load_builtin_profile(name).unwrap();
            assert_eq!(original.unpack_lone_double_on_space, Some(false), "{name}");
            let json = to_pretty_json(&original).unwrap();
            assert!(json.contains("\"unpack_lone_double_on_space\": false"), "{name}");
            assert!(json.contains("\"schema_version\": 4"), "{name}");
            let back = parse_profile_str(&json).unwrap();
            assert_eq!(back.unpack_lone_double_on_space, Some(false), "{name}");
        }
        // 낮은 버전에 값을 적어도 저장 때 4 로 올린다(그대로 쓰면 로더가 거부한다).
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        assert!(p.schema_version < 4 && p.unpack_lone_double_on_space.is_none());
        let plain = to_pretty_json(&p).unwrap();
        assert!(!plain.contains("unpack_lone_double_on_space"));
        p.unpack_lone_double_on_space = Some(true);
        let json = to_pretty_json(&p).unwrap();
        assert!(json.contains("\"unpack_lone_double_on_space\": true"));
        let back = parse_profile_str(&json).unwrap();
        assert_eq!(back.schema_version, 4);
        assert_eq!(back.unpack_lone_double_on_space, Some(true));
    }

    /// 대상 쌍초성 규칙이 없는 자판에 켜 두면 저장 전 검사가 알린다(상속 해석이 값을 끄기 전 기준).
    #[test]
    fn validate_flags_unpack_without_double_rules() {
        let reg = ProfileRegistry::new();
        let mut std2 = load_builtin_profile("ko_2bulstd").unwrap();
        std2.name = "tmp_unpack_std".into();
        std2.unpack_lone_double_on_space = Some(true);
        assert!(validate_profile(&std2, &reg).is_err());
        std2.unpack_lone_double_on_space = Some(false);
        assert!(validate_profile(&std2, &reg).is_ok());
        // 세벌식 390 은 쌍초성 규칙이 있어 통과한다.
        let mut s390 = load_builtin_profile("ko_3bul390").unwrap();
        s390.name = "tmp_unpack_390".into();
        s390.unpack_lone_double_on_space = Some(true);
        assert!(validate_profile(&s390, &reg).is_ok());
        assert!(unpack_lone_double_needs_rule_set(&s390, &reg).is_none());
    }

    /// 쌍초성 규칙이 꺼진 규칙 세트에만 있으면 저장은 허용하고 알림만 낸다. 어디에도 없으면 거부한다.
    #[test]
    fn unpack_target_only_in_inactive_rule_set_is_allowed_with_note() {
        let reg = ProfileRegistry::new();
        let mut p = load_builtin_profile("ko_2bulstd").unwrap();
        p.name = "tmp_unpack_inactive".into();
        p.unpack_lone_double_on_space = Some(true);
        p.rule_sets.insert(
            "dbl".into(),
            RuleSet {
                active: false,
                combinations: vec![unim::keystroke::profile::RawTriple {
                    first: "ㄱ".into(),
                    second: "ㄱ".into(),
                    result: "ㄲ".into(),
                }],
                ..Default::default()
            },
        );
        p.active_rule_sets = Some(Vec::new());
        assert!(validate_profile(&p, &reg).is_ok(), "{:?}", validate_profile(&p, &reg));
        assert!(unpack_lone_double_needs_rule_set(&p, &reg).is_some());
        // 규칙 세트를 켜면 알림도 사라진다.
        p.rule_sets.get_mut("dbl").unwrap().active = true;
        p.active_rule_sets = Some(vec!["dbl".into()]);
        assert!(validate_profile(&p, &reg).is_ok());
        assert!(unpack_lone_double_needs_rule_set(&p, &reg).is_none());
        // 깨진 다른 꺼진 세트가 함께 있어도 멀쩡한 쌍초성 세트를 찾는다(저장 허용, 알림 유지).
        let mut mixed = load_builtin_profile("ko_2bulstd").unwrap();
        mixed.name = "tmp_unpack_mixed".into();
        mixed.unpack_lone_double_on_space = Some(true);
        mixed.active_rule_sets = Some(Vec::new());
        mixed.rule_sets = p.rule_sets.clone();
        mixed.rule_sets.get_mut("dbl").unwrap().active = false;
        mixed.rule_sets.insert(
            "bad".into(),
            RuleSet {
                active: false,
                combinations: vec![unim::keystroke::profile::RawTriple {
                    first: "x".into(),
                    second: "ㄱ".into(),
                    result: "ㄲ".into(),
                }],
                ..Default::default()
            },
        );
        assert!(validate_profile(&mixed, &reg).is_ok(), "{:?}", validate_profile(&mixed, &reg));
        assert!(unpack_lone_double_needs_rule_set(&mixed, &reg).is_some());
        // 깨진 세트만 있고 쌍초성 규칙이 없으면 거부.
        mixed.rule_sets.remove("dbl");
        assert!(validate_profile(&mixed, &reg).is_err());
        // 규칙 세트가 아예 없으면 거부.
        let mut none = load_builtin_profile("ko_2bulstd").unwrap();
        none.name = "tmp_unpack_none".into();
        none.unpack_lone_double_on_space = Some(true);
        assert!(validate_profile(&none, &reg).is_err());
        assert!(unpack_lone_double_needs_rule_set(&none, &reg).is_none());
    }

    #[test]
    fn anmatae_roundtrip_keeps_v3_marker() {
        let original = load_builtin_profile("ko_3bul_anmatae").unwrap();
        assert!(original.moachigi.is_some(), "v3 마커 사전 조건");

        let json = to_pretty_json(&original).unwrap();
        assert!(json.contains("\"schema_version\": 3"));
        assert!(json.contains("\"supports_moachigi\": true"));
        // deprecated 필드는 새 JSON에 노출되지 않아야 함
        assert!(!json.contains("\"bidirectional_combine\""));
        assert!(!json.contains("\"chord_window_ms\""));
    }

    #[test]
    fn empty_metadata_is_omitted() {
        // 최소 v1 프로필(메타데이터/조합 없음) → JSON에 metadata 키 없어야 함
        let minimal = r#"{
            "schema_version": 1,
            "language": "korean",
            "name": "tmp_empty_meta",
            "type": "2bul",
            "layout": {
                "upper": {"1st":[],"2nd":[],"3rd":[],"4th":[]},
                "lower": {"1st":[],"2nd":[],"3rd":[],"4th":[]}
            }
        }"#;
        let p = parse_profile_str(minimal).unwrap();
        let out = to_pretty_json(&p).unwrap();
        assert!(!out.contains("\"metadata\""), "empty metadata must be dropped");
        assert!(!out.contains("\"rule_sets\""), "empty rule_sets must be dropped");
    }

    #[test]
    fn layout_user_path_is_under_config() {
        // 환경에 따라 None일 수 있으나 Some이면 unim/layouts/X.json 형태여야 함
        if let Some(p) = layout_user_path("my_layout") {
            // 경로 구분자가 OS 마다 달라(Windows 는 `\\`) 성분 단위로 비교한다.
            assert!(
                p.ends_with(std::path::Path::new("unim").join("layouts").join("my_layout.json")),
                "got {}",
                p.display()
            );
        }
    }

    #[test]
    fn profile_name_validation_rejects_path_tricks() {
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "x y", "한글", "a.json", "/etc/passwd"] {
            assert!(!is_valid_profile_name(bad), "{bad:?} 는 거부되어야 함");
        }
        // 파일 경계는 더 느슨하되 폴더 탈출은 막는다(옛 이름의 제자리 저장 허용).
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "/etc/passwd", ".hid", "a\0b", "a..b"] {
            assert!(layout_user_path(bad).is_none(), "{bad:?} 경로는 None");
        }
        for ok in ["x y", "한글", "3bul390", "a.json"] {
            assert!(layout_user_path(ok).is_some(), "{ok:?} 는 제자리 저장 가능");
        }
        for ok in ["my390", "My_Layout-2", "a"] {
            assert!(is_valid_profile_name(ok), "{ok:?}");
        }
        assert!(!is_valid_profile_name(&"a".repeat(65)));
    }

    #[test]
    fn save_profile_json_rejects_bad_name() {
        let mut p = load_builtin_profile("ko_2bulstd").unwrap();
        p.name = "../escape".to_string();
        assert!(matches!(
            save_profile_json(&p),
            Err(SaveError::InvalidName(_))
        ));
    }

    // ── 저장 영속·검증 (UNIM_CONFIG_DIR 임시 폴더 — 환경변수를 만지므로 직렬화) ──

    use std::sync::Mutex;
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn with_temp_config<R>(f: impl FnOnce(&std::path::Path) -> R) -> R {
        let _g = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = std::env::temp_dir().join(format!("unim-kc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // SAFETY: 이 변수를 만지는 시험은 위 잠금으로 한 번에 하나씩 돈다. C 쪽 getenv 를 부르는 스레드도 없다.
        unsafe { std::env::set_var("UNIM_CONFIG_DIR", &root) };
        let r = f(&root);
        // SAFETY: 이 변수를 만지는 시험은 위 잠금으로 한 번에 하나씩 돈다. C 쪽 getenv 를 부르는 스레드도 없다.
        unsafe { std::env::remove_var("UNIM_CONFIG_DIR") };
        let _ = std::fs::remove_dir_all(&root);
        r
    }

    /// 모든 내장(한글·영문) — 저장 → 파일 읽기 → 재파싱 후 전 필드(조합·규칙 세트·
    /// `active_rule_sets`·`key_meta`·metadata·layout)가 JSON 으로 같아야 한다.
    #[test]
    fn save_roundtrip_all_fields_for_every_builtin() {
        use unim::keystroke::profile::builtin::BUILTIN_NAMES;
        with_temp_config(|root| {
            for name in BUILTIN_NAMES {
                let mut p = load_builtin_profile(name).unwrap();
                // 저장 이름은 파일 이름 규칙에 맞게 바꾼다(내장 이름과 겹쳐도 사용자 폴더라 무방).
                p.name = format!("rt_{name}");
                let path = save_profile_json(&p).unwrap_or_else(|e| panic!("save {name}: {e}"));
                assert!(path.starts_with(root), "{name}: 임시 폴더에 저장돼야 함");
                let txt = std::fs::read_to_string(&path).unwrap();
                let back = parse_profile_str(&txt).unwrap_or_else(|e| panic!("reparse {name}: {e}"));
                let a = serde_json::to_value(to_raw(&p)).unwrap();
                let b = serde_json::to_value(to_raw(&back)).unwrap();
                assert_eq!(a, b, "{name}: 전 필드 라운드트립");
                // 한글 자판의 핵심 필드가 실제로 실려 있는지(빈 비교 방지).
                if p.language == "korean" {
                    assert!(
                        a.get("combinations").is_some() || a.get("inherits").is_some(),
                        "{name}: combinations"
                    );
                }
            }
        });
    }

    #[test]
    fn roundtrip_covers_rule_sets_active_list_key_meta_metadata() {
        // 내장 중 규칙 세트·key_meta·metadata 를 가진 자판이 하나 이상 있어야 위 테스트가 의미 있다.
        use unim::keystroke::profile::builtin::BUILTIN_NAMES;
        let all: Vec<_> = BUILTIN_NAMES.iter().map(|n| load_builtin_profile(n).unwrap()).collect();
        assert!(all.iter().any(|p| !p.rule_sets.is_empty()), "rule_sets 가진 내장");
        assert!(
            all.iter().any(|p| p.key_meta.is_some()
                || p.rule_sets.values().any(|r| r.key_meta.is_some())),
            "key_meta 가진 내장"
        );
        assert!(all.iter().any(|p| p.metadata.display_name.is_some()), "metadata 가진 내장");
        // active_rule_sets(가져온 자판) — 합성 프로필로 직접 라운드트립.
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        let first = p.rule_sets.keys().next().cloned().expect("규칙 세트");
        p.active_rule_sets = Some(vec![first.clone()]);
        let back = parse_profile_str(&to_pretty_json(&p).unwrap()).unwrap();
        assert_eq!(back.active_rule_sets, Some(vec![first]));
        // 전역 key_meta(context_alt 포함)도 그대로.
        let mut p = load_builtin_profile("ko_2bulstd").unwrap();
        p.key_meta = Some(
            [(
                "/".to_string(),
                unim::keystroke::profile::KeyMeta {
                    vowel_combine_head: Some(false),
                    context_alt: Some(unim::keystroke::profile::ContextAlt {
                        when: unim::keystroke::profile::ContextCondition::ChoseongOnly,
                        to: "ㅗ".into(),
                        fallback: "/".into(),
                    }),
                },
            )]
            .into(),
        );
        let back = parse_profile_str(&to_pretty_json(&p).unwrap()).unwrap();
        let (a, b) = (to_raw(&p), to_raw(&back));
        assert_eq!(serde_json::to_value(&a).unwrap(), serde_json::to_value(&b).unwrap());
        assert!(back.key_meta.unwrap()["/"].context_alt.is_some());
    }

    #[test]
    fn broken_inactive_rule_set_warns_but_does_not_block() {
        let reg = ProfileRegistry::builtin_only();
        let broken = || unim::keystroke::profile::RuleSet {
            active: false,
            combinations: vec![unim::keystroke::profile::RawTriple {
                first: "x".into(),
                second: "ㄱ".into(),
                result: "ㄲ".into(),
            }],
            ..Default::default()
        };
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        p.active_rule_sets = Some(vec![]);
        p.rule_sets.clear();
        p.rule_sets.insert("broken_set".into(), broken());
        assert!(validate_profile(&p, &reg).is_ok(), "꺼진 세트의 문제는 막지 않는다");
        assert!(inactive_rule_set_warning(&p, &reg).is_some(), "대신 경고한다");
        // 켜면 막는다.
        p.active_rule_sets = Some(vec!["broken_set".into()]);
        assert!(validate_profile(&p, &reg).is_err());
        // 멀쩡하면 경고도 없다.
        let ok = load_builtin_profile("ko_3bul390").unwrap();
        assert!(inactive_rule_set_warning(&ok, &reg).is_none());
    }

    #[test]
    fn validate_profile_accepts_builtins_and_rejects_bad_content() {
        let reg = ProfileRegistry::builtin_only();
        for n in ["ko_2bulstd", "ko_2bul_noshift", "ko_3bul390", "ko_3bul_anmatae", "en_qwerty"] {
            let p = load_builtin_profile(n).unwrap();
            validate_profile(&p, &reg).unwrap_or_else(|e| panic!("{n}: {e}"));
        }
        // v4: 끌어오기를 켰는데 대상 규칙이 꺼짐 / 세벌식 / 모아치기 / 버전 미달은 저장 거부.
        let mut off = load_builtin_profile("ko_2bul_noshift").unwrap();
        off.active_rule_sets = Some(vec![]);
        assert!(validate_profile(&off, &reg).is_err());
        let mut three = load_builtin_profile("ko_2bul_noshift").unwrap();
        three.layout_type = "3bul".into();
        assert!(validate_profile(&three, &reg).is_err());
        let mut moa = load_builtin_profile("ko_2bul_noshift").unwrap();
        moa.moachigi = Some(unim::keystroke::profile::schema::MoachigiSpec::default());
        assert!(validate_profile(&moa, &reg).is_err());
        // 낮은 버전에서 끌어오기를 켜면 저장할 때 v4 로 올린다.
        let mut old = load_builtin_profile("ko_2bul_noshift").unwrap();
        old.schema_version = 3;
        validate_profile(&old, &reg).unwrap();
        assert!(to_pretty_json(&old).unwrap().contains("\"schema_version\": 4"));
        // 알 수 없는 자모.
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        p.combinations.as_mut().unwrap().cho.push(unim::keystroke::profile::RawTriple {
            first: "x".into(),
            second: "ㄱ".into(),
            result: "ㄲ".into(),
        });
        assert!(validate_profile(&p, &reg).is_err());
        // 옛한글.
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        p.combinations.as_mut().unwrap().cho.push(unim::keystroke::profile::RawTriple {
            first: "\u{1113}".into(),
            second: "ㄱ".into(),
            result: "ㄲ".into(),
        });
        assert!(validate_profile(&p, &reg).is_err());
        // 없는 상속 대상.
        let mut p = load_builtin_profile("ko_2bulstd").unwrap();
        p.inherits = Some("no_such_base".into());
        assert!(validate_profile(&p, &reg).is_err());
    }

    #[test]
    fn two_beol_row1_hangul_is_flagged() {
        let mut p = load_builtin_profile("ko_2bulstd").unwrap();
        assert!(!has_ignored_row1_hangul(&p));
        p.layout.lower.row1[0] = "ㄱ".into();
        assert!(has_ignored_row1_hangul(&p));
        // 세벌식은 1행을 쓴다.
        let mut q = load_builtin_profile("ko_3bul390").unwrap();
        q.layout.lower.row1[0] = "ㄱ".into();
        assert!(!has_ignored_row1_hangul(&q));
    }
}
