//! 자판 파일(JSON) 가져오기 검사 — 키맵 스튜디오와 설정 앱이 함께 쓴다.
//!
//! 엔진이 받아들일 파일인지와 이름이 겹치는지를 보고, 문구는 부르는 앱이 정한다.

use std::path::{Path, PathBuf};

use unim::keystroke::profile::{parse_profile_str, LayoutProfile, ProfileRegistry};

use crate::name_validator::{validate_new_name, NameConflict};
use crate::serializable::{layout_user_dir, save_profile_json, validate_profile, SaveError};

/// 자판 파일 크기 상한. 규칙이 많은 자판도 수십 KB 라, 엉뚱한 큰 파일을 고른 경우를 거른다.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// 가져올 수 있는 자판.
#[derive(Debug)]
pub struct ImportedLayout {
    pub profile: LayoutProfile,
    /// 자판 폴더에 같은 이름의 파일이 이미 있다(저장하면 덮어쓴다).
    pub replaces_existing: bool,
}

/// 가져올 수 없는 까닭.
#[derive(Debug)]
pub enum ImportError {
    Read(std::io::Error),
    TooBig,
    /// 엔진이 거부하는 내용. 사람이 읽을 까닭.
    Invalid(String),
    /// 쓸 수 없는 이름. `NameConflict::UserExists` 는 오지 않는다.
    Name(NameConflict),
}

/// 파일을 읽어 엔진과 같은 규칙으로 검사한다.
///
/// # Errors
///
/// 읽지 못했거나 자판으로 쓸 수 없으면 [`ImportError`] 를 돌려준다.
pub fn read_layout_file(path: &Path, registry: &ProfileRegistry) -> Result<ImportedLayout, ImportError> {
    if std::fs::metadata(path).map_err(ImportError::Read)?.len() > MAX_BYTES {
        return Err(ImportError::TooBig);
    }
    let text = std::fs::read_to_string(path).map_err(ImportError::Read)?;
    // Windows 메모장이 붙이는 BOM 은 JSON 이 아니다.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let profile = parse_profile_str(text).map_err(|e| ImportError::Invalid(e.to_string()))?;
    let replaces_existing = match validate_new_name(&profile.name, registry, None) {
        NameConflict::None => false,
        NameConflict::UserExists => true,
        c => return Err(ImportError::Name(c)),
    };
    validate_profile(&profile, registry).map_err(ImportError::Invalid)?;
    Ok(ImportedLayout { profile, replaces_existing })
}

/// 같은 이름의 자판을 `profile` 로 바꾼다. 이전 파일은 `.bak` 을 붙인 이름으로 남긴다.
///
/// 사람이 폴더에 직접 넣은 파일은 파일 이름과 자판 이름이 다를 수 있어 내용으로도 찾는다.
///
/// # Errors
///
/// 이전 파일을 남기지 못하면 저장하지 않고 [`SaveError`] 를 돌려준다.
pub fn replace_layout(profile: &LayoutProfile) -> Result<(), SaveError> {
    let dir = layout_user_dir().ok_or(SaveError::NoConfigDir)?;
    let target = dir.join(format!("{}.json", profile.name));
    if target.exists() {
        std::fs::copy(&target, free_backup_path(&target)).map_err(SaveError::Io)?;
    }
    save_profile_json(profile)?;
    // 이름이 같은 다른 파일이 남으면 어느 쪽이 쓰일지 알 수 없다.
    for other in same_name_files(&dir, &profile.name, &target) {
        std::fs::rename(&other, free_backup_path(&other)).map_err(SaveError::Io)?;
    }
    Ok(())
}

/// `dir` 에서 자판 이름이 `name` 인 파일들(`except` 는 뺀다).
fn same_name_files(dir: &Path, name: &str, except: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != except && p.extension().is_some_and(|e| e == "json"))
        .filter(|p| {
            std::fs::read_to_string(p)
                .ok()
                .and_then(|t| parse_profile_str(&t).ok())
                .is_some_and(|q| q.name == name)
        })
        .collect()
}

/// 아직 없는 백업 이름: `x.json.bak`, 있으면 `x.json.bak2`, `x.json.bak3` …
fn free_backup_path(path: &Path) -> PathBuf {
    let with = |suffix: &str| {
        let mut s = path.as_os_str().to_owned();
        s.push(suffix);
        PathBuf::from(s)
    };
    let first = with(".bak");
    if !first.exists() {
        return first;
    }
    (2..10_000).map(|n| with(&format!(".bak{n}"))).find(|p| !p.exists()).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_files_are_checked_before_saving() {
        let dir = std::env::temp_dir().join(format!("unim-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.txt");
        let mut reg = ProfileRegistry::with_user_dir(dir.clone());
        let builtin = unim::keystroke::get_keymap_json("ko_3bul390");
        let mut read = |name: &str, from: &str, to: &str| {
            let named = builtin.replacen("\"name\": \"3bul390\"", &format!("\"name\": \"{name}\""), 1);
            std::fs::write(&src, format!("\u{feff}{}", named.replacen(from, to, 1))).unwrap();
            reg.scan();
            read_layout_file(&src, &reg)
        };
        assert!(!read("mine", "", "").unwrap().replaces_existing);
        std::fs::write(dir.join("mine.json"), "{").unwrap();
        assert!(read("mine", "", "").unwrap().replaces_existing, "못 읽는 파일도 덮어쓰기로 본다");
        assert!(matches!(read("ko_3bul390", "", ""), Err(ImportError::Name(NameConflict::BuiltinExists))));
        assert!(matches!(read("내 자판", "", ""), Err(ImportError::Name(NameConflict::InvalidChars))));
        assert!(matches!(read("other", "\"schema_version\": ", "\"schema_version\": 9"), Err(ImportError::Invalid(_))));
        assert!(matches!(read_layout_file(&dir.join("none"), &reg), Err(ImportError::Read(_))));

        // 파일 이름이 달라도 자판 이름으로 찾고, 백업은 이전 백업을 덮지 않는다.
        let foo = dir.join("foo.json");
        std::fs::write(&foo, builtin.replacen("\"3bul390\"", "\"mine\"", 1)).unwrap();
        assert_eq!(same_name_files(&dir, "mine", &dir.join("mine.json")), std::slice::from_ref(&foo));
        assert_eq!(free_backup_path(&foo), dir.join("foo.json.bak"));
        std::fs::write(dir.join("foo.json.bak"), "").unwrap();
        assert_eq!(free_backup_path(&foo), dir.join("foo.json.bak2"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
