//! 자모의 읽는 이름. 글쇠에 적을 글자는 창마다 따로 고른다.

use rust_i18n::t;
use unim_keymap_common::board::ROLE_JONG;

/// 자모의 이름. 화면 읽기 프로그램은 낱자를 건너뛰거나 엉뚱하게 읽는 일이 잦다.
pub fn jamo_name(text: &str, role: i32) -> String {
    const NAMES: [(char, &str); 19] = [
        ('ㄱ', "기역"),
        ('ㄲ', "쌍기역"),
        ('ㄴ', "니은"),
        ('ㄷ', "디귿"),
        ('ㄸ', "쌍디귿"),
        ('ㄹ', "리을"),
        ('ㅁ', "미음"),
        ('ㅂ', "비읍"),
        ('ㅃ', "쌍비읍"),
        ('ㅅ', "시옷"),
        ('ㅆ', "쌍시옷"),
        ('ㅇ', "이응"),
        ('ㅈ', "지읒"),
        ('ㅉ', "쌍지읒"),
        ('ㅊ', "치읓"),
        ('ㅋ', "키읔"),
        ('ㅌ', "티읕"),
        ('ㅍ', "피읖"),
        ('ㅎ', "히읗"),
    ];
    const VOWELS: &str = "아애야얘어에여예오와왜외요우워웨위유으의이";
    /// 받침(U+11A8~U+11C2)을 이루는 낱자.
    const FINALS: [&str; 27] = [
        "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ", "ㄹㅌ", "ㄹㅍ", "ㄹㅎ",
        "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
    ];
    let name = |c: char| NAMES.iter().find(|(j, _)| *j == c).map(|(_, n)| *n);
    let mut it = text.chars();
    let (Some(c), None) = (it.next(), it.next()) else {
        return text.to_string();
    };
    let u = c as u32;
    match u {
        0x314F..=0x3163 => VOWELS.chars().nth((u - 0x314F) as usize).map_or_else(|| text.to_string(), String::from),
        0x11A8..=0x11C2 => {
            let parts: Vec<&str> = FINALS[(u - 0x11A8) as usize].chars().filter_map(name).collect();
            t!("a11y_final", name = parts.join(" ")).into_owned()
        }
        _ => match name(c) {
            Some(n) if role == ROLE_JONG => t!("a11y_final", name = n).into_owned(),
            Some(n) => n.to_string(),
            None => text.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finals_are_spelled_out() {
        rust_i18n::set_locale("ko");
        assert_eq!(jamo_name("\u{11B0}", ROLE_JONG), "받침 리을 기역");
    }
}
