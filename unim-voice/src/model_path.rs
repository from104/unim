//! 모델 파일 찾기 — 인자 → `~/.local/share/unim/models/` → `/usr/share/unim/models/`.
//! Windows: 인자 → `%LOCALAPPDATA%\unim\models\` → exe 옆 `models\`.
//! 모델은 패키지에 넣지 않는다(886MB). 없으면 안내만 한다(다운로드 동의창은 3~4단계).

use std::path::{Path, PathBuf};

/// 기본 모델 파일 이름(평가 2026-11-08 결정).
pub const DEFAULT_MODEL: &str = "whisper-large-v3-turbo-Q8_0.gguf";

/// 탐색 후보 디렉터리 (우선순위 순).
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // Windows 는 로밍(%APPDATA%)이 아닌 로컬(%LOCALAPPDATA%) — 886MB 모델이 로밍에 실리지 않게.
    #[cfg(windows)]
    let data = dirs::data_local_dir();
    #[cfg(not(windows))]
    let data = dirs::data_dir();
    if let Some(d) = data {
        dirs.push(d.join("unim").join("models"));
    }
    #[cfg(not(windows))]
    dirs.push(PathBuf::from("/usr/share/unim/models"));
    // Windows: 압축을 푼 폴더(exe 옆) 의 models\
    #[cfg(windows)]
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("models"))) {
        dirs.push(d);
    }
    dirs
}

/// 모델 경로를 정한다. `explicit` 이 있으면 그 파일만 본다.
pub fn resolve(explicit: Option<&Path>) -> Result<PathBuf, String> {
    resolve_in(explicit, &search_dirs())
}

fn resolve_in(explicit: Option<&Path>, dirs: &[PathBuf]) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        return if p.is_file() {
            Ok(p.to_path_buf())
        } else {
            Err(format!("모델 파일이 없다: {}", p.display()))
        };
    }
    dirs.iter()
        .map(|d| d.join(DEFAULT_MODEL))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            let tried: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            format!(
                "음성 모델 {DEFAULT_MODEL} 을 찾지 못했다 (찾아본 곳: {}). \
                 Hugging Face handy-computer/whisper-large-v3-turbo-gguf 에서 받아 \
                 첫 번째 경로에 두거나 --model 로 지정한다.",
                tried.join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_then_search_order() {
        let root = std::env::temp_dir().join(format!("unim-voice-model-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let dirs = vec![a.clone(), b.clone()];

        assert!(resolve_in(None, &dirs).is_err());
        std::fs::write(b.join(DEFAULT_MODEL), b"x").unwrap();
        assert_eq!(resolve_in(None, &dirs).unwrap(), b.join(DEFAULT_MODEL));
        std::fs::write(a.join(DEFAULT_MODEL), b"x").unwrap();
        assert_eq!(resolve_in(None, &dirs).unwrap(), a.join(DEFAULT_MODEL));

        let custom = root.join("custom.gguf");
        assert!(resolve_in(Some(&custom), &dirs).is_err());
        std::fs::write(&custom, b"x").unwrap();
        assert_eq!(resolve_in(Some(&custom), &dirs).unwrap(), custom);
        let _ = std::fs::remove_dir_all(&root);
    }
}
