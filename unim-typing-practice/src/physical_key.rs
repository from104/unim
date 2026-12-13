//! 물리 키코드 → QWERTY 키 위치 변환 — 키보드 그림 깜빡임용.
//!
//! 눌린 글자(keyval)는 활성 자판·Shift 에 따라 바뀐다(`!`, 한글 `ㅂ`, Dvorak 의 `'` …).
//! 그림은 물리 키 위치로 찾아야 하므로 리눅스 evdev 키코드(GDK 키코드 = evdev + 8)를
//! 미국식 QWERTY 의 소문자 keyval 로 옮긴다.

/// GDK 키코드(evdev + 8) → 같은 위치의 QWERTY 소문자/기호 keyval(ASCII).
pub fn qwerty_keyval_for_keycode(keycode: u32) -> Option<u32> {
    let evdev = keycode.checked_sub(8)?;
    // 숫자열·글쇠열: evdev 키코드 순서대로 늘어놓은 표.
    let ch = match evdev {
        41 => '`',
        2..=10 => char::from(b'1' + (evdev - 2) as u8),
        11 => '0',
        12 => '-',
        13 => '=',
        43 => '\\',
        16..=25 => b"qwertyuiop"[(evdev - 16) as usize] as char,
        26 => '[',
        27 => ']',
        30..=38 => b"asdfghjkl"[(evdev - 30) as usize] as char,
        39 => ';',
        40 => '\'',
        44..=50 => b"zxcvbnm"[(evdev - 44) as usize] as char,
        51 => ',',
        52 => '.',
        53 => '/',
        _ => return None,
    };
    Some(ch as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_physical_keys_regardless_of_layout() {
        // evdev KEY_Q=16 → GDK 24, KEY_A=30 → 38, KEY_1=2 → 10, KEY_SLASH=53 → 61.
        assert_eq!(qwerty_keyval_for_keycode(24), Some('q' as u32));
        assert_eq!(qwerty_keyval_for_keycode(38), Some('a' as u32));
        assert_eq!(qwerty_keyval_for_keycode(10), Some('1' as u32));
        assert_eq!(qwerty_keyval_for_keycode(61), Some('/' as u32));
        assert_eq!(qwerty_keyval_for_keycode(19), Some('0' as u32));
    }

    #[test]
    fn non_character_keys_fall_through() {
        // Enter(evdev 28), Space(57), Shift(42), 0 이하.
        for evdev in [28u32, 57, 42] {
            assert_eq!(qwerty_keyval_for_keycode(evdev + 8), None);
        }
        assert_eq!(qwerty_keyval_for_keycode(3), None);
    }
}
