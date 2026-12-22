//! 자판을 연 시점(또는 마지막 저장)과 지금 버퍼의 차이. GUI 와 무관한 순수 계산.
//!
//! 기준은 `EditorState::original` 이다. 저장하면 기준이 새로 잡히고, 값을 되돌려 원래와 같아지면
//! 그 항목은 차이에서 빠진다.

use serde::Serialize;
use std::collections::BTreeMap;
use unim::keystroke::profile::{LayoutProfile, LayoutRows, LocalizedText, RawTriple, RuleSet};
use unim_keymap_common::keyboard_widget::cell_label_at;

/// 키 하나의 바뀐 글자.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyChange {
    pub row: u8,
    pub col: u8,
    pub old_upper: String,
    pub old_lower: String,
    pub new_upper: String,
    pub new_lower: String,
}

impl KeyChange {
    pub fn upper_changed(&self) -> bool {
        self.old_upper != self.new_upper
    }
    pub fn lower_changed(&self) -> bool {
        self.old_lower != self.new_lower
    }
}

/// 조합 범위.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComboScope {
    Cho,
    Jung,
    Jong,
}

/// 기본 탭에서 바뀔 수 있는 항목.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicField {
    Name,
    Language,
    LayoutType,
    Inherits,
    DisplayName,
    Description,
    Author,
    Version,
    License,
    Tags,
    Moachigi,
}

/// 차이 한 건.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeItem {
    Key(KeyChange),
    Basic(BasicField),
    Combo { scope: ComboScope, added: bool, triple: RawTriple },
    RuleSetAdded(String),
    RuleSetRemoved(String),
    RuleSetEdited(String),
    GlobalKeyMeta,
    ActiveRuleSets,
}

fn same<T: Serialize>(a: &T, b: &T) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn row_len(rows: &LayoutRows, r: usize) -> usize {
    match r {
        0 => rows.row1.len(),
        1 => rows.row2.len(),
        2 => rows.row3.len(),
        _ => rows.row4.len(),
    }
}

/// 키(행·열) 하나가 기준과 다른지.
pub fn key_changed(orig: &LayoutProfile, cur: &LayoutProfile, row: u8, col: u8) -> bool {
    cell_label_at(&orig.layout.upper, row, col) != cell_label_at(&cur.layout.upper, row, col)
        || cell_label_at(&orig.layout.lower, row, col) != cell_label_at(&cur.layout.lower, row, col)
}

/// 바뀐 키 목록(행·열 순).
pub fn key_changes(orig: &LayoutProfile, cur: &LayoutProfile) -> Vec<KeyChange> {
    let mut out = Vec::new();
    for r in 0..4usize {
        let n = row_len(&orig.layout.upper, r)
            .max(row_len(&orig.layout.lower, r))
            .max(row_len(&cur.layout.upper, r))
            .max(row_len(&cur.layout.lower, r));
        for c in 0..n {
            let (rr, cc) = (u8::try_from(r).unwrap_or(u8::MAX), u8::try_from(c).unwrap_or(u8::MAX));
            if key_changed(orig, cur, rr, cc) {
                out.push(KeyChange {
                    row: rr,
                    col: cc,
                    old_upper: cell_label_at(&orig.layout.upper, rr, cc).to_string(),
                    old_lower: cell_label_at(&orig.layout.lower, rr, cc).to_string(),
                    new_upper: cell_label_at(&cur.layout.upper, rr, cc).to_string(),
                    new_lower: cell_label_at(&cur.layout.lower, rr, cc).to_string(),
                });
            }
        }
    }
    out
}

/// 개수까지 센 비교(같은 조합을 한 번 더 넣거나 하나만 지운 경우도 잡는다).
fn combo_diff(out: &mut Vec<ChangeItem>, scope: ComboScope, old: &[RawTriple], new: &[RawTriple]) {
    let mut rest: Vec<&RawTriple> = new.iter().collect();
    for t in old {
        match rest.iter().position(|n| *n == t) {
            Some(i) => {
                rest.remove(i);
            }
            None => out.push(ChangeItem::Combo { scope, added: false, triple: t.clone() }),
        }
    }
    for t in rest {
        out.push(ChangeItem::Combo { scope, added: true, triple: t.clone() });
    }
}

