//! 0.5.x 까지 YAML 로 쓰던 사용자 파일을 JSON 으로 한 번 옮긴다.
//!
//! 대상: `config`, `typefix-userdict`, `typefix-blacklist`, `hanja-userdict`, `emoji-recent`
//! (모두 설정 폴더 바로 아래, 확장자만 `.yaml` → `.json`).
//!
//! 규칙
//! - JSON 파일이 이미 있으면 아무것도 하지 않는다(옮김은 한 번뿐이고, 그 뒤에는 JSON 이 진실이다).
//! - 옛 YAML 파일은 **지우지도 고치지도 않는다**. 옮김이 잘못돼도 사용자가 되살릴 수 있고,
//!   0.5.x 로 되돌아가도 옛 설정을 그대로 읽는다.
//! - YAML 은 해당 형(`T`)으로 읽어 JSON 으로 쓴다. 형을 거치므로 0.5.x 와 같은 해석(옛 필드 기본값·
//!   enum 표기)을 그대로 따른다.
//! - 로그에는 파일 종류와 위치(줄·열)만 남긴다. 사용자 단어·serde 오류 문장은 싣지 않는다.
//! - 개인 파일(사전·억제 단어·이모지 기록)은 [`crate::atomic_io::atomic_write`] 가 UWP 읽기 거부를
//!   함께 건다. 옛 YAML 이름도 [`crate::private_files`] 목록에 남겨 둔다.
//!
//! YAML 읽기(`serde_norway`)는 이 모듈에서만 쓴다. 옛 파일이 충분히 사라지면 모듈째 걷어낸다.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;

/// 옮김 결과.
#[derive(Debug)]
pub enum Migration<T> {
    /// JSON 이 이미 있거나 옛 YAML 이 없다(또는 비어 있다).
    NotNeeded,
    /// 옛 YAML 을 읽어 JSON 으로 썼다.
    Migrated,
    /// 옛 YAML 은 읽었지만 JSON 을 쓰지 못했다. 이번 실행은 읽은 값으로 돈다.
    Unwritable(T),
    /// 옛 YAML 내용이 깨져 옮기지 못했다. 옛 파일은 그대로 둔다.
    Failed,
    /// 옛 YAML 이 있는데 읽지 못했다(잠김·권한 등). 내용은 멀쩡할 수 있으므로 호출자는
    /// 새 JSON 을 만들면 안 된다 — 만들면 다음 실행부터 옮김을 건너뛴다.
    ReadFailed(String),
}

/// `json_path` 와 짝인 옛 YAML 경로(같은 폴더·같은 이름, 확장자 `.yaml`).
#[must_use]
pub fn legacy_path(json_path: &Path) -> PathBuf {
    json_path.with_extension("yaml")
}

