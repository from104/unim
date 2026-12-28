//! 한글 자판의 분류 — 자판이 많아져도 목록에서 찾을 수 있게 묶는다.
//!
//! 자판 파일에 분류 칸을 두지 않고 실제 구조에서 끌어낸다. 그래서 이미 있는 자판 파일도
//! 고치지 않고 제자리에 들어가고, 적힌 분류와 실제 동작이 어긋날 일이 없다.

use unim::keystroke::profile::{
    resolve_active_rule_set_names, resolve_inherits, LayoutProfile, ProfileRegistry,
};

/// 한글 자판 분류. 선언 순서가 목록에 보이는 순서다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayoutCategory {
    /// 두벌식.
    Dubeol,
    /// 첫소리·가운뎃소리·받침 글쇠가 따로 있는 세벌식.
    Sebeol,
    /// 한 글쇠가 차례에 따라 모음도 받침도 되는 세벌식(신세벌식, 3-P3 등).
    Galma,
    /// 여러 글쇠를 함께 눌러 치는 세벌식(안마태, 세모이 등).
    Moachigi,
    /// 위 어디에도 들지 않는 자판.
    Other,
}

/// 자판의 분류. 물려받은 값까지 보고, 부모를 찾지 못하면 파일에 적힌 것만으로 정한다.
#[must_use]
pub fn layout_category(profile: &LayoutProfile, registry: &ProfileRegistry) -> LayoutCategory {
    let resolved = resolve_inherits(profile, registry).ok();
    let p = resolved.as_ref().unwrap_or(profile);
    if p.layout_type.starts_with("2bul") {
        LayoutCategory::Dubeol
    } else if p.moachigi.is_some() {
        LayoutCategory::Moachigi
    } else if galma_in_use(p) {
        LayoutCategory::Galma
    } else if p.layout_type.starts_with("3bul") {
        LayoutCategory::Sebeol
    } else {
        LayoutCategory::Other
    }
}

/// 처음 고른 상태에서 갈마들이가 동작하는지. 꺼진 규칙 세트에만 있으면 세지 않는다.
fn galma_in_use(p: &LayoutProfile) -> bool {
    let active = resolve_active_rule_set_names(p);
    let sets = p.rule_sets.iter().filter(|(name, _)| active.contains(name)).filter_map(|(_, rs)| rs.key_meta.as_ref());
    p.key_meta
        .iter()
        .chain(sets)
        .flat_map(|m| m.values())
        .any(|m| m.galma.as_ref().is_some_and(|g| !g.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::keystroke::profile::parse_profile_str;

    #[test]
    fn category_follows_structure_and_inheritance() {
        let reg = ProfileRegistry::builtin_only();
        let of = |name: &str| layout_category(&reg.find_raw(name).unwrap(), &reg);
        assert_eq!(of("ko_2bul_noshift"), LayoutCategory::Dubeol);
        assert_eq!(of("ko_3bul390"), LayoutCategory::Sebeol);
        assert_eq!(of("ko_3bul_anmatae"), LayoutCategory::Moachigi);
        assert_eq!(of("ko_3bul_sin3_p2"), LayoutCategory::Galma);

        let mut json: serde_json::Value =
            serde_json::from_str(unim::keystroke::get_keymap_json("ko_3bul390")).unwrap();
        json["schema_version"] = 5.into();
        json["key_meta"]["f"] = serde_json::json!({ "galma": { "jung": "ㅏ" } });
        let p = parse_profile_str(&json.to_string()).unwrap();
        assert_eq!(layout_category(&p, &reg), LayoutCategory::Galma);

        // 모아치기는 부모가 선언해도 물려받는다. 부모가 없으면 적힌 종류로 정한다.
        let mut child = reg.find_raw("ko_3bul390").unwrap();
        child.inherits = Some("ko_3bul_anmatae".into());
        assert_eq!(layout_category(&child, &reg), LayoutCategory::Moachigi);
        child.inherits = Some("no_such_layout".into());
        assert_eq!(layout_category(&child, &reg), LayoutCategory::Sebeol);
        child.layout_type = "custom".into();
        assert_eq!(layout_category(&child, &reg), LayoutCategory::Other);
    }
}
