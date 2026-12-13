//! `mode_sharing: Global` — 프로세스 간 한/영 공유의 TSF 쪽 얇은 어댑터.
//!
//! 저장소는 `unim_windows_common::mode_share`(세션 로컬 공유 메모리), 판정은 순수 로직
//! `unim::mode_share`. 이 모듈은 둘을 잇고 **저장소를 못 여는 호스트(AppContainer 등)에서 로그를 한 번만**
//! 남긴다. 저장소 실패는 언제나 "프로세스별 한/영(예전 동작)"으로 조용히 degrade 한다.

use std::sync::Once;

use unim::config::InputCategory;
use unim_windows_common::mode_share::{self, Snapshot};

static LOG_ONCE: Once = Once::new();

fn note_unavailable(why: &str) {
    LOG_ONCE.call_once(|| {
        crate::register::dbg_log(&format!(
            "mode_share: 공유 불가 → 프로세스별 한/영으로 동작 ({why})"
        ));
    });
}

/// 현재 공유 칸. 열 수 없으면 `None`(로그 1회).
pub fn read() -> Option<Snapshot> {
    match mode_share::read() {
        Ok(s) => Some(s),
        Err(why) => {
            note_unavailable(why);
            None
        }
    }
}

/// 카테고리 게시. 성공하면 새 순번.
pub fn publish(cat: InputCategory) -> Option<u64> {
    match mode_share::publish(cat) {
        Ok(seq) => {
            crate::register::dbg_log(&format!("mode_share: 게시 category={cat:?} seq={seq}"));
            Some(seq)
        }
        Err(why) => {
            note_unavailable(why);
            None
        }
    }
}
