//! 설정 모듈
//!
//! UNIM 입력기의 설정을 관리합니다.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
// 음성 설정 값의 형은 unim-asr 에 있다(다른 앱도 같은 id·카탈로그를 쓴다).
pub use unim_asr::{Punctuation, VoiceBackend, VoiceEngine, VoiceLanguage, VoiceModel, VoiceModelOptions};

mod mode;
mod layout;
mod auto_typefix;
mod notify;
mod snippet;
mod voice;
mod auto_english;
mod korean;
mod english;
#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests;

pub use mode::{CommitUnit, ContentPurpose, HanjaOutputFormat, InputCategory, ModeSharingMode, UnpackLoneDouble};
pub use layout::{ENGLISH_LAYOUT_BUILTINS, ENGLISH_LAYOUT_COLEMAK, ENGLISH_LAYOUT_COLEMAK_DH, ENGLISH_LAYOUT_DVORAK, ENGLISH_LAYOUT_QWERTY, ENGLISH_LAYOUT_WORKMAN, EnglishLayout, KOREAN_LAYOUT_BUILTINS, KOREAN_LAYOUT_DUBEOLSIK, KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT, KOREAN_LAYOUT_SEBEOLSIK_390, KOREAN_LAYOUT_SEBEOLSIK_391, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT, KoreanLayout, english_layout_display_name, english_layout_home_row_labels, english_layout_keymap_name, english_layout_top_row_labels, is_sebeolsik_layout, korean_layout_display_name, normalize_english_layout_name, normalize_korean_layout_name};
pub use auto_typefix::{AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN, AUTO_TYPEFIX_KOR_THRESHOLD_MAX, AUTO_TYPEFIX_KOR_THRESHOLD_MIN, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX, AUTO_TYPEFIX_TIME_WINDOW_MIN, AtfSuppress, AtfUserDict, AutoTypeFixConfig};
pub use notify::{NOTIFY_DURATION_MAX, NOTIFY_DURATION_MIN, NOTIFY_EVENT_NAMES, NotifyConfig, NotifyCorner, NotifyLanguage};
pub use snippet::SnippetConfig;
pub use voice::{VoiceConfig, VoiceKeyInterrupt};
pub use auto_english::AutoEnglishConfig;
pub use korean::{KoreanConfig, VowelPullConfig};
pub use english::EnglishConfig;

/// 앱별 기본 모드 규칙
///
/// 특정 앱이 포커스를 받을 때 자동으로 설정할 입력 모드입니다.
/// 예: 터미널은 항상 영문, 한글 에디터는 항상 한글
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppRule {
    /// 앱 패턴 (`window_id` 또는 `client_name`에 대한 부분 문자열 매칭)
    pub app_pattern: String,
    /// 해당 앱의 기본 입력 카테고리
    pub default_category: InputCategory,
}

