//! `LANG/LC_ALL` 기반 로케일 감지 — 두 바이너리에서 한 줄로 호출.
//!
//! `unim-gui-common::init_locale()`과 동일한 규칙이지만, 본 crate의 `i18n!`
//! 매크로가 만든 별도 backend에도 같은 로케일을 적용해야 한다. 두 매크로는
//! 각각 자기 static을 쓰므로 한쪽만 설정하면 다른 쪽이 영어로 남는다.

/// `LC_ALL` → `LC_MESSAGES` → `LANG` 순(POSIX 우선순위)으로 **비어 있지 않은** 첫 값을
/// 보고, `ko*`이면 `"ko"`, 그 외 `"en"`.
#[must_use]
pub fn detect_locale() -> &'static str {
    // Windows 는 보통 LANG 이 없다. 그때는 OS 표시 언어를 따른다(설정 앱과 같은 판정).
    #[cfg(windows)]
    if ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .all(|k| std::env::var(k).map_or(true, |v| v.is_empty()))
    {
        return if windows_ui_is_korean() { "ko" } else { "en" };
    }
    locale_from(|k| std::env::var(k).ok())
}

#[cfg(windows)]
fn windows_ui_is_korean() -> bool {
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: 인자 없는 조회 전용 Win32 API.
    let langid = unsafe { GetUserDefaultUILanguage() };
    (langid & 0x3ff) == 0x12
}

/// 환경 조회 함수를 주입받는 순수 판정부 — 테스트용으로 분리.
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

/// common crate의 `i18n!` backend에 로케일을 적용.
///
/// 호출 측 바이너리는 자기 `i18n!` backend에도 동일하게 `set_locale`을
/// 호출해야 한다 — 매크로마다 static이 분리되어 있기 때문.
pub fn init_locale() {
    rust_i18n::set_locale(detect_locale());
}

#[cfg(test)]
mod tests {
    use super::locale_from;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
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
