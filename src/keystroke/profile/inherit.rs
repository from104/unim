//! `inherits` 체인 해석 + 병합 — `LAYOUT_PROFILE_V1.md` §4 구현.
//!
//! # 동작
//! - `resolve(&profile, &registry)` — child 프로필의 inherits 체인을 재귀 해석 + 병합.
//! - inherits 미설정이면 입력 복제 pass-through.
//! - base 미존재·순환 감지 시 `InheritError`.
//!
//! # 병합 규칙 (§4.1)
//! - `language`/`type`: child 우선. 다르면 경고(본 구현은 조용히 child 채택).
//! - `metadata`: 얕은 병합, child 키가 base를 덮어씀.
//! - `layout.{upper,lower}.{row1..row4}`: **행 단위 덮어쓰기**. child의 행이 비어 있으면 base 유지.
//! - `combinations`: child에 있으면 **자기 완결**(base 상속 안 함). 없으면 base 상속.
//! - `rule_sets`: base + child 합집합. 같은 이름은 **child 덮어쓰기**(§3.5.5).
//! - `active_rule_sets`: child 우선 완전 교체(§3.5.5).
//!
//! # 순환 탐지 (§4.2)
//! 현재 해석 중인 프로필 이름을 `Vec<String>` chain으로 추적. 다시 등장하면 에러.

use std::fmt;

use super::builder::{build_combined_jamo_map, unpack_lone_double_targets, vowel_pull_targets};
use super::registry::ProfileRegistry;
use super::schema::{KeyLayout, LayoutMetadata, LayoutProfile, LayoutRows};

/// 상속 해석 실패 원인.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InheritError {
    /// base 프로필을 네임스페이스에서 찾지 못함.
    BaseNotFound { child: String, missing_base: String },
    /// inherits 체인에서 순환 감지. 감지된 지점까지의 체인 포함.
    Cycle(Vec<String>),
    /// 상속을 푼 최종 프로필이 명세 규칙을 어김 (v4 `supports_vowel_pull` 등).
    Invalid { profile: String, reason: String },
}

impl fmt::Display for InheritError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InheritError::BaseNotFound {
                child,
                missing_base,
            } => write!(
                f,
                "inherits base profile '{missing_base}' not found (referenced by '{child}')"
            ),
            InheritError::Cycle(chain) => {
                write!(f, "inherits cycle detected: {}", chain.join(" → "))
            }
            InheritError::Invalid { profile, reason } => {
                write!(f, "layout profile '{profile}' is invalid: {reason}")
            }
        }
    }
}

impl std::error::Error for InheritError {}

/// 프로필의 `inherits` 체인을 해석해 완전히 병합된 프로필을 반환.
///
/// 레지스트리가 제공한 원시 base 프로필들이 재귀적으로 해석되고 병합된다.
/// 병합이 끝난 최종 프로필에 [`validate_resolved`] 를 적용한다 — 필드가 부모와 자식에
/// 나뉘어 있어도(예: `type` 은 부모, `supports_vowel_pull` 은 자식) 한 번에 판정한다.
///
/// # Errors
///
/// 실패하면 `InheritError` 를 돌려준다.
pub fn resolve(
    profile: &LayoutProfile,
    registry: &ProfileRegistry,
) -> Result<LayoutProfile, InheritError> {
    let mut chain: Vec<String> = Vec::new();
    let resolved = resolve_with_chain(profile, registry, &mut chain)?;
    validate_resolved(&resolved)?;
    Ok(resolved)
}

