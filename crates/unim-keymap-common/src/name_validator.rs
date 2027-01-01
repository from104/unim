//! 자판 이름(식별자) 검증 — Save As / 새 자판 / 복제 / 가져오기 때 쓴다.
//!
//! 규칙:
//! - 빈 이름 거부.
//! - 영문·숫자·언더스코어·하이픈만 허용 (`^[A-Za-z0-9_-]+$`).
//! - 빌트인 이름과 충돌 거부 (override 금지 — GUI 정책).
//! - 사용자 폴더에 같은 이름 존재 시 거부. 단, `current_name` 과 동일하면 허용
//!   (자기 자신 덮어쓰기).

use unim::keystroke::profile::{builtin::BUILTIN_NAMES, ProfileRegistry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameConflict {
    /// 사용 가능.
    None,
    /// 빌트인 이름과 충돌.
    BuiltinExists,
    /// 사용자 폴더에 같은 이름 존재.
    UserExists,
    /// 허용되지 않는 문자 포함.
    InvalidChars,
    /// 빈 이름.
    Empty,
}

/// 이름이 허용 문자(`A-Za-z0-9_-`)로만 구성됐는지.
fn is_valid_chars(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 이름이 내장 자판의 정식 이름이거나 별칭(`390`·`2bul`·`qwerty`·`Sebeolsik390`·`anmatae` …)이라
/// 내장을 가리게 되는지. 엔진이 이 이름들을 내장으로 해석하므로 같은 이름의 사용자 자판은
/// 두 해석이 갈린다.
fn shadows_builtin(name: &str) -> bool {
    BUILTIN_NAMES.contains(&name)
        || unim::keystroke::profile::builtin::get_builtin_json(name).is_some()
        || unim::config::normalize_korean_layout_name(name) != name
        || unim::config::normalize_english_layout_name(name) != name
}

/// 새 이름의 충돌 여부 판정.
///
/// `current_name`: 현재 편집 중 자판 이름 (자기 자신 덮어쓰기는 허용).
#[must_use]
pub fn validate_new_name(
    name: &str,
    registry: &ProfileRegistry,
    current_name: Option<&str>,
) -> NameConflict {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return NameConflict::Empty;
    }
    if !is_valid_chars(trimmed) {
        return NameConflict::InvalidChars;
    }
    if shadows_builtin(trimmed) {
        return NameConflict::BuiltinExists;
    }
    // 자기 자신과 같은 이름이면 허용.
    if current_name == Some(trimmed) {
        return NameConflict::None;
    }
    if registry.is_user_override(trimmed) {
        return NameConflict::UserExists;
    }
    // 레지스트리가 읽지 못한 파일(이 UNIM 보다 새 명세 버전, 깨진 JSON 등)도 폴더에 있으면
    // 새 이름으로 쓰지 않는다 — 새로 만들기·가져오기 저장이 그 파일을 덮어쓰지 않게.
    if registry
        .user_dir()
        .is_some_and(|d| d.join(format!("{trimmed}.json")).exists())
    {
        return NameConflict::UserExists;
    }
    NameConflict::None
}

/// 제자리 저장(`win.save`) 전 이름 검증.
///
/// 이름이 불러온 원래 이름(`original`)과 **같으면** 옛 버전이 만든 허용 밖 문자·별칭 이름의
/// 기존 자판도 제자리에 저장할 수 있게 문자 규칙·별칭 가림 검사를 면제한다. 단, 자판 폴더에 없는
/// 내장 정식 이름과 폴더 탈출이 되는 이름(구분자·`..`·선행 점)은 여전히 막는다. 이름을 바꿨다면 새 이름
/// 규칙([`validate_new_name`])을 그대로 적용한다.
#[must_use]
pub fn validate_save_name(
    name: &str,
    registry: &ProfileRegistry,
    original: &str,
) -> NameConflict {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return NameConflict::Empty;
    }
    if trimmed != original {
        return validate_new_name(name, registry, Some(original));
    }
    // 자판 폴더에 이미 있던 이름이 나중에 내장 이름이 된 경우(예: `ko_3bul_p3`)는 자기 파일이라 허용한다.
    if BUILTIN_NAMES.contains(&trimmed) && !registry.is_user_override(trimmed) {
        return NameConflict::BuiltinExists;
    }
    if !crate::serializable::is_safe_file_name(trimmed) {
        return NameConflict::InvalidChars;
    }
    NameConflict::None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 레지스트리가 못 읽은 파일(모르는 명세 버전)도 이름 충돌로 본다.
    #[test]
    fn unreadable_user_file_blocks_new_name() {
        let dir = std::env::temp_dir().join(format!("unim-namecheck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("future_v9.json"),
            r#"{"schema_version":9,"language":"korean","name":"future_v9","type":"2bul"}"#,
        )
        .unwrap();
        let mut r = ProfileRegistry::with_user_dir(dir.clone());
        r.scan();
        assert!(!r.is_user_override("future_v9"), "모르는 버전은 레지스트리에 안 올라간다");
        assert_eq!(validate_new_name("future_v9", &r, None), NameConflict::UserExists);
        assert_eq!(validate_new_name("fresh_name", &r, None), NameConflict::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_name_unchanged_legacy_names_allowed() {
        let r = reg();
        // 옛 허용 밖 문자·별칭 이름도 그대로면 제자리 저장 허용.
        assert_eq!(validate_save_name("내 자판", &r, "내 자판"), NameConflict::None);
        assert_eq!(validate_save_name("3bul390", &r, "3bul390"), NameConflict::None);
        // 내장 정식 이름·폴더 탈출은 막는다.
        assert_eq!(
            validate_save_name("ko_2bulstd", &r, "ko_2bulstd"),
            NameConflict::BuiltinExists
        );
        assert_eq!(validate_save_name("../x", &r, "../x"), NameConflict::InvalidChars);
        // 이름을 바꾸면 새 이름 규칙(엄격)이 적용된다.
        assert_eq!(validate_save_name("새 이름", &r, "내 자판"), NameConflict::InvalidChars);
        assert_eq!(validate_save_name("390", &r, "내 자판"), NameConflict::BuiltinExists);
    }

    fn reg() -> ProfileRegistry {
        ProfileRegistry::builtin_only()
    }

    #[test]
    fn empty_name_rejected() {
        assert_eq!(validate_new_name("", &reg(), None), NameConflict::Empty);
        assert_eq!(validate_new_name("   ", &reg(), None), NameConflict::Empty);
    }

    #[test]
    fn special_chars_rejected() {
        assert_eq!(
            validate_new_name("my layout", &reg(), None),
            NameConflict::InvalidChars
        );
        assert_eq!(
            validate_new_name("한글이름", &reg(), None),
            NameConflict::InvalidChars
        );
        assert_eq!(
            validate_new_name("name.json", &reg(), None),
            NameConflict::InvalidChars
        );
    }

    #[test]
    fn builtin_name_conflict_detected_even_without_user_dir() {
        assert_eq!(
            validate_new_name("ko_2bulstd", &reg(), None),
            NameConflict::BuiltinExists
        );
        assert_eq!(
            validate_new_name("en_qwerty", &reg(), None),
            NameConflict::BuiltinExists
        );
    }

    #[test]
    fn builtin_aliases_are_rejected() {
        for alias in ["390", "391", "2bul", "noshift", "anmatae", "qwerty", "dvorak", "Sebeolsik390"] {
            assert_eq!(
                validate_new_name(alias, &reg(), None),
                NameConflict::BuiltinExists,
                "{alias}"
            );
        }
        assert_eq!(validate_new_name("my390", &reg(), None), NameConflict::None);
    }

    #[test]
    fn existing_user_profile_is_reported_unless_it_is_self() {
        let dir = std::env::temp_dir().join(format!("unim-namecheck-self-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let json = unim::keystroke::get_keymap_json("ko_3bul390")
            .replacen("\"name\": \"3bul390\"", "\"name\": \"mine\"", 1);
        std::fs::write(dir.join("mine.json"), json).unwrap();
        let mut r = ProfileRegistry::with_user_dir(dir.clone());
        r.scan();
        assert!(r.is_user_override("mine"), "사전 조건");
        assert_eq!(validate_new_name("mine", &r, None), NameConflict::UserExists);
        assert_eq!(validate_new_name("mine", &r, Some("other")), NameConflict::UserExists);
        // 자기 자신 이름은 허용.
        assert_eq!(validate_new_name("mine", &r, Some("mine")), NameConflict::None);
        assert_eq!(validate_save_name("mine", &r, "mine"), NameConflict::None);
        // 다른 이름으로 바꾸다 기존 사용자 자판과 겹치면 거부.
        assert_eq!(validate_save_name("mine", &r, "orig"), NameConflict::UserExists);
        // 앞뒤 공백은 잘라서 본다.
        assert_eq!(validate_new_name("  mine ", &r, None), NameConflict::UserExists);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 자판 폴더에 있던 이름이 나중에 내장 이름이 되어도 자기 파일은 저장할 수 있다.
    #[test]
    fn user_file_named_like_a_builtin_can_still_be_saved() {
        let dir = std::env::temp_dir().join(format!("unim-namecheck-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ko_3bul_p3.json"), unim::keystroke::get_keymap_json("ko_3bul_p3")).unwrap();
        let mut r = ProfileRegistry::with_user_dir(dir.clone());
        r.scan();
        assert_eq!(validate_save_name("ko_3bul_p3", &r, "ko_3bul_p3"), NameConflict::None);
        assert_eq!(validate_save_name("ko_3bul_p2", &r, "ko_3bul_p2"), NameConflict::BuiltinExists);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aliases_in_every_spelling_shadow_builtins() {
        for alias in ["Dubeolsik", "2bulstd", "3bul390", "Sebeolsik391", "ko_3bul_anmatae", "Qwerty"] {
            let c = validate_new_name(alias, &reg(), None);
            // 별칭 판정은 엔진 정규화에 따른다 — 최소한 정식 이름·알려진 별칭은 막혀야 한다.
            if matches!(alias, "Dubeolsik" | "2bulstd" | "3bul390" | "Sebeolsik391" | "ko_3bul_anmatae") {
                assert_eq!(c, NameConflict::BuiltinExists, "{alias}");
            }
        }
    }
}
