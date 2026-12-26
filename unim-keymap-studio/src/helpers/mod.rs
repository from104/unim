//! 헬퍼 모음.
//!
//! - `name_validator` : 이름 충돌·정규식 검사 (Phase B)
//! - `jamo_catalog`   : Cho/Jung/Jong 19/21/28 카탈로그 (Phase C/D)
//!
//! `LocalizedText` ko/en 추출은 `state::editor_state::localized_lang` 에 인라인.

pub mod config_override;
pub mod jamo_catalog;
pub mod name_validator;

/// 테스트 전용 — `UNIM_CONFIG_DIR` 을 임시 폴더로 돌린다. 환경변수는 프로세스 전역이라 한 번에
/// 한 테스트만 쓰도록 직렬화한다(저장·레지스트리를 만지는 테스트는 모두 이걸 거친다).
#[cfg(test)]
pub mod test_env {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    /// `f(config_root, layouts_dir)` 를 임시 설정 폴더에서 실행.
    pub fn with_temp_config<R>(f: impl FnOnce(&Path, &PathBuf) -> R) -> R {
        let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = std::env::temp_dir().join(format!("unim-studio-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let layouts = root.join("unim").join("layouts");
        std::fs::create_dir_all(&layouts).unwrap();
        // SAFETY: 이 변수를 만지는 시험은 위 잠금으로 한 번에 하나씩 돈다. C 쪽 getenv 를 부르는 스레드도 없다.
        unsafe { std::env::set_var("UNIM_CONFIG_DIR", &root) };
        let r = f(&root, &layouts);
        // SAFETY: 이 변수를 만지는 시험은 위 잠금으로 한 번에 하나씩 돈다. C 쪽 getenv 를 부르는 스레드도 없다.
        unsafe { std::env::remove_var("UNIM_CONFIG_DIR") };
        let _ = std::fs::remove_dir_all(&root);
        r
    }
}
