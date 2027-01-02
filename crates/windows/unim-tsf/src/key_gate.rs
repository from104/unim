//! 키 소비 판정 중 **플랫폼 중립**인 순수 로직.
//!
//! `key_handler`/`text_service` 는 `#[cfg(windows)]` 게이트 안에 있어 Linux 에서
//! 컴파일조차 되지 않으므로 단위 테스트를 붙일 수 없다. COM 이 필요 없는 판정만
//! 여기로 분리해 Linux 에서도 `cargo test -p unim-tsf` 로 검증한다.

use unim::keycode::ModifierState;

/// TSF keyboard-disabled 컨텍스트에서도 **예외적으로 소비해야 하는 키**인지.
///
/// Chromium 의 `InitializeDisabledContext` 처럼 호스트가 "이 문서는 입력을 받지
/// 않는다" 고 표시한 컨텍스트에서는 원칙적으로 모든 키를 앱에 통과시킨다
/// (스페이스 스크롤·`/` 검색·j/k 이동 등 브라우저 단축키 보존). 다만 다음 둘은
/// 종전대로 소비한다:
///
/// 1. **한/영 전환키** (단축키 조합이 아닐 때) — 통과시키면 대부분의 호스트가
///    `OnKeyDown` 을 호출하지 않아 토글 자체가 죽는다. `test_key_down` 의
///    `is_toggle` 분기와 정확히 같은 `shortcut_combo` 판정을 쓴다.
/// 2. **`AutoTypeFix` 토글 핫키** — 위와 동일한 이유(핫키가 죽는다).
///
/// # Arguments
/// * `is_toggle` - 이 키가 설정된 한/영 전환키인지 (`engine.is_toggle_key`)
/// * `self_is_modifier` - 그 키 자체가 수정자 키인지 (우Alt 토글 등)
/// * `is_atf_hotkey` - `engine.is_atf_hotkey(keycode, modifiers)` 결과
/// * `modifiers` - 현재 수정자 상태
#[must_use]
pub fn keyboard_disabled_allows(
    is_toggle: bool,
    self_is_modifier: bool,
    is_atf_hotkey: bool,
    modifiers: ModifierState,
) -> bool {
    if is_atf_hotkey {
        return true;
    }
    if is_toggle {
        // 우Alt 처럼 키 자체가 수정자면 Alt 비트가 서 있어도 단축키 조합이 아니다.
        let shortcut_combo =
            modifiers.control || modifiers.super_key || (modifiers.alt && !self_is_modifier);
        return !shortcut_combo;
    }
    false
}

/// `WM_CHAR` 를 낸 글쇠(가상 키와, 확장 비트를 포함한 스캔 코드).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CharSource {
    pub vk: u16,
    pub scan: u16,
}

impl CharSource {
    /// 글자를 직접 실어 보내는 가상 키(`SendInput` 의 `KEYEVENTF_UNICODE`).
    const VK_PACKET: u16 = 0xE7;

    /// 키 메시지 `lParam` 의 16~24번 비트.
    #[must_use]
    pub fn scan_of(lparam: isize) -> u16 {
        u16::try_from((lparam >> 16) & 0x1FF).unwrap_or(0)
    }

    /// `WM_KEYDOWN` 의 `wParam`·`lParam` 에서 읽는다.
    #[must_use]
    pub fn from_message(wparam: usize, lparam: isize) -> Self {
        Self { vk: u16::try_from(wparam & 0xFFFF).unwrap_or(0), scan: Self::scan_of(lparam) }
    }
}