/// 현지화 문자열을 비교용 맵으로. 한 문자열(`Single`)은 한국어 항목, 빈 값은 없는 것으로 본다 —
/// 편집기가 `Single` 을 맵으로 바꿔 쓰므로 같은 내용이면 같게 봐야 한다.
fn localized_map(t: Option<&LocalizedText>) -> BTreeMap<String, String> {
    match t {
        None => BTreeMap::new(),
        Some(LocalizedText::Single(s)) => {
            let mut m = BTreeMap::new();
            if !s.is_empty() {
                m.insert("ko".to_string(), s.clone());
            }
            m
        }
        Some(LocalizedText::Map(m)) => m.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect(),
    }
}

fn same_localized(a: Option<&LocalizedText>, b: Option<&LocalizedText>) -> bool {
    localized_map(a) == localized_map(b)
}

/// 규칙 세트 비교: 설명은 현지화 정규화로, 나머지는 JSON 으로.
fn same_rule_set(a: &RuleSet, b: &RuleSet) -> bool {
    let strip = |r: &RuleSet| {
        let mut v = serde_json::to_value(r).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.remove("description");
        }
        v
    };
    same_localized(a.description.as_ref(), b.description.as_ref()) && strip(a) == strip(b)
}

fn sorted_names(v: Option<&Vec<String>>) -> Option<Vec<String>> {
    v.map(|v| {
        let mut v = v.clone();
        v.sort();
        v
    })
}