/// 상속을 푼 최종 프로필의 구조 검증.
///
/// `supports_vowel_pull` 이 켜졌으면:
/// - `language == "korean"`, `type == "2bul"` (끌어오기는 두벌식 도깨비불 규칙 위에서만 정의된다)
/// - 모아치기(`supports_moachigi`)와 함께 쓰지 않음
///
/// 끌어올 대상(`X+X=XX`)이 있는지는 여기서 보지 않는다. 활성 규칙 세트는 사용자 설정
/// (`active_rule_sets`)이 상속 해석 **뒤에** 덮어쓰므로, 엔진이 최종 조합 맵으로 대상을 구하고
/// 비어 있으면 끌어오기를 끈다. 저장 전 검사는 [`vowel_pull_problem`] 이 따로 알린다.
///
/// # Errors
///
/// 실패하면 `InheritError` 를 돌려준다.
pub fn validate_resolved(p: &LayoutProfile) -> Result<(), InheritError> {
    if !p.vowel_pull_enabled() {
        return Ok(());
    }
    let invalid = |reason: &str| {
        Err(InheritError::Invalid {
            profile: p.name.clone(),
            reason: reason.to_string(),
        })
    };
    if p.language != "korean" || p.layout_type != "2bul" {
        return invalid("supports_vowel_pull needs language \"korean\" and type \"2bul\"");
    }
    if p.moachigi.is_some() {
        return invalid("supports_vowel_pull cannot be combined with supports_moachigi");
    }
    Ok(())
}

/// 끌어오기를 켠 자판인데 활성 조합에 대상(`X+X=XX` 된소리 쌍초성)이 없으면 그 사유.
///
/// 엔진은 이때 끌어오기만 끄고 자판은 그대로 쓴다. 키맵 스튜디오가 저장 전에 알리는 용도.
#[must_use]
pub fn vowel_pull_problem(p: &LayoutProfile) -> Option<String> {
    if !p.vowel_pull_enabled() {
        return None;
    }
    let map = build_combined_jamo_map(p).ok()?;
    vowel_pull_targets(&map).is_empty().then(|| {
        "supports_vowel_pull is on but no active rule makes a double initial \
         (ㄱ+ㄱ=ㄲ, ㄷ+ㄷ=ㄸ, ㅂ+ㅂ=ㅃ, ㅅ+ㅅ=ㅆ, ㅈ+ㅈ=ㅉ)"
            .to_string()
    })
}

/// 홀로 쌍자음 풀어쓰기를 켠 자판인데 활성 조합에 대상(`X+X=XX` 된소리 쌍초성)이 없으면 그 사유.
///
/// `supports_vowel_pull` 과 무관하게 계산한다(세벌식 포함). 상속 해석은 값을 바꾸지 않는다.
/// 활성 규칙 세트는 사용자 설정이 상속 해석 **뒤에** 덮어쓰므로, 엔진이 최종 조합 맵으로 대상을
/// 구해 비어 있으면 풀어쓰기만 끄고(`new_with_profile`), 키맵 스튜디오는 저장 전에 알린다.
#[must_use]
pub fn unpack_lone_double_problem(p: &LayoutProfile) -> Option<String> {
    if !p.unpack_lone_double_default() {
        return None;
    }
    unpack_lone_double_targets(p).is_empty().then(|| {
        "unpack_lone_double_on_space is on but no active rule makes a double initial \
         (ㄱ+ㄱ=ㄲ, ㄷ+ㄷ=ㄸ, ㅂ+ㅂ=ㅃ, ㅅ+ㅅ=ㅆ, ㅈ+ㅈ=ㅉ)"
            .to_string()
    })
}

fn resolve_with_chain(
    profile: &LayoutProfile,
    registry: &ProfileRegistry,
    chain: &mut Vec<String>,
) -> Result<LayoutProfile, InheritError> {
    // 순환 탐지 — 현재 이름이 이미 체인에 있으면 에러.
    if chain.iter().any(|n| n == &profile.name) {
        let mut reported = chain.clone();
        reported.push(profile.name.clone());
        return Err(InheritError::Cycle(reported));
    }

    let Some(base_name) = profile.inherits.as_ref() else {
        // inherits 없음 — 복제 후 반환.
        return Ok(profile.clone());
    };

    // base를 네임스페이스에서 찾는다.
    let base_raw = registry
        .find_raw(base_name)
        .ok_or_else(|| InheritError::BaseNotFound {
            child: profile.name.clone(),
            missing_base: base_name.clone(),
        })?;

    // 재귀 해석 — base가 또 inherits를 가질 수 있음.
    chain.push(profile.name.clone());
    let resolved_base = resolve_with_chain(&base_raw, registry, chain)?;
    chain.pop();

    Ok(merge(resolved_base, profile.clone()))
}

