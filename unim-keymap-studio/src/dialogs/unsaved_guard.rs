//! 미저장 변경 가드 — 저장 / 버리기 / 취소 3지선다.
//!
//! 창 닫기·새 자판·가져오기·복제·자판 전환처럼 현재 편집 버퍼를 버리게 되는 모든 동작은
//! 이 가드를 거친다. 버퍼가 깨끗하면(`dirty == false`) 다이얼로그 없이 바로 진행한다.

use std::rc::Rc;

use libadwaita::prelude::*;
use libadwaita::{self as adw};

use crate::state::SharedAppState;

/// `guard(proceed, cancelled)` — 깨끗하면 `proceed()` 바로 호출, 아니면 3지선다를 띄운다.
/// 저장 성공 또는 "버리고 계속" → `proceed()`, 취소/저장 실패 → `cancelled()`.
pub type Guard = Rc<dyn Fn(Rc<dyn Fn()>, Rc<dyn Fn()>)>;

/// 가드를 만든다. `save` 는 현재 편집 중인 자판을 저장하고 성공 여부를 돌려주는 콜백
/// (저장 액션과 같은 경로 — 이름 충돌 검사 포함).
pub fn make(
    window: &adw::ApplicationWindow,
    state: SharedAppState,
    save: Rc<dyn Fn() -> bool>,
) -> Guard {
    // 약한 참조 — 창이 가드를 (헤더 드롭다운 등을 통해) 쥐므로 가드가 창을 강하게 쥐면 순환이 된다.
    let window = window.downgrade();
    Rc::new(move |proceed: Rc<dyn Fn()>, cancelled: Rc<dyn Fn()>| {
        let Some(window) = window.upgrade() else {
            return;
        };
        let dirty = state
            .editor
            .borrow()
            .as_ref()
            .map(|e| e.dirty)
            .unwrap_or(false);
        if !dirty {
            proceed();
            return;
        }
        let dialog = adw::MessageDialog::new(
            Some(&window),
            Some(&rust_i18n::t!("discard_changes_title")),
            Some(&rust_i18n::t!("discard_changes_body")),
        );
        dialog.add_response("cancel", &rust_i18n::t!("discard_btn_keep"));
        dialog.add_response("discard", &rust_i18n::t!("discard_btn_discard"));
        dialog.add_response("save", &rust_i18n::t!("discard_btn_save"));
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");

        let save = save.clone();
        dialog.connect_response(None, move |_, resp| match resp {
            "discard" => proceed(),
            "save" => {
                if save() {
                    proceed();
                } else {
                    cancelled();
                }
            }
            _ => cancelled(),
        });
        dialog.present();
    })
}
