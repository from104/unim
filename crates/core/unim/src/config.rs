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
use unim_hangul::layout;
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

pub use mode::{CommitUnit, ContentPurpose, HanjaOutputFormat, InputCategory, KeypadArrangement, ModeSharingMode, UnpackLoneDouble};
pub use layout::{ENGLISH_LAYOUT_BUILTINS, ENGLISH_LAYOUT_COLEMAK, ENGLISH_LAYOUT_COLEMAK_DH, ENGLISH_LAYOUT_DVORAK, ENGLISH_LAYOUT_QWERTY, ENGLISH_LAYOUT_WORKMAN, EnglishLayout, KOREAN_LAYOUT_BUILTINS, KOREAN_LAYOUT_3P2, KOREAN_LAYOUT_3P3, KOREAN_LAYOUT_SIN3_P2, KOREAN_LAYOUT_DUBEOLSIK, KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT, KOREAN_LAYOUT_SEBEOLSIK_390, KOREAN_LAYOUT_SEBEOLSIK_391, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT, KoreanLayout, english_layout_display_name, english_layout_home_row_labels, english_layout_keymap_name, english_layout_top_row_labels, is_sebeolsik_layout, korean_layout_display_name, normalize_english_layout_name, normalize_korean_layout_name};
pub use auto_typefix::{AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN, AUTO_TYPEFIX_KOR_THRESHOLD_MAX, AUTO_TYPEFIX_KOR_THRESHOLD_MIN, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX, AUTO_TYPEFIX_TIME_WINDOW_MIN, AtfMethod, AtfSuppress, AtfUserDict, AutoTypeFixConfig};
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
    /// 화면 키보드를 켜고 끄는 단축키(기본 `Ctrl+Shift+F12`, 비우면 쓰지 않는다). 표기는 `voice.toggle_keys` 와 같다.
    /// 파일의 이름이 다른 까닭: 0.5.3 시험판이 옛 기본값(빈 목록, `Ctrl+Shift+O`)을 옛 이름으로 저장해 두었다.
    #[serde(rename = "screen_keyboard_hotkeys")]
    pub screen_keyboard_keys: Vec<String>,
    /// 숫자패드로 글자(한글·영문)를 치는 기능의 켬/끔. 고른 자판(`korean.keypad_layout`)은 꺼도 남는다.
    pub keypad_enabled: bool,
    /// 숫자패드 입력을 켜고 끄는 단축키(기본 `Ctrl+Shift+F11`, 비우면 쓰지 않는다). 파일의 이름은 위와 같은 까닭으로 다르다.
    #[serde(rename = "keypad_hotkeys")]
    pub keypad_keys: Vec<String>,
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
            screen_keyboard_keys: vec!["Ctrl+Shift+F12".to_string()],
            keypad_enabled: true,
            keypad_keys: vec!["Ctrl+Shift+F11".to_string()],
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

impl EngineConfig {
    /// 고른 것이 없을 때 켜면 쓰는 키패드 자판.
    const FIRST_KEYPAD: &str = "ko_pad_cheonjiin";

    /// 지금 쓰는 키패드 자판 이름. 고르지 않았거나 꺼 두었으면 빈 글.
    #[must_use]
    pub fn keypad_layout(&self) -> &str {
        if self.keypad_enabled { &self.korean.keypad_layout } else { "" }
    }

    /// 키패드 자판을 고르고 켠다. 빈 글이면 끄기만 하고, 고른 자판은 다음에 켤 때를 위해 남긴다.
    pub fn set_keypad_layout(&mut self, name: &str) {
        self.keypad_enabled = !name.is_empty();
        if self.keypad_enabled {
            self.korean.keypad_layout = name.to_string();
        }
    }

    /// 숫자패드 배열 팝업(`unim-osk --pad`)이 떠 있어야 하는가.
    #[must_use]
    pub fn keypad_popup_wanted(&self) -> bool {
        self.korean.keypad_popup && !self.keypad_layout().is_empty()
    }

