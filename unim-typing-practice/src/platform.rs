//! 운영체제마다 다른 작은 조회 — UI 언어, 한글 글꼴, 지문 폴더, 설정 앱 실행.

use std::path::PathBuf;

/// UI 언어: `"ko"` 또는 `"en"`.
///
/// Linux 는 `LC_ALL` → `LC_MESSAGES` → `LANG` 순(POSIX 우선순위)으로 비어 있지 않은 첫 값이
/// `ko*` 인지 본다. Windows 는 OS UI 언어(`GetUserDefaultUILanguage`)가 한국어인지 본다.
pub fn detect_locale() -> &'static str {
    #[cfg(windows)]
    {
        if windows_ui_is_korean() {
            "ko"
        } else {
            "en"
        }
    }
    #[cfg(not(windows))]
    {
        locale_from(|k| std::env::var(k).ok())
    }
}

/// 환경 조회 함수를 주입받는 순수 판정부 — 테스트용으로 분리.
#[cfg_attr(windows, allow(dead_code))]
fn locale_from(get: impl Fn(&str) -> Option<String>) -> &'static str {
    let lang = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(get)
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    if lang.to_ascii_lowercase().starts_with("ko") {
        "ko"
    } else {
        "en"
    }
}

#[cfg(windows)]
fn windows_ui_is_korean() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // 하위 10비트가 primary language id. LANG_KOREAN = 0x12.
    (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 0x12
}

/// 한글을 그릴 기본 글꼴 패밀리. 찾지 못하면 빈 문자열 → 시스템 기본.
///
/// Linux 는 fontconfig(`fc-match :lang=ko`)가 고른 첫 패밀리를 쓴다. 명시하지 않으면 Skia 의
/// 부재 글꼴 대체가 fontconfig 와 달라 한글이 □로 나올 수 있다(unim-settings 와 같은 방식).
/// Windows 는 모든 판에 들어 있는 맑은 고딕을 쓴다.
pub fn korean_font_family() -> String {
    #[cfg(windows)]
    {
        "Malgun Gothic".to_string()
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family}", ":lang=ko"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split(',')
                    .next()
                    .map(|f| f.trim().to_string())
            })
            .filter(|f| !f.is_empty())
            .unwrap_or_default()
    }
}

/// 사용자 설정 폴더의 기준 — Linux `$XDG_CONFIG_HOME`(없으면 `~/.config`),
/// Windows `%APPDATA%`.
pub fn config_base_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
    #[cfg(not(windows))]
    {
        std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

/// UNIM 설정 앱을 띄운다. 실패해도 조용히 넘어간다.
///
/// Linux 는 PATH 의 `unim-settings`, Windows 는 같은 설치 폴더의 `unim-settings.exe`.
pub fn open_settings() {
    #[cfg(windows)]
    let program = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("unim-settings.exe")))
        .unwrap_or_else(|| PathBuf::from("unim-settings.exe"));
    #[cfg(not(windows))]
    let program = PathBuf::from("unim-settings");
    let _ = std::process::Command::new(program).spawn();
}

#[cfg(test)]
mod tests {
    use super::locale_from;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn lc_all_beats_lang() {
        assert_eq!(locale_from(env(&[("LC_ALL", "en_US.UTF-8"), ("LANG", "ko_KR.UTF-8")])), "en");
        assert_eq!(locale_from(env(&[("LC_ALL", "ko_KR.UTF-8"), ("LANG", "en_US.UTF-8")])), "ko");
    }

    #[test]
    fn lc_messages_beats_lang_and_empty_is_skipped() {
        assert_eq!(locale_from(env(&[("LC_MESSAGES", "ko_KR.UTF-8"), ("LANG", "en_US.UTF-8")])), "ko");
        assert_eq!(locale_from(env(&[("LC_ALL", ""), ("LANG", "ko_KR.UTF-8")])), "ko");
        assert_eq!(locale_from(env(&[])), "en");
    }
}
