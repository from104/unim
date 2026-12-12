//! `config.yaml` 의 `engine.korean.active_rule_sets` 가 자판 프로필의 규칙 세트 선택을 덮는지 본다.
//!
//! 설정 앱에서 규칙 세트를 고르면 활성 한글 자판에 한해 config 쪽 목록이 프로필의
//! `active_rule_sets`/`rule_sets.<name>.active` 보다 우선한다. 편집기에서 토글해도 그 자판에선
//! 효과가 없으므로 확장 탭에 읽기 전용 안내를 띄운다.

use unim::config::{normalize_korean_layout_name, Config};

/// 순수 판정 — 설정의 활성 한글 자판(`cfg_layout`)과 같은 자판이고 목록이 지정돼 있으면 덮는다.
pub fn override_applies(
    cfg_layout: &str,
    cfg_active: Option<&Vec<String>>,
    profile_name: &str,
) -> bool {
    cfg_active.is_some()
        && normalize_korean_layout_name(cfg_layout) == normalize_korean_layout_name(profile_name)
}

/// 지금 디스크의 config 로 판정. 읽기 실패는 기본값 취급(= 덮지 않음).
pub fn settings_override_for(profile_name: &str) -> bool {
    let cfg = Config::load_from_default_path();
    override_applies(
        &cfg.engine.korean.layout,
        cfg.engine.korean.active_rule_sets.as_ref(),
        profile_name,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_only_to_active_layout_with_list() {
        let list = vec!["a".to_string()];
        assert!(override_applies("ko_3bul390", Some(&list), "ko_3bul390"));
        // 별칭도 같은 자판으로 본다.
        assert!(override_applies("390", Some(&list), "ko_3bul390"));
        assert!(!override_applies("ko_3bul390", Some(&list), "my390"));
        assert!(!override_applies("ko_3bul390", None, "ko_3bul390"));
        // 빈 목록("모두 끔")도 덮는 의도다.
        assert!(override_applies("ko_3bul390", Some(&vec![]), "ko_3bul390"));
    }
}
