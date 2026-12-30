//! 언어 표시줄 메뉴의 자판·음성 모델 빠른 선택.
//!
//! 메뉴를 그리는 길이 둘(`TrackPopupMenuEx` 와 `ITfMenu`)이라, 무엇을 보일지는 [`build`] 가 나무로
//! 만들고 두 길은 그 나무를 옮겨 그리기만 한다. 목록과 저장 규칙은 코어 `unim::quick_menu` 에 있다.

use unim::quick_menu::{QuickItem, QuickKind, QuickMenu};

/// 빠른 선택 항목 ID 의 시작. 고정 항목(`MENU_ID_*`)과 겹치지 않는다.
pub const FIRST_ID: u32 = 1000;

/// 메뉴 한 줄.
#[derive(Debug, PartialEq, Eq)]
pub enum Node {
    Item { id: u32, label: String, checked: bool },
    Sub { label: String, children: Vec<Node> },
}

/// 메뉴 나무와, 항목 ID(`FIRST_ID` + 자리)가 가리키는 설정 값.
#[derive(Debug, Default)]
pub struct QuickTree {
    pub nodes: Vec<Node>,
    choices: Vec<(QuickKind, String)>,
}

impl QuickTree {
    /// 항목 ID 가 가리키는 설정 값. 빠른 선택 항목이 아니면 `None`.
    pub fn choice(&self, id: u32) -> Option<&(QuickKind, String)> {
        self.choices.get(usize::try_from(id.checked_sub(FIRST_ID)?).ok()?)
    }

    fn items(&mut self, kind: QuickKind, items: &[QuickItem], current: &str) -> Vec<Node> {
        items
            .iter()
            .filter_map(|i| {
                let id = FIRST_ID.checked_add(u32::try_from(self.choices.len()).ok()?)?;
                self.choices.push((kind, i.id.clone()));
                Some(Node::Item { id, label: menu_text(&i.label), checked: i.id == current })
            })
            .collect()
    }
}

/// 빠른 선택 하위 메뉴들. 한글 자판은 분류마다 한 단계 더 들어간다.
pub fn build(menu: &QuickMenu) -> QuickTree {
    let mut tree = QuickTree::default();
    for kind in QuickKind::ALL {
        let section = menu.section(kind);
        if section.items.is_empty() {
            continue;
        }
        let mut children = Vec::new();
        for (group, items) in section.groups() {
            let rows = tree.items(kind, items, &section.current);
            if group.is_empty() {
                children.extend(rows);
            } else {
                children.push(Node::Sub { label: menu_text(group), children: rows });
            }
        }
        tree.nodes.push(Node::Sub { label: menu_text(&section.heading()), children });
    }
    tree
}

/// 메뉴 이름의 `&` 는 단축 글자 표시로 읽히므로 겹쳐 적는다.
fn menu_text(s: &str) -> String {
    s.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::quick_menu::QuickSection;

    #[test]
    fn ids_lead_back_to_the_chosen_value() {
        let item = |id: &str, group| QuickItem { id: id.into(), label: format!("{id}&"), group };
        let menu = QuickMenu {
            korean_layout: QuickSection {
                title: "한글 자판",
                current: "b".into(),
                items: vec![item("a", "두벌식"), item("b", "세벌식")],
            },
            english_layout: QuickSection { title: "영문 자판", current: "q".into(), items: vec![item("q", "")] },
            voice_model: QuickSection::default(),
        };
        let tree = build(&menu);
        let row = |id, label: &str, checked| Node::Item { id, label: label.into(), checked };
        let sub = |label: &str, children| Node::Sub { label: label.into(), children };
        assert_eq!(
            tree.nodes,
            [
                sub("한글 자판: b&&", vec![sub("두벌식", vec![row(1000, "a&&", false)]), sub("세벌식", vec![row(1001, "b&&", true)])]),
                sub("영문 자판: q&&", vec![row(1002, "q&&", true)]),
            ]
        );
        assert_eq!(tree.choice(1002), Some(&(QuickKind::EnglishLayout, "q".into())));
        assert_eq!((tree.choice(5), tree.choice(1003)), (None, None));
    }
}