/// 엔진 설정
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    /// 기본 입력 카테고리
    pub default_category: InputCategory,
    /// 입력 모드 공유 방식
    pub mode_sharing: ModeSharingMode,
    /// 한국어 설정
    pub korean: KoreanConfig,
    /// 영어 설정
    pub english: EnglishConfig,
    /// 한/영 전환 키 목록 (`KeyCode` 이름)
    pub toggle_keys: Vec<String>,
    /// 한자/특수문자 키 목록 (`KeyCode` 이름)
    pub hanja_keys: Vec<String>,
    /// 앱별 기본 모드 규칙
    pub app_rules: Vec<AppRule>,
    /// 자동 오타 교정 (`AutoTypeFix`) 설정
    pub auto_typefix: AutoTypeFixConfig,
    /// 특정 키 입력 시 자동으로 영문 모드로 전환하는 설정
    pub auto_english: AutoEnglishConfig,
    /// 상황 알림(토스트) 설정 (`NOTIFY_SPEC`)
    pub notify: NotifyConfig,
    /// 음성 입력 설정 (단축키)
    pub voice: VoiceConfig,
    /// 상용구 설정
    #[serde(default)]
    pub snippet: SnippetConfig,
    /// 한/영 전환 시 짧은 비프음으로 현재 모드를 알린다 (접근성, 기본 false).
    ///
    /// 시각장애 사용자가 화면 없이도 토글 후 현재 모드(한글/영문)를 소리 높낮이와
    /// 횟수로 확인할 수 있게 한다. 한글 모드는 높은 음(880Hz) 2번, 영문 모드는 낮은 음
    /// (440Hz) 1번이다. `AutoTypeFix` 토글도 같은 규칙(켜짐 2번·꺼짐 1번)이다. Windows·Linux 모두 지원 — Windows 는 TSF `lang_bar`, Linux 는
    /// unim-daemon 이 paplay/pw-cat/aplay 로 합성 WAV 를 재생한다. 기본 false 로 현행
    /// 무음 동작을 바이트동일 보존한다.
    /// (능동 스크린리더 통지 `NotifyWinEvent` 는 본 옵션과 무관하게 항상 발생.)
    #[serde(default)]
    pub toggle_announce_beep: bool,

    /// 조합키 자동반복 억제 — 조합/토글 키를 홀드했을 때 OS 자동반복 이벤트를
    /// 무시한다 (접근성, 지체장애, 기본 false).
    ///
    /// 켜지면 키를 누르고 있을 때 반복 발생하는 자모 연타·한/영 토글 진동을 막아
    /// 한 번의 눌림만 처리한다. Windows TSF 는 OnKeyDown/OnTestKeyDown 의 lParam
    /// bit30(이전 키 상태=반복)으로 반복을 식별한다. 편집키(백스페이스/방향)와
    /// 영문 직접입력의 자동반복은 영향받지 않고 그대로 유지된다.
    /// 기본 false 로 현행 동작을 바이트동일 보존한다.
    #[serde(default)]
    pub ignore_key_repeat: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            default_category: InputCategory::default(),
            mode_sharing: ModeSharingMode::default(),
            korean: KoreanConfig::default(),
            english: EnglishConfig::default(),
            toggle_keys: vec!["Korean".to_string(), "RightAlt".to_string()],
            hanja_keys: vec!["Hanja".to_string(), "F9".to_string()],
            app_rules: Vec::new(),
            auto_typefix: AutoTypeFixConfig::default(),
            auto_english: AutoEnglishConfig::default(),
            notify: NotifyConfig::default(),
            voice: VoiceConfig::default(),
            snippet: SnippetConfig::default(),
            toggle_announce_beep: false,
            ignore_key_repeat: false,
        }
    }
}

/// UNIM 전체 설정
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 엔진 설정
    pub engine: EngineConfig,
    /// 마지막 로드 시점의 파일 수정 시간 (직렬화 제외)
    #[serde(skip)]
    pub last_modified: Option<SystemTime>,
    /// 마지막으로 파일 시스템을 확인한 시간 (Throttling용)
    #[serde(skip)]
    pub last_checked: Option<SystemTime>,
}

impl Config {
    /// 새로운 기본 설정을 생성합니다.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 기본 설정 파일 경로를 반환합니다.
    ///
    /// - Linux: `~/.config/unim/config.json`
    /// - macOS: `~/Library/Application Support/unim/config.json`
    /// - Windows: `%APPDATA%\unim\config.json`
    #[must_use]
    pub fn default_config_path() -> Option<PathBuf> {
        crate::paths::config_dir().map(|p| p.join("unim").join("config.json"))
    }

    /// 기본 경로에서 설정을 로드합니다.
    ///
    /// 설정 파일이 없거나 파싱 실패 시:
    /// - 기본 설정을 생성하고 파일로 저장을 시도합니다.
    /// - 저장 실패 시 (퍼미션 등) 로그로 해결 방법을 안내합니다.
    ///
    /// 손상 복구가 일어났는지 여부까지 알아야 하는 호출자(마이그레이션 등)는
    /// [`Self::load_from_default_path_with_status`]를 대신 쓸 것 — 이 함수의
    /// 시그니처는 기존 호출자를 위해 그대로 유지한다.
    #[must_use]
    pub fn load_from_default_path() -> Self {
        Self::load_from_default_path_with_status().0
    }

    /// [`Self::load_from_default_path`]와 동일하게 로드하되, 손상 복구가
    /// 발생했는지 상태로 함께 반환합니다.
    ///
    /// GAP-config-06/M-11: v2 마이그레이션 등이 `Config::load_from_default_path()`의
    /// 결과만 보고 "정상 마이그레이션"으로 로그를 남기면, config.json이 손상돼
    /// 기본값으로 초기화됐다는 사실 자체가 영구히 사라진다. 기존 함수의 시그니처를
    /// 바꾸지 않기 위해(다른 배치가 동시에 수정하는 호출부 파손 방지) 새 함수를
    /// 추가하는 방식으로 노출한다.
    #[must_use]
    pub fn load_from_default_path_with_status() -> (Self, ConfigLoadStatus) {
        let Some(path) = Self::default_config_path() else {
            eprintln!("[UNIM] 설정 디렉터리 경로를 찾을 수 없습니다.");
            return (Self::default(), ConfigLoadStatus::Fresh);
        };

        match Self::load_from_path(&path) {
            Ok(config) => (config, ConfigLoadStatus::Fresh),
            Err(e) => {
                let status = Self::classify_load_error(&e);
                // 오류 원인에 따라 복구 시도
                let config = Self::handle_load_error(&path, &e);
                (config, status)
            }
        }
    }

