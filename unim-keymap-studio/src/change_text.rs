//! 변경 목록(`state::changes`)을 사용자가 읽을 줄로 바꾼다. 저장 확인창에 쓴다.

use rust_i18n::t;

use crate::keyboard::{
    conjoining_role, display_jamo, key_caps, physical_label_in, KeyCapData, ROLE_CHO, ROLE_JONG, ROLE_JUNG,
};
use crate::state::changes::{BasicField, ChangeItem, ComboScope, KeyChange};

fn shown(s: &str) -> String {
    if s.is_empty() {
        return t!("change_empty").to_string();
    }
    let d = display_jamo(s);
    // 첫가끝 자모는 호환 자모로 그려 초성과 종성이 같아 보이므로 역할을 덧붙인다.
    match conjoining_role(s) {
        Some(ROLE_CHO) => format!("{d}({})", t!("change_scope_cho")),
        Some(ROLE_JUNG) => format!("{d}({})", t!("change_scope_jung")),
        Some(ROLE_JONG) => format!("{d}({})", t!("change_scope_jong")),
        _ => d,
    }
}

fn field_name(f: BasicField) -> String {
    match f {
        BasicField::Name => t!("change_field_name"),
        BasicField::Language => t!("change_field_language"),
        BasicField::LayoutType => t!("change_field_type"),
        BasicField::Inherits => t!("change_field_inherits"),
        BasicField::DisplayName => t!("change_field_display_name"),
        BasicField::Description => t!("change_field_description"),
        BasicField::Author => t!("change_field_author"),
        BasicField::Version => t!("change_field_version"),
        BasicField::License => t!("change_field_license"),
        BasicField::Tags => t!("change_field_tags"),
        BasicField::Moachigi => t!("change_field_moachigi"),
    }
    .to_string()
}

fn scope_name(s: ComboScope) -> String {
    match s {
        ComboScope::Cho => t!("change_scope_cho"),
        ComboScope::Jung => t!("change_scope_jung"),
        ComboScope::Jong => t!("change_scope_jong"),
    }
    .to_string()
}

/// 물리 키 이름. 표준 배열 밖의 칸이면 행·열 번호로 적는다.
fn key_name(caps: &[KeyCapData], k: &KeyChange) -> String {
    let name = physical_label_in(caps, i32::from(k.row), i32::from(k.col));
    if name.is_empty() {
        t!("change_key_pos", row = k.row + 1, col = k.col + 1).to_string()
    } else {
        name.to_uppercase()
    }
}

fn key_line(k: &KeyChange, caps: &[KeyCapData]) -> String {
    let mut parts = Vec::new();
    if k.upper_changed() {
        parts.push(
            t!(
                "change_key_upper",
                old = shown(&k.old_upper),
                new = shown(&k.new_upper)
            )
            .to_string(),
        );
    }
    if k.lower_changed() {
        parts.push(
            t!(
                "change_key_lower",
                old = shown(&k.old_lower),
                new = shown(&k.new_lower)
            )
            .to_string(),
        );
    }
    t!(
        "change_key",
        key = key_name(caps, k),
        what = parts.join(", ")
    )
    .to_string()
}

fn item_line(it: &ChangeItem, caps: &[KeyCapData]) -> String {
    match it {
        ChangeItem::Basic(_) => String::new(),
        ChangeItem::Key(k) => key_line(k, caps),
        ChangeItem::Combo { scope, added, triple } => t!(
            if *added { "change_combo_added" } else { "change_combo_removed" },
            scope = scope_name(*scope),
            a = display_jamo(&triple.first),
            b = display_jamo(&triple.second),
            c = display_jamo(&triple.result)
        )
        .to_string(),
        ChangeItem::RuleSetAdded(n) => t!("change_rs_added", name = n).to_string(),
        ChangeItem::RuleSetRemoved(n) => t!("change_rs_removed", name = n).to_string(),
        ChangeItem::RuleSetEdited(n) => t!("change_rs_edited", name = n).to_string(),
        ChangeItem::GlobalKeyMeta => t!("change_global_meta").to_string(),
        ChangeItem::ActiveRuleSets => t!("change_active_sets").to_string(),
    }
}