    /// 숫자패드 입력(한글·영문)을 켜거나 끄고 새 값을 돌려준다.
    pub fn toggle_keypad(&mut self) -> bool {
        if self.korean.keypad_layout.is_empty() {
            self.set_keypad_layout(Self::FIRST_KEYPAD);
        } else {
            self.keypad_enabled = !self.keypad_enabled;
        }
        self.keypad_enabled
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
    /// 설정 파일이 있는데 읽지 못해(잠김·권한 등) 기본값으로 대신 도는 중인지 (직렬화 제외).
    ///
    /// 켜져 있으면 [`Self::save_to_path`] 가 저장을 거부한다. 이 값은 사용자의 설정이
    /// 아니므로, 여기에 한 항목만 얹어 저장하면 멀쩡한 파일이 기본값으로 덮인다.
    /// 다시 읽는 데 성공하면 새 `Config` 로 바뀌며 저절로 꺼진다.
    #[serde(skip)]
    pub load_failed: bool,
}

/// `base` 와 `new` 가 다른 곳만 `target` 에 옮긴다.
fn overlay_changes(base: &serde_json::Value, new: &serde_json::Value, target: &mut serde_json::Value) {
    use serde_json::Value::Object;
    if base == new {
        return;
    }
    let (Object(old), Object(now), Object(out)) = (base, new, &mut *target) else {
        *target = new.clone();
        return;
    };
    for (key, value) in now {
        match (old.get(key), out.get_mut(key)) {
            (Some(before), Some(slot)) => overlay_changes(before, value, slot),
            (Some(before), None) if before == value => {}
            _ => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    // 빈 맵은 저장할 때 통째로 빠진다. 비운 맵도 안의 항목만 지워, 그사이 더해진 항목은 남긴다.
    let empty = Object(serde_json::Map::new());
    for (key, before) in old.iter().filter(|(k, _)| !now.contains_key(*k)) {
        if let Some(slot @ Object(_)) = out.get_mut(key)
            && before.is_object()
        {
            overlay_changes(before, &empty, slot);
            if *slot != empty {
                continue;
            }
        }
        out.remove(key);
    }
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
    /// - 파일이 없으면 기본 설정 파일을 만듭니다.
    /// - 내용이 깨졌으면 `.corrupt-*` 로 백업한 뒤 기본 설정으로 되돌립니다.
    /// - 파일이 있는데 읽지 못하면 파일은 그대로 두고, 저장이 막힌 기본값
    ///   ([`Self::load_failed`])을 돌려줍니다.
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

        Self::load_or_recover(&path)
    }

    /// 일시적인 읽기 오류(다른 프로그램이 파일을 잠깐 잡은 경우 등)에 다시 읽는 횟수와 간격.
    const READ_RETRIES: u32 = 2;
    const READ_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(20);

    /// `path` 를 읽고, 실패하면 원인에 맞게 처리합니다.
    fn load_or_recover(path: &Path) -> (Self, ConfigLoadStatus) {
        let mut result = Self::load_from_path(path);
        for _ in 0..Self::READ_RETRIES {
            match &result {
                Err(ConfigError::IoError(msg)) if !Self::is_permission_error(msg) => {
                    std::thread::sleep(Self::READ_RETRY_DELAY);
                    result = Self::load_from_path(path);
                }
                _ => break,
            }
        }
        match result {
            Ok(config) => (config, ConfigLoadStatus::Fresh),
            Err(e) => Self::handle_load_error(path, &e),
        }
    }

    /// 설정 로드 오류를 처리합니다.
    ///
    /// 디스크에 기본값을 쓰는 경우는 둘뿐이다: 파일이 정말 없을 때, 그리고 내용이 깨졌고
    /// **백업에 성공했을 때**. 그 밖의 읽기 오류는 파일이 멀쩡할 수 있으므로 손대지 않고,
    /// [`Self::load_failed`] 를 켠 기본값으로만 돈다.
    fn handle_load_error(path: &Path, error: &ConfigError) -> (Self, ConfigLoadStatus) {
        match error {
            ConfigError::NotFound(_) => {
                eprintln!(
                    "[UNIM] 설정 파일이 없습니다. 기본 설정을 생성합니다: {}",
                    path.display(),
                );
                Self::create_default_file(path)
            }
            ConfigError::ParseError(msg) => {
                // 기본 설정으로 덮어쓰기 전에 손상 파일을 백업해 자판·토글키·앱별 규칙 등
                // 사용자 커스터마이징이 영구 소실되지 않게 한다
                // (GAP-config-durability-and-write-races-01).
                if !Self::backup_corrupt_config(path) {
                    eprintln!("[UNIM] 설정 파일 형식 오류: {msg}. 백업하지 못해 원본을 그대로 둡니다.");
                    return Self::unreadable_fallback(msg);
                }
                eprintln!("[UNIM] 설정 파일 형식 오류: {msg}. 기본 설정으로 복구합니다.");
                let mut config = Self::default();
                match config.save_to_path(path) {
                    Ok(()) => config.last_modified = Self::get_config_mtime(path),
                    Err(e) => eprintln!("[UNIM] 설정 파일 저장 실패: {e}"),
                }
                (config, ConfigLoadStatus::Recovered { reason: msg.clone() })
            }
            ConfigError::IoError(msg) | ConfigError::SerializeError(msg) => {
                if Self::is_permission_error(msg) {
                    Self::log_permission_error(path);
                } else {
                    eprintln!(
                        "[UNIM] 설정 파일 읽기 오류: {msg}. 파일은 그대로 두고 기본 설정으로 동작합니다."
                    );
                }
                Self::unreadable_fallback(msg)
            }
        }
    }

    /// 파일을 건드리지 않고 저장이 막힌 기본값으로 돕니다.
    fn unreadable_fallback(reason: &str) -> (Self, ConfigLoadStatus) {
        let config = Self { load_failed: true, ..Self::default() };
        (config, ConfigLoadStatus::Unreadable { reason: reason.to_string() })
    }

    /// 파일이 없을 때 기본 설정 파일을 만듭니다.
    ///
    /// 그사이 다른 프로세스가 만든 파일은 덮어쓰지 않고 그 내용을 읽는다.
    fn create_default_file(path: &Path) -> (Self, ConfigLoadStatus) {
        let mut config = Self::default();
        let is_symlink = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        let created = if is_symlink {
            // 대상이 없는 링크 — 종전대로 일반 파일로 바꾼다.
            config.save_to_path(path).map(|()| true)
        } else {
            serde_json::to_string_pretty(&config)
                .map_err(|e| ConfigError::SerializeError(e.to_string()))
                .and_then(|json| {
                    crate::atomic_io::atomic_create_new(path, json)
                        .map_err(|e| ConfigError::IoError(e.to_string()))
                })
        };
        match created {
            Ok(true) => {
                eprintln!("[UNIM] 기본 설정 파일을 생성했습니다: {}", path.display());
                config.last_modified = Self::get_config_mtime(path);
            }
            Ok(false) => {
                return match Self::load_from_path(path) {
                    Ok(config) => (config, ConfigLoadStatus::Fresh),
                    Err(e) => Self::unreadable_fallback(&e.to_string()),
                };
            }
            Err(ConfigError::IoError(msg)) if Self::is_permission_error(&msg) => {
                Self::log_permission_error(path);
            }
            Err(e) => eprintln!("[UNIM] 설정 파일 저장 실패: {e}"),
        }
        (config, ConfigLoadStatus::Fresh)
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
    /// 그대로 진행되게 하기 위함. 백업에 실패하면(디스크풀 등) `false` 를 돌려주고,
    /// 호출자는 원본을 덮어쓰지 않은 채 기본값으로 기동한다.
    ///
    /// 타임스탬프는 초가 아니라 나노초 단위 — 같은 초에 재기동(핸들러가 반복
    /// 실패하는 읽기전용 설정 디렉터리 등)해도 직전 백업을 덮어써 잃지 않는다.
    /// 백업 성공 시 `prune_corrupt_backups`로 오래된 백업을 정리해 무한 누적을 막는다.
    fn backup_corrupt_config(path: &Path) -> bool {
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
                true
            }
            Err(e) => {
                eprintln!("[UNIM] 손상된 설정 파일 백업 실패: {e}");
                let _ = fs::remove_file(&backup_path);
                false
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
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        // 0.5.x 의 config.yaml 만 있으면 한 번 config.json 으로 옮긴다(옛 파일은 남는다).
        // JSON 을 쓰지 못하면 이번 실행은 옛 YAML 값으로 돈다.
        match crate::legacy_yaml::migrate::<Self>(path, "config") {
            crate::legacy_yaml::Migration::Unwritable(mut config) => {
                config.engine.auto_typefix.clamp_ranges();
                config.engine.notify.clamp_ranges();
                config.last_checked = Some(SystemTime::now());
                return Ok(config);
            }
            // 여기서 "파일 없음" 으로 보면 기본값 config.json 이 생겨 옛 설정을 영영 옮기지 못한다.
            crate::legacy_yaml::Migration::ReadFailed(msg) => return Err(ConfigError::IoError(msg)),
            _ => {}
        }
        let metadata = fs::metadata(path).map_err(|e| ConfigError::from_read(&e))?;
        let mtime = metadata.modified().ok();

        let content = fs::read_to_string(path).map_err(|e| ConfigError::from_read(&e))?;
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

    /// 기본 설정 파일을 읽고-고치고-쓰는 동안 잡는 프로세스 간 잠금. 돌려받은 값을 놓으면 풀린다.
    ///
    /// 설정 파일은 통째로 쓰므로, 잡지 않고 읽어 고치면 그사이 다른 프로그램이 저장한 값을 옛 값으로 덮는다.
    /// 잠금을 잡은 **뒤에** 파일을 읽어야 한다. 잠글 수 없는 파일시스템이면 `Ok(None)` 이다.
    ///
    /// # Errors
    ///
    /// `wait` 안에 잡지 못하거나 설정 폴더가 없으면 `ConfigError` 를 돌려준다.
    pub fn lock_default_file(wait: std::time::Duration) -> Result<Option<std::fs::File>, ConfigError> {
        let path = Self::default_config_path()
            .ok_or_else(|| ConfigError::IoError("설정 디렉터리를 찾을 수 없습니다.".to_string()))?;
        crate::atomic_io::lock_for_update(&path, wait).map_err(|e| ConfigError::IoError(e.to_string()))
    }

    /// 창을 열 때의 설정 `base` 에서 바뀐 항목만 디스크의 최신 설정에 얹어 저장하고, 저장한 설정을 돌려준다.
    ///
    /// 오래 열어 두는 설정창이 그사이 다른 프로그램이 바꾼 값을 옛 값으로 덮지 않게 한다. 목록은 통째로 한 항목이다.
    ///
    /// # Errors
    ///
    /// `wait` 안에 잠그지 못하거나, 지금 파일을 읽거나 쓰지 못하면 `ConfigError` 를 돌려준다.
    pub fn save_changes_since(&self, base: &Self, wait: std::time::Duration) -> Result<Self, ConfigError> {
        let _lock = Self::lock_default_file(wait)?;
        let disk = Self::load_from_default_path();
        // 한쪽이라도 기본값으로 대신한 것이면 섞지 않는다. 저장이 거부된다.
        for read in [self, &disk] {
            if read.load_failed {
                read.save_to_default_path()?;
            }
        }
        let merged = self.merged_onto(base, &disk)?;
        merged.save_to_default_path()?;
        Ok(merged)
    }

    /// `base` 에서 `self` 로 바뀐 항목만 `disk` 에 얹은 설정.
    fn merged_onto(&self, base: &Self, disk: &Self) -> Result<Self, ConfigError> {
        let json = |c: &Self| serde_json::to_value(c).map_err(|e| ConfigError::SerializeError(e.to_string()));
        let mut merged = json(disk)?;
        overlay_changes(&json(base)?, &json(self)?, &mut merged);
        serde_json::from_value(merged).map_err(|e| ConfigError::ParseError(e.to_string()))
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
        if self.load_failed {
            return Err(ConfigError::IoError(format!(
                "설정 파일을 읽지 못해 저장하지 않았습니다(기존 설정 보호). 잠시 뒤 창을 닫고 다시 열어 주세요: {}",
                path.display()
            )));
        }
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
        // 읽지 못해 기본값으로 도는 중이면 mtime 과 무관하게 다시 읽어 본다.
        if self.load_failed {
            return true;
        }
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

    /// 수정 시각을 비교하지 않고 다시 읽는다. 누가 방금 저장했다고 알려 왔을 때 쓴다.
    ///
    /// 앞선 저장과 같은 시각 눈금 안에 쓰였으면 [`Self::needs_reload`] 가 변경을 보지 못한다.
    pub fn reload_forced(&mut self) -> bool {
        self.last_modified = None;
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
            Err(ConfigError::NotFound(_)) if self.load_failed => {
                // 읽지 못하던 파일이 아예 사라졌다 — 최초 실행과 같으므로 저장 금지를 푼다.
                let last_checked = self.last_checked;
                *self = Self::create_default_file(&path).0;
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
    /// 파일이 없거나 내용이 깨졌으면 기본 설정으로 생성합니다(깨진 파일은 백업).
    /// 있는데 읽지 못한 파일은 건드리지 않습니다.
    ///
    /// # Returns
    ///
    /// 설정 파일 경로 (성공 시)
    #[must_use]
    pub fn ensure_config_file() -> Option<PathBuf> {
        let path = Self::default_config_path()?;

        let _ = Self::load_or_recover(&path);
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
    /// 파일이 있는데 읽지 못해 저장이 막힌 기본값으로 동작 중. 파일은 그대로다.
    Unreadable {
        /// 원본 오류 메시지
        reason: String,
    },
}

/// 설정 관련 오류
#[derive(Clone, Debug)]
pub enum ConfigError {
    /// 설정 파일이 없음 (최초 실행)
    NotFound(String),
    /// IO 오류
    IoError(String),
    /// 파싱 오류
    ParseError(String),
    /// 직렬화 오류
    SerializeError(String),
}

impl ConfigError {
    /// 읽기 오류를 종류로 나눈다. 문구는 OS·언어마다 달라 `ErrorKind` 로만 판정한다.
    fn from_read(e: &std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound(e.to_string()),
            // UTF-8 이 아닌 내용(메모장 ANSI 저장 등)은 읽기 실패가 아니라 내용 손상이다.
            std::io::ErrorKind::InvalidData => Self::ParseError(e.to_string()),
            _ => Self::IoError(e.to_string()),
        }
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::NotFound(msg) | ConfigError::IoError(msg) => write!(f, "IO 오류: {msg}"),
            ConfigError::ParseError(msg) => write!(f, "파싱 오류: {msg}"),
            ConfigError::SerializeError(msg) => write!(f, "직렬화 오류: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}