/// §4.1 병합. `child`의 값이 `base`의 값을 덮는다(필드별 규칙 적용).
fn merge(base: LayoutProfile, child: LayoutProfile) -> LayoutProfile {
    LayoutProfile {
        schema_version: child.schema_version.max(base.schema_version),
        language: child.language,
        name: child.name,
        layout_type: child.layout_type,
        metadata: merge_metadata(base.metadata, child.metadata),
        // inherits는 해석 완료 상태이므로 병합 결과에 남기지 않는다.
        inherits: None,
        layout: merge_layout(base.layout, child.layout),
        combinations: child.combinations.or(base.combinations),
        rule_sets: {
            // base + child 합집합. 같은 이름은 child 우선.
            let mut merged = base.rule_sets;
            for (name, rs) in child.rule_sets {
                merged.insert(name, rs);
            }
            merged
        },
        active_rule_sets: child.active_rule_sets.or(base.active_rule_sets),
        // v3 필드: child 우선, base fallback
        moachigi: child.moachigi.or(base.moachigi),
        // v4 필드: 자식이 적었으면 자식 값(false 포함), 아니면 base.
        supports_vowel_pull: child.supports_vowel_pull.or(base.supports_vowel_pull),
        unpack_lone_double_on_space: child
            .unpack_lone_double_on_space
            .or(base.unpack_lone_double_on_space),
        key_meta: match (base.key_meta, child.key_meta) {
            (None, None) => None,
            (Some(b), None) => Some(b),
            (None, Some(c)) => Some(c),
            (Some(mut b), Some(c)) => {
                // 같은 키는 child 우선 (rule_sets와 동일 정책).
                for (k, v) in c {
                    b.insert(k, v);
                }
                Some(b)
            }
        },
    }
}

fn merge_metadata(mut base: LayoutMetadata, child: LayoutMetadata) -> LayoutMetadata {
    if child.display_name.is_some() {
        base.display_name = child.display_name;
    }
    if child.author.is_some() {
        base.author = child.author;
    }
    if child.version.is_some() {
        base.version = child.version;
    }
    if child.license.is_some() {
        base.license = child.license;
    }
    if child.description.is_some() {
        base.description = child.description;
    }
    if child.source_url.is_some() {
        base.source_url = child.source_url;
    }
    if !child.tags.is_empty() {
        base.tags = child.tags;
    }
    base
}

fn merge_layout(base: KeyLayout, child: KeyLayout) -> KeyLayout {
    KeyLayout {
        upper: merge_rows(base.upper, child.upper),
        lower: merge_rows(base.lower, child.lower),
    }
}