/// `json_path` 가 없고 옛 YAML 짝이 있으면 읽어서 JSON 으로 쓴다.
#[must_use]
pub fn migrate<T: DeserializeOwned + Serialize>(json_path: &Path, what: &str) -> Migration<T> {
    // 깨진 심볼릭 링크도 "있음" 으로 본다 — 사용자가 둔 링크를 옮김이 덮어쓰지 않게.
    if fs::symlink_metadata(json_path).is_ok() {
        return Migration::NotNeeded;
    }
    if json_path.extension().and_then(|e| e.to_str()) != Some("json") {
        return Migration::NotNeeded;
    }
    let yaml_path = legacy_path(json_path);
    let content = match fs::read_to_string(&yaml_path) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Migration::NotNeeded,
        // UTF-8 이 아닌 내용은 다시 읽어도 같다 — 깨진 파일로 본다.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            crate::unim_log!("ENGINE", "{what}: 옛 YAML 이 UTF-8 이 아니라 옮기지 않음");
            return Migration::Failed;
        }
        Err(e) => {
            crate::unim_log!("ENGINE", "{what}: 옛 YAML 을 읽지 못해 옮기지 않음 ({:?})", e.kind());
            return Migration::ReadFailed(e.to_string());
        }
    };
    if content.trim().is_empty() {
        return Migration::NotNeeded;
    }
    let value: T = match serde_norway::from_str(&content) {
        Ok(v) => v,
        Err(e) => {
            let loc = e.location();
            crate::unim_log!(
                "ENGINE",
                "{what}: 옛 YAML 파싱 실패 (줄 {}, 열 {}) — 옮기지 않고 옛 파일은 그대로 둔다",
                loc.as_ref().map_or(0, serde_norway::Location::line),
                loc.as_ref().map_or(0, serde_norway::Location::column)
            );
            return Migration::Failed;
        }
    };
    let Ok(json) = serde_json::to_string_pretty(&value) else {
        crate::unim_log!("ENGINE", "{what}: JSON 직렬화 실패 — 옮기지 않음");
        return Migration::Failed;
    };
    // 없을 때만 만든다 — 다른 프로세스가 먼저 옮기고 그 뒤 저장까지 했을 수 있으니 덮어쓰지 않는다.
    match crate::atomic_io::atomic_create_new(json_path, json) {
        Ok(true) => {
            crate::unim_log!("ENGINE", "{what}: 옛 YAML 을 JSON 으로 옮김 (옛 파일은 남겨 둠)");
            Migration::Migrated
        }
        Ok(false) => Migration::NotNeeded,
        Err(e) => {
            crate::unim_log!("ENGINE", "{what}: JSON 쓰기 실패 ({:?}) — 이번 실행은 옛 YAML 값으로 동작", e.kind());
            Migration::Unwritable(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Sample {
        words: Vec<String>,
        enabled: bool,
        mode: Mode,
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    enum Mode {
        #[default]
        Syllable,
        Word,
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "unim-legacy-yaml-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn migrates_yaml_once_and_keeps_old_file() {
        let d = temp_dir("once");
        let json = d.join("sample.json");
        let yaml = d.join("sample.yaml");
        let old = "words:\n- 가나\n- abc\nenabled: true\nmode: Word\n";
        fs::write(&yaml, old).unwrap();

        assert!(matches!(migrate::<Sample>(&json, "sample"), Migration::Migrated));
        let back: Sample = serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(
            back,
            Sample { words: vec!["가나".into(), "abc".into()], enabled: true, mode: Mode::Word }
        );
        // 옛 파일은 그대로다.
        assert_eq!(fs::read_to_string(&yaml).unwrap(), old);
        // JSON 이 생긴 뒤에는 다시 옮기지 않는다(YAML 을 고쳐도 JSON 이 이긴다).
        fs::write(&yaml, "enabled: false\n").unwrap();
        assert!(matches!(migrate::<Sample>(&json, "sample"), Migration::NotNeeded));
        let again: Sample = serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
        assert!(again.enabled);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_to_do_without_yaml_or_with_empty_yaml() {
        let d = temp_dir("none");
        let json = d.join("sample.json");
        assert!(matches!(migrate::<Sample>(&json, "sample"), Migration::NotNeeded));
        fs::write(d.join("sample.yaml"), "  \n").unwrap();
        assert!(matches!(migrate::<Sample>(&json, "sample"), Migration::NotNeeded));
        assert!(!json.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_yaml_is_left_alone() {
        let d = temp_dir("broken");
        let json = d.join("sample.json");
        let yaml = d.join("sample.yaml");
        fs::write(&yaml, "words: [unclosed\n").unwrap();
        assert!(matches!(migrate::<Sample>(&json, "sample"), Migration::Failed));
        assert!(!json.exists());
        assert_eq!(fs::read_to_string(&yaml).unwrap(), "words: [unclosed\n");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_json_targets_are_migrated() {
        let d = temp_dir("ext");
        let target = d.join("sample.yaml");
        fs::write(&target, "enabled: true\n").unwrap();
        assert!(matches!(migrate::<Sample>(&target, "sample"), Migration::NotNeeded));
        let _ = fs::remove_dir_all(&d);
    }
}