/// 차이 목록을 줄로. 기본 항목은 한 줄로 묶고, `max` 줄을 넘으면 "외 N건" 한 줄로 줄인다.
/// 보일 줄만 만든다(키가 아주 많이 바뀌어도 나머지는 세기만 한다).
pub fn lines(items: &[ChangeItem], max: usize) -> Vec<String> {
    let basics: Vec<String> = items
        .iter()
        .filter_map(|i| match i {
            ChangeItem::Basic(f) => Some(field_name(*f)),
            _ => None,
        })
        .collect();
    let others: Vec<&ChangeItem> = items.iter().filter(|i| !matches!(i, ChangeItem::Basic(_))).collect();
    let total = others.len() + usize::from(!basics.is_empty());
    // 넘치면 마지막 한 줄은 "외 N건" 몫이다.
    let shown_n = if max > 0 && total > max { max - 1 } else { total };
    let caps = key_caps(None, None);
    let mut out: Vec<String> = Vec::new();
    if !basics.is_empty() && shown_n > 0 {
        out.push(t!("change_basic", fields = basics.join(", ")).to_string());
    }
    for it in &others {
        if out.len() >= shown_n {
            break;
        }
        out.push(item_line(it, &caps));
    }
    if shown_n < total {
        out.push(t!("change_more", n = total - shown_n).to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::changes::diff;
    use unim::keystroke::profile::load_builtin_profile;

    #[test]
    fn no_changes_no_lines() {
        let a = load_builtin_profile("ko_3bul390").unwrap();
        assert_eq!(lines(&diff(&a, &a.clone()), 8), [] as [std::string::String; 0]);
    }

    #[test]
    fn key_line_names_the_physical_key_and_caps_the_list() {
        let a = load_builtin_profile("ko_3bul390").unwrap();
        let mut b = a.clone();
        b.layout.lower.row3[6] = "x".into();
        let l = lines(&diff(&a, &b), 8);
        assert_eq!(l.len(), 1);
        assert!(l[0].contains('J'), "{}", l[0]);
        assert!(l[0].contains('x'), "{}", l[0]);
        // 키가 많이 바뀌면 상한 줄로 줄이고 마지막 줄은 "외 N건".
        for key in b.layout.lower.row2.iter_mut().take(10) {
            *key = "z".into();
        }
        let l = lines(&diff(&a, &b), 4);
        assert_eq!(l.len(), 4);
    }

    use crate::state::changes::{BasicField, ChangeItem, ComboScope, KeyChange};
    use unim::keystroke::profile::RawTriple;

    fn kc(row: u8, col: u8, old: &str, new: &str) -> KeyChange {
        KeyChange {
            row,
            col,
            old_upper: String::new(),
            old_lower: old.into(),
            new_upper: String::new(),
            new_lower: new.into(),
        }
    }

    #[test]
    fn grouped_basic_line_and_other_items() {
        let items = vec![
            ChangeItem::Basic(BasicField::Author),
            ChangeItem::Basic(BasicField::Tags),
            ChangeItem::Combo {
                scope: ComboScope::Jong,
                added: true,
                triple: RawTriple { first: "ㄴ".into(), second: "ㅅ".into(), result: "ㄵ".into() },
            },
            ChangeItem::RuleSetEdited("r1".into()),
            ChangeItem::GlobalKeyMeta,
            ChangeItem::ActiveRuleSets,
        ];
        let l = lines(&items, 8);
        assert_eq!(l.len(), 5);
        assert!(l[0].contains("저자") || l[0].to_lowercase().contains("author"), "{}", l[0]);
        assert!(l[1].contains('ㄵ'), "{}", l[1]);
        assert!(l[2].contains("r1"));
    }

    #[test]
    fn overflow_line_counts_the_hidden_items() {
        let items: Vec<ChangeItem> = (0..10).map(|c| ChangeItem::Key(kc(2, c, "a", "b"))).collect();
        let l = lines(&items, 4);
        assert_eq!(l.len(), 4);
        assert!(l[3].contains('7'), "숨긴 7건이 적혀야 한다: {}", l[3]);
        // 상한 이하면 그대로, max 0 이면 자르지 않는다.
        assert_eq!(lines(&items, 10).len(), 10);
        assert_eq!(lines(&items, 0).len(), 10);
        assert_eq!(lines(&items, 1).len(), 1);
    }

    #[test]
    fn conjoining_jamo_are_told_apart_from_compat_ones() {
        // 초성 ㄴ(U+3134) 과 종성 ㄴ(U+11AB)이 같은 글자처럼 보이면 안 된다.
        let items = vec![ChangeItem::Key(kc(2, 1, "\u{11AB}", "\u{3134}"))];
        let l = lines(&items, 8);
        let (a, b) = l[0].split_once('→').unwrap();
        assert_ne!(a.trim_end().rsplit(' ').next(), b.trim().split(' ').next());
        assert!(a.contains('(') && !b.contains('('), "{}", l[0]);
    }

    #[test]
    fn empty_label_and_out_of_range_column_are_readable() {
        let items = vec![ChangeItem::Key(kc(1, 40, "", "a"))];
        let l = lines(&items, 8);
        assert!(!l[0].contains("키  "), "{}", l[0]);
        assert!(l[0].contains("41"), "범위 밖 열은 번호로: {}", l[0]);
        assert!(l[0].contains('(') || l[0].contains('∅'), "{}", l[0]);
    }

    #[test]
    fn upper_and_lower_in_one_key_share_one_line() {
        let mut k = kc(2, 0, "a", "b");
        k.old_upper = "A".into();
        k.new_upper = "B".into();
        let l = lines(&[ChangeItem::Key(k)], 8);
        assert_eq!(l.len(), 1);
        assert!(l[0].contains(','), "{}", l[0]);
    }
}