/// 행 단위 덮어쓰기 — child 행이 비어 있으면 base 유지.
///
/// 스키마상 row 필드는 `#[serde(default)]`이므로 생략 시 빈 `Vec`으로 들어온다.
/// 진짜 "빈 행"과 "미지정"을 구별하지 못한다는 약점이 있지만, 실용적으로는
/// "모든 키가 없는 행"이란 의미가 없으므로 empty = not specified로 간주한다.
fn merge_rows(base: LayoutRows, child: LayoutRows) -> LayoutRows {
    LayoutRows {
        row1: if child.row1.is_empty() {
            base.row1
        } else {
            child.row1
        },
        row2: if child.row2.is_empty() {
            base.row2
        } else {
            child.row2
        },
        row3: if child.row3.is_empty() {
            base.row3
        } else {
            child.row3
        },
        row4: if child.row4.is_empty() {
            base.row4
        } else {
            child.row4
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystroke::profile::loader::parse_profile_str;

    fn reg_builtin_only() -> ProfileRegistry {
        ProfileRegistry::builtin_only()
    }

    #[test]
    fn no_inherits_passes_through_unchanged() {
        for name in crate::keystroke::profile::builtin::BUILTIN_NAMES {
            let profile = crate::keystroke::profile::loader::load_builtin_profile(name).unwrap();
            if profile.inherits.is_some() {
                continue; // 상속하는 내장(ko_2bul_noshift)은 아래 전용 테스트가 본다.
            }
            let resolved = resolve(&profile, &reg_builtin_only()).unwrap();
            assert_eq!(resolved.name, profile.name);
            assert_eq!(resolved.layout_type, profile.layout_type);
            assert_eq!(
                resolved.combinations.is_some(),
                profile.combinations.is_some()
            );
        }
    }

    #[test]
    fn inherits_nonexistent_base_returns_error() {
        let json = r#"{
            "schema_version": 1,
            "language": "korean",
            "name": "child",
            "type": "3bul",
            "inherits": "no_such_base",
            "layout": {
                "upper": {"1st":[],"2nd":[],"3rd":[],"4th":[]},
                "lower": {"1st":[],"2nd":[],"3rd":[],"4th":[]}
            }
        }"#;
        let profile = parse_profile_str(json).unwrap();
        let err = resolve(&profile, &reg_builtin_only()).unwrap_err();
        assert!(matches!(err, InheritError::BaseNotFound { .. }));
    }

    #[test]
    fn inherits_cycle_two_profiles_detected() {
        // 사용자 디렉토리 기반 2단 순환: a → b → a
        let dir = tempdir("inherit-cycle");
        write(
            &dir,
            "a.json",
            r#"{"schema_version":1,"language":"korean","name":"a","type":"3bul",
                "inherits":"b",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}}}"#,
        );
        write(
            &dir,
            "b.json",
            r#"{"schema_version":1,"language":"korean","name":"b","type":"3bul",
                "inherits":"a",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let a = reg.find_raw("a").unwrap();
        let err = resolve(&a, &reg).unwrap_err();
        match err {
            InheritError::Cycle(chain) => {
                assert!(chain.contains(&"a".to_string()));
                assert!(chain.contains(&"b".to_string()));
            }
            e => panic!("expected Cycle, got {e:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_self_cycle_detected() {
        let dir = tempdir("inherit-self");
        write(
            &dir,
            "self.json",
            r#"{"schema_version":1,"language":"korean","name":"self_loop","type":"3bul",
                "inherits":"self_loop",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let p = reg.find_raw("self_loop").unwrap();
        let err = resolve(&p, &reg).unwrap_err();
        assert!(matches!(err, InheritError::Cycle(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_merges_layout_row_wise() {
        // base: upper.row2에 ["A"], lower 전부. child: lower.row2만 덮어씀.
        let dir = tempdir("row-merge");
        write(
            &dir,
            "base.json",
            r#"{"schema_version":1,"language":"english","name":"row_base","type":"qwerty",
                "layout":{
                    "upper":{"1st":[],"2nd":["A","B"],"3rd":[],"4th":[]},
                    "lower":{"1st":[],"2nd":["a","b"],"3rd":["c"],"4th":[]}}}"#,
        );
        write(
            &dir,
            "child.json",
            r#"{"schema_version":1,"language":"english","name":"row_child","type":"qwerty",
                "inherits":"row_base",
                "layout":{
                    "upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                    "lower":{"1st":[],"2nd":["X","Y"],"3rd":[],"4th":[]}}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let child = reg.find_raw("row_child").unwrap();
        let merged = resolve(&child, &reg).unwrap();
        // child가 덮어쓴 행
        assert_eq!(
            merged.layout.lower.row2,
            vec!["X".to_string(), "Y".to_string()]
        );
        // base에서 상속된 행 (child가 비움 = 유지)
        assert_eq!(
            merged.layout.upper.row2,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(merged.layout.lower.row3, vec!["c".to_string()]);
        // inherits는 해석 완료 후 None
        assert!(merged.inherits.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_combinations_child_wins_self_contained() {
        // base: combinations Some. child: combinations Some → child가 완전 교체.
        let dir = tempdir("combo-child-wins");
        write(
            &dir,
            "base.json",
            r#"{"schema_version":1,"language":"korean","name":"combo_base","type":"3bul",
                 "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                           "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}},
                 "combinations":{
                    "cho":[{"first":"ㄱ","second":"ㄱ","result":"ㄲ"}],
                    "jung":[],"jong":[]}}"#,
        );
        write(
            &dir,
            "child.json",
            r#"{"schema_version":1,"language":"korean","name":"combo_child","type":"3bul",
                 "inherits":"combo_base",
                 "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                           "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}},
                 "combinations":{
                    "cho":[{"first":"ㄷ","second":"ㄷ","result":"ㄸ"}],
                    "jung":[],"jong":[]}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let child = reg.find_raw("combo_child").unwrap();
        let merged = resolve(&child, &reg).unwrap();
        let combos = merged.combinations.as_ref().unwrap();
        assert_eq!(combos.cho.len(), 1, "child의 combinations가 완전 교체");
        assert_eq!(combos.cho[0].first, "ㄷ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_combinations_child_absent_inherits_base() {
        let dir = tempdir("combo-inherit");
        write(
            &dir,
            "base.json",
            r#"{"schema_version":1,"language":"korean","name":"combo_base2","type":"3bul",
                 "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                           "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}},
                 "combinations":{
                    "cho":[{"first":"ㄱ","second":"ㄱ","result":"ㄲ"}],
                    "jung":[],"jong":[]}}"#,
        );
        write(
            &dir,
            "child.json",
            r#"{"schema_version":1,"language":"korean","name":"combo_child2","type":"3bul",
                "inherits":"combo_base2",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let child = reg.find_raw("combo_child2").unwrap();
        let merged = resolve(&child, &reg).unwrap();
        let combos = merged.combinations.as_ref().unwrap();
        assert_eq!(combos.cho.len(), 1);
        assert_eq!(combos.cho[0].result, "ㄲ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_rule_sets_union_child_overrides_same_name() {
        let dir = tempdir("ruleset-merge");
        write(
            &dir,
            "base.json",
            r#"{"schema_version":1,"language":"korean","name":"rs_base","type":"3bul",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}},
                "rule_sets":{
                    "only_in_base":{"active":true,"combinations":[]},
                    "shared":{"active":false,"combinations":[]}}}"#,
        );
        write(
            &dir,
            "child.json",
            r#"{"schema_version":1,"language":"korean","name":"rs_child","type":"3bul",
                "inherits":"rs_base",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}},
                "rule_sets":{
                    "only_in_child":{"active":true,"combinations":[]},
                    "shared":{"active":true,"combinations":[]}}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let child = reg.find_raw("rs_child").unwrap();
        let merged = resolve(&child, &reg).unwrap();
        assert_eq!(merged.rule_sets.len(), 3, "합집합");
        assert!(merged.rule_sets.contains_key("only_in_base"));
        assert!(merged.rule_sets.contains_key("only_in_child"));
        // 같은 이름은 child 덮어쓰기
        assert!(merged.rule_sets.get("shared").unwrap().active);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inherits_three_level_chain_resolves() {
        // grandparent → parent → child, 각 단계에서 metadata 덮어쓰기
        let dir = tempdir("three-level");
        write(
            &dir,
            "gp.json",
            r#"{"schema_version":1,"language":"korean","name":"gp","type":"3bul",
                 "metadata":{"author":"gp-author","version":"1.0"},
                 "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                           "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}},
                 "combinations":{
                    "cho":[{"first":"ㄱ","second":"ㄱ","result":"ㄲ"}],
                    "jung":[],"jong":[]}}"#,
        );
        write(
            &dir,
            "p.json",
            r#"{"schema_version":1,"language":"korean","name":"p","type":"3bul",
                "inherits":"gp",
                "metadata":{"author":"p-author"},
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}}}"#,
        );
        write(
            &dir,
            "c.json",
            r#"{"schema_version":1,"language":"korean","name":"c","type":"3bul",
                "inherits":"p",
                "layout":{"upper":{"1st":[],"2nd":[],"3rd":[],"4th":[]},
                          "lower":{"1st":[],"2nd":[],"3rd":[],"4th":[]}}}"#,
        );
        let reg = ProfileRegistry::with_user_dir(dir.clone());
        let c = reg.find_raw("c").unwrap();
        let merged = resolve(&c, &reg).unwrap();
        // p가 덮어씀
        assert_eq!(merged.metadata.author.as_deref(), Some("p-author"));
        // p가 덮어쓰지 않은 필드는 gp에서 상속
        assert_eq!(merged.metadata.version.as_deref(), Some("1.0"));
        // combinations는 gp→p→c 경로에서 gp만 Some → 전부 상속
        let combos = merged.combinations.as_ref().unwrap();
        assert_eq!(combos.cho.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── v4 supports_vowel_pull ──────────────────────────────────

    /// `ko_2bul_noshift`: 2bulstd 의 겹모음·겹받침을 잃지 않고 noshift 규칙 7개가 더해진다.
    #[test]
    fn builtin_2bul_noshift_merges_base_combinations() {
        use crate::hangul::jamo::{Cho, JamoEnum, Jong, Jung};
        let raw = crate::keystroke::profile::loader::load_builtin_profile("ko_2bul_noshift").unwrap();
        assert_eq!(raw.schema_version, 4);
        assert!(raw.combinations.is_none(), "자식은 combinations 를 두지 않는다");
        let p = resolve(&raw, &reg_builtin_only()).unwrap();
        assert!(p.vowel_pull_enabled());
        assert_eq!(p.layout_type, "2bul");
        let map = build_combined_jamo_map(&p).unwrap();
        // 2bulstd 상속분
        assert_eq!(map.get(&(JamoEnum::Jung(Jung::O), JamoEnum::Jung(Jung::A))), Some(&JamoEnum::Jung(Jung::WA)));
        assert_eq!(map.get(&(JamoEnum::Jong(Jong::G), JamoEnum::Jong(Jong::S))), Some(&JamoEnum::Jong(Jong::GS)));
        // noshift 규칙
        assert_eq!(map.get(&(JamoEnum::Jung(Jung::YEO), JamoEnum::Jung(Jung::I))), Some(&JamoEnum::Jung(Jung::YE)));
        assert_eq!(map.get(&(JamoEnum::Jung(Jung::YA), JamoEnum::Jung(Jung::I))), Some(&JamoEnum::Jung(Jung::YAE)));
        let targets = vowel_pull_targets(&map);
        assert_eq!(
            targets,
            vec![(Cho::G, Cho::GG), (Cho::D, Cho::DD), (Cho::B, Cho::BB), (Cho::S, Cho::SS), (Cho::J, Cho::JJ)]
        );
    }

    fn v4_json(name: &str, ty: &str, extra: &str) -> String {
        format!(
            r#"{{"schema_version":4,"language":"korean","name":"{name}","type":"{ty}",
                "layout":{{"upper":{{}},"lower":{{}}}},"supports_vowel_pull":true{extra}}}"#
        )
    }

    #[test]
    fn vowel_pull_rejects_non_2bul_type() {
        let p = parse_profile_str(&v4_json("x", "3bul", r#","inherits":"ko_2bul_noshift""#)).unwrap();
        let err = resolve(&p, &reg_builtin_only()).unwrap_err();
        assert!(matches!(err, InheritError::Invalid { .. }), "{err}");
    }

    #[test]
    fn vowel_pull_rejects_moachigi() {
        let p = parse_profile_str(&v4_json(
            "x",
            "2bul",
            r#","inherits":"ko_2bul_noshift","supports_moachigi":true"#,
        ))
        .unwrap();
        let err = resolve(&p, &reg_builtin_only()).unwrap_err();
        assert!(err.to_string().contains("supports_moachigi"), "{err}");
    }

    /// 대상(X+X=XX)이 없어도 상속 해석은 통과하고, `vowel_pull_problem` 이 알린다.
    /// (config 의 `active_rule_sets` 가 resolve 뒤에 덮어쓰므로 여기서 거부하면 오거부가 생긴다.)
    #[test]
    fn missing_double_initial_is_a_problem_not_an_error() {
        let p = parse_profile_str(&v4_json("x", "2bul", r#","inherits":"ko_2bulstd""#)).unwrap();
        let r = resolve(&p, &reg_builtin_only()).unwrap();
        assert!(vowel_pull_problem(&r).is_some());
        // noshift 를 끈 상속 자식: 통과하되 문제 보고.
        let off = parse_profile_str(&v4_json(
            "x",
            "2bul",
            r#","inherits":"ko_2bul_noshift","active_rule_sets":[]"#,
        ))
        .unwrap();
        let r = resolve(&off, &reg_builtin_only()).unwrap();
        assert!(vowel_pull_problem(&r).is_some());
        // 규칙 세트 자체를 active=false 로 덮어써도 같다.
        let off2 = parse_profile_str(&v4_json(
            "x",
            "2bul",
            r#","inherits":"ko_2bul_noshift","rule_sets":{"noshift":{"active":false,"combinations":[]}}"#,
        ))
        .unwrap();
        let r = resolve(&off2, &reg_builtin_only()).unwrap();
        assert!(vowel_pull_problem(&r).is_some());
        // 내장은 문제 없음.
        let builtin = crate::keystroke::profile::loader::load_builtin_profile("ko_2bul_noshift").unwrap();
        assert!(vowel_pull_problem(&resolve(&builtin, &reg_builtin_only()).unwrap()).is_none());
    }

    /// 상속 없는 단독 v4 프로필도 resolve 끝의 검증을 탄다.
    #[test]
    fn standalone_v4_profile_is_validated() {
        let base = r#""combinations":{"cho":[{"first":"ㄱ","second":"ㄱ","result":"ㄲ"}],"jung":[],"jong":[]}"#;
        let ok = parse_profile_str(&v4_json("x", "2bul", &format!(",{base}"))).unwrap();
        let r = resolve(&ok, &reg_builtin_only()).unwrap();
        assert!(vowel_pull_problem(&r).is_none());
        let bad = parse_profile_str(&v4_json("x", "3bul", &format!(",{base}"))).unwrap();
        assert!(resolve(&bad, &reg_builtin_only()).is_err());
        let english = parse_profile_str(
            &v4_json("x", "2bul", &format!(",{base}")).replace("\"korean\"", "\"english\""),
        )
        .unwrap();
        assert!(resolve(&english, &reg_builtin_only()).is_err());
    }

    /// 된소리 쌍자음이 아닌 결과(ㄱ+ㄱ=ㅋ)는 끌어오기 대상이 아니다.
    #[test]
    fn non_tense_double_is_not_a_target() {
        use crate::hangul::jamo::{Cho, JamoEnum};
        let mut map = crate::hangul::composer::CombinedJamoMap::new();
        assert_eq!(vowel_pull_targets(&map), [] as [(crate::hangul::jamo::Cho, crate::hangul::jamo::Cho); 0]);
        map.insert((JamoEnum::Cho(Cho::G), JamoEnum::Cho(Cho::G)), JamoEnum::Cho(Cho::K));
        map.insert((JamoEnum::Cho(Cho::D), JamoEnum::Cho(Cho::G)), JamoEnum::Cho(Cho::DD));
        assert_eq!(vowel_pull_targets(&map), [] as [(crate::hangul::jamo::Cho, crate::hangul::jamo::Cho); 0]);
        map.insert((JamoEnum::Cho(Cho::S), JamoEnum::Cho(Cho::S)), JamoEnum::Cho(Cho::SS));
        map.insert((JamoEnum::Cho(Cho::B), JamoEnum::Cho(Cho::B)), JamoEnum::Cho(Cho::BB));
        assert_eq!(vowel_pull_targets(&map), vec![(Cho::B, Cho::BB), (Cho::S, Cho::SS)]);
    }

    /// 3단 상속(2bulstd → `2bul_noshift` → 사용자): v1 자식도 v4 부모의 값을 물려받는다.
    #[test]
    fn grandchild_inherits_vowel_pull_and_version() {
        let dir = tempdir("vp-grandchild");
        write(
            &dir,
            "mine.json",
            r#"{"schema_version":1,"language":"korean","name":"mine","type":"2bul",
                "inherits":"ko_2bul_noshift","layout":{"upper":{},"lower":{}}}"#,
        );
        let mut reg = ProfileRegistry::with_user_dir(dir.clone());
        reg.scan();
        let p = reg.find_raw("mine").unwrap();
        let r = resolve(&p, &reg).unwrap();
        assert!(r.vowel_pull_enabled());
        assert_eq!(r.schema_version, 4);
        assert!(vowel_pull_problem(&r).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 자식이 false 를 적으면 부모의 true 를 덮는다. 적지 않으면 부모 값을 따른다.
    #[test]
    fn vowel_pull_child_value_wins() {
        let off = parse_profile_str(
            r#"{"schema_version":4,"language":"korean","name":"x","type":"2bul",
                "inherits":"ko_2bul_noshift","layout":{"upper":{},"lower":{}},
                "supports_vowel_pull":false}"#,
        )
        .unwrap();
        assert!(!resolve(&off, &reg_builtin_only()).unwrap().vowel_pull_enabled());
        let unset = parse_profile_str(
            r#"{"schema_version":4,"language":"korean","name":"x","type":"2bul",
                "inherits":"ko_2bul_noshift","layout":{"upper":{},"lower":{}}}"#,
        )
        .unwrap();
        let p = resolve(&unset, &reg_builtin_only()).unwrap();
        assert!(p.vowel_pull_enabled());
        assert_eq!(p.schema_version, 4);
    }

    #[test]
    fn unpack_lone_double_inherits_child_value_wins() {
        let parse = |inherits: &str, field: &str| {
            parse_profile_str(&format!(
                r#"{{"schema_version":4,"language":"korean","name":"x","type":"3bul",
                    "inherits":"{inherits}","layout":{{"upper":{{}},"lower":{{}}}}{field}}}"#
            ))
            .unwrap()
        };
        let reg = reg_builtin_only();
        // 적지 않으면 base(3bul_noshift 의 명시 false)를 따른다.
        let p = resolve(&parse("ko_3bul_noshift", ""), &reg).unwrap();
        assert_eq!(p.unpack_lone_double_on_space, Some(false));
        // 자식 값이 이긴다.
        let on = parse("ko_3bul_noshift", r#","unpack_lone_double_on_space":true"#);
        let p = resolve(&on, &reg).unwrap();
        assert_eq!(p.unpack_lone_double_on_space, Some(true));
        assert_eq!(p.schema_version, 4);
        // base 가 값을 적지 않은 자판(ko_3bul390, schema 2)에서는 그대로 None → false.
        let p = resolve(&parse("ko_3bul390", ""), &reg).unwrap();
        assert_eq!(p.unpack_lone_double_on_space, None);
        assert!(!p.unpack_lone_double_default());
    }

    #[test]
    fn unpack_lone_double_without_targets_is_reported_not_rejected_or_rewritten() {
        let child = parse_profile_str(
            r#"{"schema_version":4,"language":"korean","name":"x","type":"2bul",
                "inherits":"ko_2bulstd","layout":{"upper":{},"lower":{}},
                "unpack_lone_double_on_space":true}"#,
        )
        .unwrap();
        // 대상이 없다는 사실은 알리되, 상속 해석은 값을 바꾸지 않는다(활성 규칙 세트는 사용자 설정이
        // 해석 뒤에 덮어쓰므로 여기서 값을 끄면 안 된다. 엔진이 최종 조합 맵으로 정한다).
        assert!(unpack_lone_double_problem(&child).is_some());
        let p = resolve(&child, &reg_builtin_only()).unwrap();
        assert_eq!(p.unpack_lone_double_on_space, Some(true));
        assert!(unpack_lone_double_problem(&p).is_some());
        // 꺼 둔 값에는 문제가 없다.
        let off = parse_profile_str(
            r#"{"schema_version":4,"language":"korean","name":"x","type":"2bul",
                "inherits":"ko_2bulstd","layout":{"upper":{},"lower":{}},
                "unpack_lone_double_on_space":false}"#,
        )
        .unwrap();
        assert!(unpack_lone_double_problem(&off).is_none());
    }

    // ── 테스트 유틸 ─────────────────────────────────────────────

    fn tempdir(name: &str) -> std::path::PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "unim-inherit-test-{}-{}-{}",
            std::process::id(),
            nanos,
            name
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &std::path::Path, filename: &str, content: &str) {
        use std::io::Write;
        let mut f = std::fs::File::create(dir.join(filename)).unwrap();
        f.write_all(content.as_bytes()).unwrap();
    }
}
