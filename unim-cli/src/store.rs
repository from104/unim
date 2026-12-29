//! 사용자 파일을 읽고 고치는 한 가지 길.
//!
//! 고칠 때는 잠금을 잡은 **뒤에** 파일을 읽는다. 그래서 여러 `unim-cli` 를 동시에 돌려도 서로의 변경을
//! 덮어쓰지 않는다. 읽을 수 없는 파일(깨짐·더 새 버전)은 절대 덮어쓰지 않는다.

use crate::output::CliError;
use rust_i18n::t;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use unim::config::{Config, ConfigError};
use unim::hanja::user_dict::{HanjaUserDict, LoadError};
use unim::snippet::SnippetStore;
use unim::typefix_blacklist::Blacklist;
use unim::typefix_userdict::UserDictionary;

/// 다른 프로세스가 저장을 끝내기를 기다리는 시간.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// 파일 하나에 담기는 데이터.
pub trait Store: Sized {
    fn default_path() -> Option<PathBuf>;
    /// 파일이 없으면 빈(기본) 값.
    fn load(path: &Path) -> Result<Self, CliError>;
    fn save(&mut self, path: &Path) -> io::Result<()>;
}

/// 고친 뒤 저장할지.
pub enum Change<T> {
    Save(T),
    Keep(T),
}

pub fn path<S: Store>() -> Result<PathBuf, CliError> {
    S::default_path().ok_or_else(|| CliError::new("no_config_dir", t!("error_path_not_found")))
}

pub fn read<S: Store>() -> Result<S, CliError> {
    S::load(&path::<S>()?)
}

/// 잠금을 잡고 최신 파일을 읽어 `f` 로 고친 뒤 저장한다. `f` 가 오류를 돌려주면 저장하지 않는다.
pub fn update<S: Store, T>(f: impl FnOnce(&mut S) -> Result<Change<T>, CliError>) -> Result<T, CliError> {
    update_at(&path::<S>()?, f)
}

pub fn update_at<S: Store, T>(
    path: &Path,
    f: impl FnOnce(&mut S) -> Result<Change<T>, CliError>,
) -> Result<T, CliError> {
    locked(path, || {
        let mut store = S::load(path)?;
        match f(&mut store)? {
            Change::Keep(v) => Ok(v),
            Change::Save(v) => {
                save(&mut store, path).map_err(|e| save_error(&e, path))?;
                Ok(v)
            }
        }
    })
}

/// Windows 에서는 입력기나 백신이 파일을 잠깐 열고 있으면 바꿔치기가 거절되므로 몇 번 더 해 본다.
fn save<S: Store>(store: &mut S, path: &Path) -> io::Result<()> {
    let retries = if cfg!(windows) { 4 } else { 0 };
    for _ in 0..retries {
        if store.save(path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    store.save(path)
}

/// 다른 `unim-cli` 와 겹치지 않게 `f` 를 실행한다.
pub fn locked<T>(path: &Path, f: impl FnOnce() -> Result<T, CliError>) -> Result<T, CliError> {
    let _lock = unim::atomic_io::lock_for_update(path, LOCK_WAIT).map_err(|e| {
        if e.kind() == io::ErrorKind::WouldBlock {
            CliError::new("busy", t!("error_busy", path = path.display()))
        } else {
            save_error(&e, path)
        }
    })?;
    f()
}

pub fn save_error(e: &io::Error, path: &Path) -> CliError {
    if unim::atomic_io::is_unreadable_err(e) {
        return unreadable(path);
    }
    CliError::new("save_failed", t!("error_save_failed", error = e, path = path.display()))
}

/// 코어가 "읽을 수 없음" 하나로 알려 주는 파일을 까닭별로 나눈다. 깨진 것이 아니면 `clear` 도 치우지 않는다.
fn unreadable(path: &Path) -> CliError {
    match std::fs::read(path) {
        Err(e) => return CliError::new("io_error", format!("{}: {e}", path.display())),
        Ok(bytes) => {
            let version = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|v| v["version"].as_u64());
            if version.is_some_and(|v| v > 1) {
                return CliError::new("newer_version", t!("error_unreadable", path = path.display()));
            }
        }
    }
    CliError::new("unreadable_file", t!("error_unreadable", path = path.display()))
}

impl Store for Config {
    fn default_path() -> Option<PathBuf> {
        Config::default_config_path()
    }

    fn load(path: &Path) -> Result<Self, CliError> {
        match Config::load_from_path(path) {
            Ok(c) => Ok(c),
            Err(ConfigError::NotFound(_)) => Ok(Config::default()),
            Err(ConfigError::ParseError(m)) => Err(CliError::new(
                "unreadable_file",
                t!("config_broken", path = path.display(), error = m),
            )
            .hint(t!("config_broken_hint"))),
            Err(ConfigError::IoError(m) | ConfigError::SerializeError(m)) => {
                Err(CliError::new("io_error", format!("{}: {m}", path.display())))
            }
        }
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        self.engine.auto_typefix.clamp_ranges();
        self.engine.notify.clamp_ranges();
        self.save_to_path(path).map_err(|e| io::Error::other(e.to_string()))
    }
}

impl Store for UserDictionary {
    fn default_path() -> Option<PathBuf> {
        UserDictionary::default_path()
    }

    fn load(path: &Path) -> Result<Self, CliError> {
        let s = Self::load_from_path(path);
        if s.is_unreadable() { Err(unreadable(path)) } else { Ok(s) }
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        self.save_to_path(path)
    }
}

impl Store for Blacklist {
    fn default_path() -> Option<PathBuf> {
        Blacklist::default_path()
    }

    fn load(path: &Path) -> Result<Self, CliError> {
        let s = Self::load_from_path(path);
        if s.is_unreadable() { Err(unreadable(path)) } else { Ok(s) }
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        self.save_to_path(path)
    }
}

impl Store for SnippetStore {
    fn default_path() -> Option<PathBuf> {
        SnippetStore::default_path()
    }

    fn load(path: &Path) -> Result<Self, CliError> {
        let s = Self::load_from_path(path);
        if s.is_unreadable() { Err(unreadable(path)) } else { Ok(s) }
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        self.save_to_path(path)
    }
}

impl Store for HanjaUserDict {
    fn default_path() -> Option<PathBuf> {
        HanjaUserDict::default_path()
    }

    fn load(path: &Path) -> Result<Self, CliError> {
        HanjaUserDict::load(path).map_err(|e| {
            let place = match e {
                LoadError::NewerVersion(v) => {
                    return CliError::new("newer_version", t!("hanja_dict_newer_version", version = v));
                }
                LoadError::Parse { line: Some(l), column: Some(c), .. } => t!("hanja_dict_loc", line = l, col = c).to_string(),
                LoadError::Parse { .. } => t!("hanja_dict_loc_unknown").to_string(),
                LoadError::Io(e) => return CliError::new("io_error", format!("{}: {e}", path.display())),
            };
            CliError::new("unreadable_file", t!("hanja_dict_corrupt", place = place, path = path.display()))
        })
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        HanjaUserDict::save(self, path)
    }
}
