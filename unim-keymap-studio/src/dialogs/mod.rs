//! 다이얼로그 모음.
//!
//! - `save_as`         : Ctrl+Shift+S 다른 이름으로 저장 (Phase B)
//! - `key_edit`        : 자판 탭 키 셀 편집 (Phase C)
//! - `combo_edit`      : 조합 추가/편집 (Phase D)
//! - `rule_set_edit`   : rule_set 메타·active (Phase E)
//! - `key_meta_edit`   : key_meta 편집 (Phase F)
//! - `new_profile`     : Ctrl+N 새 자판 (Phase G)
//! - `duplicate_profile`: Ctrl+D 복제 (Phase G)
//! - `import_export`   : Ctrl+E / Ctrl+I (Phase G)
//! - `help`            : F1 (Phase G)
//! - `unsaved_guard`   : 미저장 변경 가드 (저장/버리기/취소)

pub mod combo_edit;
pub mod duplicate_profile;
pub mod help;
pub mod import_export;
pub mod key_edit;
pub mod key_meta_edit;
pub mod new_profile;
pub mod rule_set_edit;
pub mod save_as;
pub mod unsaved_guard;

use gtk4::prelude::*;
use libadwaita::prelude::*;
use libadwaita as adw;

/// 입력 행에서 Enter 를 누르면 `response` 로 확정한다(대화상자 기본 응답은 EntryRow 의 Enter 를
/// 받지 못한다). 응답이 비활성(검증 실패)이면 무시. 대화상자는 약한 참조로 잡아 순환을 피한다.
pub fn submit_on_enter(entry: &adw::EntryRow, dialog: &adw::MessageDialog, response: &'static str) {
    let dialog = dialog.downgrade();
    entry.connect_entry_activated(move |_| {
        if let Some(d) = dialog.upgrade() {
            if d.is_response_enabled(response) {
                d.response(response);
            }
        }
    });
}