    /// 로드 오류가 "손상 복구"인지 "정상적인 최초 실행"인지 분류합니다.
    ///
    /// 파일 부재(최초 실행)나 퍼미션 문제는 손상이 아니다 — 실제로 있던 설정이
    /// 깨져 기본값으로 대체된 경우에만 `Recovered`로 분류한다.
    fn classify_load_error(error: &ConfigError) -> ConfigLoadStatus {
        match error {
            ConfigError::ParseError(msg) => ConfigLoadStatus::Recovered {
                reason: msg.clone(),
            },
            ConfigError::IoError(msg)
                if !msg.contains("No such file")
                    && !msg.contains("찾을 수 없")
                    && !Self::is_permission_error(msg) =>
            {
                ConfigLoadStatus::Recovered {
                    reason: msg.clone(),
                }
            }
            _ => ConfigLoadStatus::Fresh,
        }
    }

    /// 설정 로드 오류를 처리하고 복구를 시도합니다.
    fn handle_load_error(path: &Path, error: &ConfigError) -> Self {
        let mut default_config = Self::default();

        match error {
            ConfigError::IoError(msg) => {
                if msg.contains("No such file") || msg.contains("찾을 수 없") {
                    // 파일이 없음 - 새로 생성
                    eprintln!(
                        "[UNIM] 설정 파일이 없습니다. 기본 설정을 생성합니다: {}",
                        path.display(),
                    );
                } else if Self::is_permission_error(msg) {
                    // 퍼미션 문제 (Linux "Permission denied" / Windows "Access is denied" /
                    // "os error 5"). default 를 디스크에 덮어쓰려는 시도(아래)를 건너뛰어
                    // AppContainer(스티커 메모 등)에서 무의미한 쓰기 실패 로그를 막는다.
                    Self::log_permission_error(path);
                    return default_config;
                } else {
                    eprintln!(
                        "[UNIM] 설정 파일 읽기 오류: {msg}. 기본 설정을 사용합니다."
                    );
                }
            }
            ConfigError::ParseError(msg) => {
                // 파싱 오류 - 기본 설정으로 덮어쓰기 전에 손상 파일을 백업해
                // 자판·토글키·앱별 규칙 등 사용자 커스터마이징이 영구 소실되지
                // 않게 한다(GAP-config-durability-and-write-races-01).
                eprintln!(
                    "[UNIM] 설정 파일 형식 오류: {msg}. 기본 설정으로 복구합니다."
                );
                Self::backup_corrupt_config(path);
            }
            ConfigError::SerializeError(_) => {
                eprintln!(
                    "[UNIM] 설정 로드 오류: {error:?}. 기본 설정을 사용합니다."
                );
            }
        }

        // 기본 설정 저장 시도
        match default_config.save_to_path(path) {
            Ok(()) => {
                eprintln!("[UNIM] 기본 설정 파일을 생성했습니다: {}", path.display());
                // 저장 후 mtime 갱신
                default_config.last_modified = Self::get_config_mtime(path);
            }
            Err(save_err) => {
                if let ConfigError::IoError(msg) = &save_err {
                    if Self::is_permission_error(msg) {
                        Self::log_permission_error(path);
                    } else {
                        eprintln!("[UNIM] 설정 파일 저장 실패: {msg}");
                    }
                }
            }
        }

        default_config
    }

    /// IO 오류 메시지가 권한 거부인지 판정합니다.
    ///
    /// OS/로캘별 문자열을 모두 커버:
    /// - Linux/macOS: `Permission denied`
    /// - Windows(영문): `Access is denied`
    /// - Windows(raw): `os error 5`
    /// - 한국어 로캘: `권한`
    fn is_permission_error(msg: &str) -> bool {
        msg.contains("Permission denied")
            || msg.contains("Access is denied")
            || msg.contains("os error 5")
            || msg.contains("권한")
    }