/// 입력기를 끈 칸에 온 `WM_CHAR` 의 글자를 고른 영문 자판의 글자 `layout_char` 로 바꿀지 정한다.
///
/// 방금 눌린 글쇠(`key`)가 낸 글자일 때만 바꾼다. 프로그램이 부친 글자, `VK_PACKET`, 스캔 코드 없이
/// 만든 글쇠는 이미 넣을 글자가 정해진 것이라 그대로 둔다. 제어 문자와 Ctrl·Alt(`AltGr`)·Win 조합도
/// 그대로 둔다. ASCII 가 아닌 글자는 죽은 키로 만든 것일 수 있어 건드리지 않는다. `unicode` 가 거짓인 창은 글자가 ANSI 로 가므로 ASCII 만 바꾼다.
#[must_use]
pub fn replaced_char(
    key: CharSource,
    char_scan: u16,
    original: usize,
    modifiers: ModifierState,
    layout_char: Option<char>,
    unicode: bool,
) -> Option<u16> {
    if char_scan == 0
        || char_scan != key.scan
        || key.vk == CharSource::VK_PACKET
        || !(0x20..0x7F).contains(&original)
        || modifiers.control
        || modifiers.alt
        || modifiers.super_key
    {
        return None;
    }
    let ch = layout_char.filter(|c| unicode || c.is_ascii())?;
    u16::try_from(u32::from(ch)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods() -> ModifierState {
        ModifierState::new()
    }

    #[test]
    fn plain_character_key_passes_through_when_disabled() {
        // 문자키·기능키 등 일반 키는 비활성 컨텍스트에서 소비하지 않는다.
        assert!(!keyboard_disabled_allows(false, false, false, mods()));
    }

    #[test]
    fn toggle_key_with_shortcut_combo_passes_through() {
        let mut m = mods();
        m.control = true;
        assert!(!keyboard_disabled_allows(true, false, false, m));

        let mut m = mods();
        m.super_key = true;
        assert!(!keyboard_disabled_allows(true, false, false, m));

        // 수정자가 아닌 토글키 + Alt = 단축키 조합 → 통과.
        let mut m = mods();
        m.alt = true;
        assert!(!keyboard_disabled_allows(true, false, false, m));
    }

    #[test]
    fn atf_hotkey_is_still_consumed() {
        // 기본 Shift+F8 처럼 수정자를 포함해도 ATF 핫키는 소비한다.
        let mut m = mods();
        m.shift = true;
        assert!(keyboard_disabled_allows(false, false, true, m));

        // Ctrl 조합 ATF 핫키도 마찬가지.
        let mut m = mods();
        m.control = true;
        assert!(keyboard_disabled_allows(false, false, true, m));
    }

    #[test]
    fn replaced_char_only_for_the_key_just_pressed() {
        const S: isize = 0x1F << 16 | 1;
        let key = CharSource::from_message(0x53, S);
        let scan = CharSource::scan_of(S);
        let f = |key, scan, original, m, ch, unicode| replaced_char(key, scan, original, m, ch, unicode);
        let r = Some('r');
        assert_eq!(f(key, scan, 0x73, mods(), r, true), Some(u16::from(b'r')));
        // 자동 반복(이전 상태 비트)도 같은 글쇠다.
        let held = CharSource::scan_of(S | 0x4000_0000);
        assert_eq!(f(key, held, 0x73, mods(), r, false), Some(u16::from(b'r')));
        // 프로그램이 부친 글자, 다른 글쇠, VK_PACKET, 확장 글쇠(숫자패드 `/`)는 그대로.
        assert_eq!(f(key, 0, 0x73, mods(), r, true), None);
        assert_eq!(f(CharSource::default(), 0, 0x73, mods(), r, true), None);
        assert_eq!(f(key, 0x20, 0x73, mods(), r, true), None);
        assert_eq!(f(CharSource { vk: 0xE7, scan }, scan, 0x73, mods(), r, true), None);
        assert_eq!(f(key, scan | 0x100, 0x73, mods(), r, true), None);
        // 제어 문자·단축키·자판에 없는 글쇠.
        assert_eq!(f(key, scan, 0x13, mods(), r, true), None);
        assert_eq!(f(key, scan, 0xE9, mods(), r, true), None);
        let mut m = mods();
        m.alt = true;
        assert_eq!(f(key, scan, 0x73, m, r, true), None);
        assert_eq!(f(key, scan, 0x20, mods(), None, true), None);
        // ANSI 창에는 ASCII 만 넣는다.
        assert_eq!(f(key, scan, 0x73, mods(), Some('é'), false), None);
        assert_eq!(f(key, scan, 0x73, mods(), Some('é'), true), Some(0xE9));
    }
}