/// 기준과 지금의 모든 차이. 순서: 기본 → 키 → 조합 → 규칙 세트 → 전역 키 메타.
pub fn diff(orig: &LayoutProfile, cur: &LayoutProfile) -> Vec<ChangeItem> {
    let mut out = Vec::new();
    let basic: [(BasicField, bool); 11] = [
        (BasicField::Name, orig.name == cur.name),
        (BasicField::Language, orig.language == cur.language),
        (BasicField::LayoutType, orig.layout_type == cur.layout_type),
        (BasicField::Inherits, orig.inherits == cur.inherits),
        (BasicField::DisplayName, same_localized(orig.metadata.display_name.as_ref(), cur.metadata.display_name.as_ref())),
        (BasicField::Description, same_localized(orig.metadata.description.as_ref(), cur.metadata.description.as_ref())),
        (BasicField::Author, orig.metadata.author == cur.metadata.author),
        (BasicField::Version, orig.metadata.version == cur.metadata.version),
        (BasicField::License, orig.metadata.license == cur.metadata.license),
        (BasicField::Tags, orig.metadata.tags == cur.metadata.tags),
        (BasicField::Moachigi, orig.moachigi.is_some() == cur.moachigi.is_some()),
    ];
    out.extend(basic.iter().filter(|(_, eq)| !eq).map(|(f, _)| ChangeItem::Basic(*f)));
    out.extend(key_changes(orig, cur).into_iter().map(ChangeItem::Key));
    let empty: Vec<RawTriple> = Vec::new();
    for (scope, pick) in [
        (ComboScope::Cho, 0usize),
        (ComboScope::Jung, 1),
        (ComboScope::Jong, 2),
    ] {
        let get = |p: &LayoutProfile| -> Vec<RawTriple> {
            p.combinations
                .as_ref().map_or_else(|| empty.clone(), |b| match pick {
                    0 => b.cho.clone(),
                    1 => b.jung.clone(),
                    _ => b.jong.clone(),
                })
        };
        combo_diff(&mut out, scope, &get(orig), &get(cur));
    }
    for (name, rs) in &cur.rule_sets {
        match orig.rule_sets.get(name) {
            None => out.push(ChangeItem::RuleSetAdded(name.clone())),
            Some(o) if !same_rule_set(o, rs) => out.push(ChangeItem::RuleSetEdited(name.clone())),
            Some(_) => {}
        }
    }
    for name in orig.rule_sets.keys().filter(|n| !cur.rule_sets.contains_key(*n)) {
        out.push(ChangeItem::RuleSetRemoved(name.clone()));
    }
    if !same(&orig.key_meta, &cur.key_meta) {
        out.push(ChangeItem::GlobalKeyMeta);
    }
    if sorted_names(orig.active_rule_sets.as_ref()) != sorted_names(cur.active_rule_sets.as_ref()) {
        out.push(ChangeItem::ActiveRuleSets);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use unim::keystroke::profile::load_builtin_profile;

    fn p() -> LayoutProfile {
        load_builtin_profile("ko_3bul390").unwrap()
    }

    #[test]
    fn identical_profiles_have_no_diff() {
        let a = p();
        assert_eq!(diff(&a, &a.clone()), [] as [ChangeItem; 0]);
        assert_eq!(key_changes(&a, &a.clone()), [] as [KeyChange; 0]);
    }

    #[test]
    fn key_change_is_found_and_reverts_to_unchanged() {
        let a = p();
        let mut b = a.clone();
        let old = b.layout.lower.row2[0].clone();
        b.layout.lower.row2[0] = "x".into();
        let ch = key_changes(&a, &b);
        assert_eq!(ch.len(), 1);
        assert_eq!((ch[0].row, ch[0].col), (1, 0));
        assert!(ch[0].lower_changed() && !ch[0].upper_changed());
        assert!(key_changed(&a, &b, 1, 0));
        assert!(!key_changed(&a, &b, 1, 1));
        // 되돌리면 그대로.
        b.layout.lower.row2[0] = old;
        assert_eq!(key_changes(&a, &b), [] as [KeyChange; 0]);
        assert!(!key_changed(&a, &b, 1, 0));
    }

    #[test]
    fn combo_added_and_removed_are_listed() {
        let a = p();
        let mut b = a.clone();
        let blk = b.combinations.as_mut().unwrap();
        let removed = blk.jong.remove(0);
        blk.cho.push(RawTriple { first: "ㅂ".into(), second: "ㅅ".into(), result: "ㅄ".into() });
        let items = diff(&a, &b);
        assert!(items.contains(&ChangeItem::Combo { scope: ComboScope::Jong, added: false, triple: removed }));
        assert!(items.iter().any(|i| matches!(i, ChangeItem::Combo { scope: ComboScope::Cho, added: true, .. })));
    }

    #[test]
    fn basic_and_rule_set_changes() {
        let a = load_builtin_profile("ko_2bul_noshift").unwrap();
        let mut b = a.clone();
        b.metadata.author = Some("someone".into());
        b.layout_type = "2bul-x".into();
        let items = diff(&a, &b);
        assert!(items.contains(&ChangeItem::Basic(BasicField::Author)));
        assert!(items.contains(&ChangeItem::Basic(BasicField::LayoutType)));
        let name = a.rule_sets.keys().next().cloned().expect("rule set");
        b.rule_sets.get_mut(&name).unwrap().active = !a.rule_sets[&name].active;
        assert!(diff(&a, &b).contains(&ChangeItem::RuleSetEdited(name.clone())));
        let rs = b.rule_sets.remove(&name).unwrap();
        assert!(diff(&a, &b).contains(&ChangeItem::RuleSetRemoved(name.clone())));
        b.rule_sets.insert("zz_new".into(), rs);
        assert!(diff(&a, &b).contains(&ChangeItem::RuleSetAdded("zz_new".into())));
    }

    #[test]
    fn duplicate_combo_counts_are_compared() {
        let a = p();
        let mut b = a.clone();
        let dup = b.combinations.as_ref().unwrap().cho[0].clone();
        b.combinations.as_mut().unwrap().cho.push(dup.clone());
        assert_eq!(
            diff(&a, &b),
            vec![ChangeItem::Combo { scope: ComboScope::Cho, added: true, triple: dup.clone() }]
        );
        // 원래 있던 하나를 지우면 하나가 줄었다고 나온다.
        let mut c = b.clone();
        c.combinations.as_mut().unwrap().cho.truncate(1);
        let removed = diff(&b, &c);
        assert!(removed.iter().all(|i| matches!(i, ChangeItem::Combo { added: false, .. })));
        assert_ne!(removed, [] as [ChangeItem; 0]);
    }

    #[test]
    fn localized_single_and_map_are_equal_when_same_text() {
        let a = p();
        let mut b = a.clone();
        let ko = match &a.metadata.display_name {
            Some(LocalizedText::Single(s)) => s.clone(),
            other => panic!("빌트인 표시 이름이 Single 이 아님: {other:?}"),
        };
        let mut m = BTreeMap::new();
        m.insert("ko".to_string(), ko);
        m.insert("en".to_string(), String::new());
        b.metadata.display_name = Some(LocalizedText::Map(m));
        assert_eq!(diff(&a, &b), [] as [ChangeItem; 0]);
        // 글이 다르면 다르다.
        if let Some(LocalizedText::Map(m)) = b.metadata.display_name.as_mut() {
            m.insert("en".to_string(), "x".into());
        }
        assert!(diff(&a, &b).contains(&ChangeItem::Basic(BasicField::DisplayName)));
    }

    #[test]
    fn rule_set_description_form_change_is_not_an_edit() {
        let a = load_builtin_profile("ko_3bul390").unwrap();
        let mut b = a.clone();
        let (name, rs) = b.rule_sets.iter_mut().find(|(_, r)| matches!(r.description, Some(LocalizedText::Single(_)))).expect("Single 설명을 가진 규칙 세트");
        let name = name.clone();
        if let Some(LocalizedText::Single(s)) = rs.description.clone() {
            let mut m = BTreeMap::new();
            m.insert("ko".to_string(), s);
            rs.description = Some(LocalizedText::Map(m));
        }
        assert!(diff(&a, &b).is_empty(), "{name}");
    }

    #[test]
    fn derived_schema_version_and_active_order_do_not_count() {
        let a = p();
        let mut b = a.clone();
        b.schema_version = a.schema_version + 1;
        assert_eq!(diff(&a, &b), [] as [ChangeItem; 0]);
        let mut a2 = a.clone();
        a2.active_rule_sets = Some(vec!["a".into(), "b".into()]);
        let mut b2 = a2.clone();
        b2.active_rule_sets = Some(vec!["b".into(), "a".into()]);
        assert_eq!(diff(&a2, &b2), [] as [ChangeItem; 0]);
        b2.active_rule_sets = Some(vec!["a".into()]);
        assert!(diff(&a2, &b2).contains(&ChangeItem::ActiveRuleSets));
    }

    type FieldEdit = (BasicField, Box<dyn Fn(&mut LayoutProfile)>);

    #[test]
    fn every_basic_field_is_detected() {
        let a = p();
        let edits: Vec<FieldEdit> = vec![
            (BasicField::Name, Box::new(|p| p.name.push('x'))),
            (BasicField::Language, Box::new(|p| p.language = "english".into())),
            (BasicField::Inherits, Box::new(|p| p.inherits = Some("zz".into()))),
            (BasicField::Version, Box::new(|p| p.metadata.version = Some("9.9".into()))),
            (BasicField::License, Box::new(|p| p.metadata.license = Some("MIT".into()))),
            (BasicField::Tags, Box::new(|p| p.metadata.tags.push("t".into()))),
            (BasicField::Moachigi, Box::new(|p| p.moachigi = Some(unim::keystroke::profile::schema::MoachigiSpec::default()))),
        ];
        for (field, f) in edits {
            let mut b = a.clone();
            f(&mut b);
            assert!(diff(&a, &b).contains(&ChangeItem::Basic(field)), "{field:?}");
        }
        let mut b = a.clone();
        b.key_meta = Some(std::collections::HashMap::default());
        let mut c = b.clone();
        c.key_meta.as_mut().unwrap().insert("zz".into(), unim::keystroke::profile::schema::KeyMeta::default());
        assert!(diff(&b, &c).contains(&ChangeItem::GlobalKeyMeta));
    }

    #[test]
    fn rows_of_different_length_are_compared_cell_by_cell() {
        let a = p();
        let mut b = a.clone();
        b.layout.lower.row2.push("q".into());
        let ks = key_changes(&a, &b);
        assert_eq!(ks.len(), 1);
        assert_eq!(ks[0].col as usize, a.layout.lower.row2.len());
    }
}