    /// 퍼미션 오류 시 해결 방법을 로그로 안내합니다.
    fn log_permission_error(path: &Path) {
        eprintln!("[UNIM] ⚠️ 설정 파일 접근 권한 오류: {}", path.display());
        eprintln!("[UNIM] 다음 명령어로 해결할 수 있습니다:");
        if let Some(parent) = path.parent() {
            eprintln!("[UNIM]   mkdir -p {} && chmod 755 {}", parent.display(), parent.display());
        }
        eprintln!("[UNIM]   touch {} && chmod 644 {}", path.display(), path.display());
        eprintln!("[UNIM] 또는 관리자 권한으로 설정 도구를 실행하세요:");
        eprintln!("[UNIM]   unim-cli config");
    }

    /// 손상 백업을 몇 개까지 남길지. 이 개수를 넘으면 오래된 것부터 정리한다
    /// (검증자 지적 MINOR — 백업 후 기본값 저장이 계속 실패하는 환경에서 기동할
    /// 때마다 `.corrupt-*` 가 무한히 쌓이는 문제).
    const MAX_CORRUPT_BACKUPS: usize = 3;

    /// 파싱에 실패한 설정 파일을 `<path>.corrupt-<unix epoch 나노초>` 로 백업합니다.
    ///
    /// `rename`이 아니라 `copy`를 쓴다 — 원본이 사라져도 다음 로직(기본값 저장)이
    /// 그대로 진행되게 하기 위함. 백업 자체가 실패해도(디스크풀 등) 로그만 남기고
    /// 복구 절차를 막지 않는다 — 백업 실패로 기동을 막으면 새 BLOCKER가 된다.
    ///
    /// 타임스탬프는 초가 아니라 나노초 단위 — 같은 초에 재기동(핸들러가 반복
    /// 실패하는 읽기전용 설정 디렉터리 등)해도 직전 백업을 덮어써 잃지 않는다.
    /// 백업 성공 시 `prune_corrupt_backups`로 오래된 백업을 정리해 무한 누적을 막는다.
    fn backup_corrupt_config(path: &Path) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // `<원래 이름>.corrupt-<시각>` — prune_corrupt_backups 가 같은 접두어로 찾는다.
        let backup_path = {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".corrupt-{ts}"));
            PathBuf::from(name)
        };
        match fs::copy(path, &backup_path) {
            Ok(_) => {
                eprintln!("[UNIM] 손상된 설정 파일을 백업했습니다: {}", backup_path.display());
                Self::prune_corrupt_backups(path);
            }
            Err(e) => {
                eprintln!("[UNIM] 손상된 설정 파일 백업 실패(계속 진행): {e}");
            }
        }
    }

    /// `<path>.corrupt-*` 백업이 `MAX_CORRUPT_BACKUPS` 개를 넘으면 오래된 것부터
    /// (mtime 기준) 지운다. 정리 자체가 실패해도(권한 등) 로그만 남기고 기동을
    /// 막지 않는다 — 이 함수는 어떤 경우에도 에러를 전파하지 않는다.
    fn prune_corrupt_backups(path: &Path) {
        let Some(parent) = path.parent() else {
            return;
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let prefix = format!("{file_name}.corrupt-");

        let Ok(entries) = fs::read_dir(parent) else {
            return;
        };
        let mut backups: Vec<(PathBuf, SystemTime)> = entries
            .filter_map(std::result::Result::ok)
            .filter_map(|e| {
                let name = e.file_name();
                let name = name.to_str()?;
                if !name.starts_with(&prefix) {
                    return None;
                }
                let modified = e.metadata().ok()?.modified().ok()?;
                Some((e.path(), modified))
            })
            .collect();

        if backups.len() <= Self::MAX_CORRUPT_BACKUPS {
            return;
        }

        backups.sort_by_key(|(_, modified)| *modified);
        let excess = backups.len() - Self::MAX_CORRUPT_BACKUPS;
        for (old_path, _) in backups.into_iter().take(excess) {
            if let Err(e) = fs::remove_file(&old_path) {
                eprintln!(
                    "[UNIM] 오래된 손상 백업 정리 실패(계속 진행): {} ({e})",
                    old_path.display(),
                );
            }
        }
    }

    /// 지정된 경로에서 설정을 로드합니다.
    ///
    /// # Arguments
    ///
    /// * `path` - 설정 파일 경로
    ///
    /// # Returns
    ///
    /// 로드된 설정 또는 오류
    ///
    /// # Errors
    ///
    /// 실패하면 `ConfigError` 를 돌려준다.
    pub fn load_from_path(path: &PathBuf) -> Result<Self, ConfigError> {
        // 0.5.x 의 config.yaml 만 있으면 한 번 config.json 으로 옮긴다(옛 파일은 남는다).
        // JSON 을 쓰지 못하면 이번 실행은 옛 YAML 값으로 돈다.
        if let crate::legacy_yaml::Migration::Unwritable(mut config) =
            crate::legacy_yaml::migrate::<Self>(path, "config")
        {
            config.engine.auto_typefix.clamp_ranges();
            config.engine.notify.clamp_ranges();
            config.last_checked = Some(SystemTime::now());
            return Ok(config);
        }
        let metadata = fs::metadata(path).map_err(|e| ConfigError::IoError(e.to_string()))?;
        let mtime = metadata.modified().ok();

        let content = fs::read_to_string(path).map_err(|e| ConfigError::IoError(e.to_string()))?;
        let mut config: Self =
            serde_json::from_str(&content).map_err(|e| ConfigError::ParseError(e.to_string()))?;
        config.engine.auto_typefix.clamp_ranges();
        config.engine.notify.clamp_ranges();
        config.last_modified = mtime;
        config.last_checked = Some(SystemTime::now());
        Ok(config)
    }

    /// 설정을 기본 경로에 저장합니다.
    ///
    /// # Errors
    ///
    /// 실패하면 `ConfigError` 를 돌려준다.
    pub fn save_to_default_path(&self) -> Result<(), ConfigError> {
        let path = Self::default_config_path()
            .ok_or_else(|| ConfigError::IoError("설정 디렉터리를 찾을 수 없습니다.".to_string()))?;
        self.save_to_path(&path)
    }

    /// 설정을 지정된 경로에 저장합니다.
    ///
    /// `crate::atomic_io::atomic_write`로 같은 디렉터리에 프로세스 고유 tmp
    /// 파일을 쓴 뒤 `rename`으로 교체하는 원자적 저장을 사용한다
    /// (`typefix_userdict.rs`/`typefix_blacklist.rs`/`unim-keymap-common`의
    /// 사용자 키맵 저장과 동일한 공유 헬퍼). `fs::write`를 대상 경로에 직접
    /// 쓰면 `O_TRUNC`로 먼저 파일을 비우므로, 저장 도중 전원 단절·OOM-kill
    /// 등이 발생하면 config.json이 빈 파일/잘린 YAML로 남아 다음 기동 시
    /// 전체 설정이 소실된다. tmp 파일명이 고정이면 두 프로세스(데몬 + 설정
    /// GUI 등)가 동시에 저장할 때 서로의 tmp/rename과 경합할 수 있어, tmp
    /// 이름에 PID+나노초를 넣어 프로세스별로 고유하게 만든다
    /// (GAP-config-durability-and-write-races-01). 대상이 심볼릭 링크(dotfile
    /// 매니저 등)면 링크를 따라가 실제 파일 위치에 써서 링크 자체가
    /// 일반 파일로 대체되지 않게 한다.
    ///
    /// # Arguments
    ///
    /// * `path` - 저장할 경로
    ///
    /// # Errors
    ///
    /// 실패하면 `ConfigError` 를 돌려준다.
    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        let content =
            serde_json::to_string_pretty(self).map_err(|e| ConfigError::SerializeError(e.to_string()))?;

        crate::atomic_io::atomic_write(path, content).map_err(|e| ConfigError::IoError(e.to_string()))
    }

    /// 방금 저장한 파일의 mtime 을 `last_modified` 스냅샷에 반영합니다.
    ///
    /// `save_to_path`/`save_to_default_path` 는 `last_modified` 를 갱신하지 않는다.
    /// 그래서 저장 직후 `reload_if_changed()` 를 걸면 **자기 자신이 쓴 저장**이
    /// 외부 변경으로 보여 불필요한 리로드가 돈다(설정을 소유한 쪽에서는 이미
    /// 인메모리로 반영이 끝난 상태다). 저장에 성공한 호출부는 이 함수로 스냅샷을
    /// 맞춰 그 자기 메아리를 없앤다.
    ///
    /// 파일 mtime 을 못 읽으면 아무것도 하지 않는다 — 그 경우 다음 리로드가
    /// 한 번 더 도는 것뿐이라 안전한 쪽으로 실패한다.
    pub fn sync_last_modified(&mut self) {
        if let Some(path) = Self::default_config_path()
            && let Some(mtime) = Self::get_config_mtime(&path) {
                self.last_modified = Some(mtime);
            }
    }

    /// 설정 파일이 변경되어 다시 로드가 필요한지 확인합니다.
    ///
    /// # Returns
    ///
    /// 재로드가 필요하면 true
    #[must_use]
    pub fn needs_reload(&self) -> bool {
        let Some(path) = Self::default_config_path() else {
            return false;
        };

        let Some(current_mtime) = Self::get_config_mtime(&path) else {
            return false;
        };

        match self.last_modified {
            Some(saved_mtime) => current_mtime > saved_mtime,
            None => true, // mtime이 없으면 항상 reload
        }
    }

    /// 설정 파일이 변경되었으면 다시 로드합니다. (2초 throttling 적용)
    ///
    /// 리로드 실패 시 현재 설정을 유지하고 로그를 출력합니다.
    ///
    /// # Returns
    ///
    /// 재로드 성공 시 true
    pub fn reload_if_changed(&mut self) -> bool {
        let now = SystemTime::now();

        // 2초 이내에 이미 확인했다면 건너뜀 (성능 최적화)
        if let Some(last) = self.last_checked
            && let Ok(duration) = now.duration_since(last)
                && duration.as_secs() < 2 {
                    return false;
                }

        self.last_checked = Some(now);
        self.reload_now()
    }

    /// 2초 throttling을 **우회해** 즉시 변경 여부를 확인하고 재로드합니다.
    ///
    /// `reload_if_changed()` 의 알맹이. 파일을 통째로 덮어쓰기 직전처럼
    /// "지금 이 순간의 디스크 상태" 가 필요한 자리에서 쓴다 — 스로틀 창(최대 2초)
    /// 안에 다른 프로세스가 쓴 변경을 못 본 채 저장하면 그 변경이 통째로 사라진다
    /// (lost update). 실제 예: 엔진 워커의 ATF 토글 persist 경로.
    ///
    /// # Returns
    ///
    /// 재로드가 실제로 일어났으면 true
    pub fn reload_now(&mut self) -> bool {
        if !self.needs_reload() {
            return false;
        }

        let Some(path) = Self::default_config_path() else {
            return false;
        };

        match Self::load_from_path(&path) {
            Ok(new_config) => {
                let last_checked = self.last_checked;
                *self = new_config;
                self.last_checked = last_checked;
                true
            }
            Err(e) => {
                // 리로드 실패 시 현재 설정 유지
                eprintln!("[UNIM] 설정 리로드 실패: {e:?}. 현재 설정을 유지합니다.");
                false
            }
        }
    }

    /// 설정 파일 존재 및 유효성을 보장합니다.
    ///
    /// 파일이 없거나 유효하지 않으면 기본 설정으로 생성합니다.
    ///
    /// # Returns
    ///
    /// 설정 파일 경로 (성공 시)
    #[must_use]
    pub fn ensure_config_file() -> Option<PathBuf> {
        let path = Self::default_config_path()?;

        // 파일 유효성 확인
        if Self::load_from_path(&path).is_err() {
            // 기본 설정 저장
            let default_config = Self::default();
            if default_config.save_to_path(&path).is_ok() {
                eprintln!("[UNIM] 설정 파일을 초기화했습니다: {}", path.display());
            }
        }

        Some(path)
    }

    /// 파일의 수정 시간을 가져옵니다.
    fn get_config_mtime(path: &Path) -> Option<SystemTime> {
        fs::metadata(path).ok()?.modified().ok()
    }
}

/// `Config::load_from_default_path_with_status`의 로드 결과 상태.
///
/// 마이그레이션 등 "로드 이후 무조건 재저장"하는 로직이 손상 복구 사실을
/// 삼키지 않도록 노출한다(GAP-config-06/M-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigLoadStatus {
    /// 정상 로드(또는 최초 생성 — 손상이 아님)
    Fresh,
    /// 손상/파싱 실패 등으로 기본값 복구가 발생함
    Recovered {
        /// 복구를 유발한 원본 오류 메시지
        reason: String,
    },
}

/// 설정 관련 오류
#[derive(Clone, Debug)]
pub enum ConfigError {
    /// IO 오류
    IoError(String),
    /// 파싱 오류
    ParseError(String),
    /// 직렬화 오류
    SerializeError(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::IoError(msg) => write!(f, "IO 오류: {msg}"),
            ConfigError::ParseError(msg) => write!(f, "파싱 오류: {msg}"),
            ConfigError::SerializeError(msg) => write!(f, "직렬화 오류: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}
