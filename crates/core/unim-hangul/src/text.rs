//! 음절과 자모 사이 변환, 음절 경계. 현대 한글만 다룬다.

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const COMPAT_CHO: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const COMPAT_JONG: &str = "ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";

const fn is_cho(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{1112}')
}
const fn is_jung(c: char) -> bool {
    matches!(c, '\u{1161}'..='\u{1175}')
}
const fn is_jong(c: char) -> bool {
    matches!(c, '\u{11A8}'..='\u{11C2}')
}
const fn is_syllable(c: char) -> bool {
    matches!(c, '가'..='힣')
}
/// 받침 없는 완성 음절인가.
const fn is_open_syllable(c: char) -> bool {
    is_syllable(c) && (c as u32 - S_BASE).is_multiple_of(28)
}

fn to_char(code: u32) -> char {
    char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// 음절을 첫소리·가운뎃소리·끝소리 자모(U+1100 대)로 푼다. 다른 글자는 그대로 둔다.
#[must_use]
pub fn syllables_to_jamos(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !is_syllable(c) {
            out.push(c);
            continue;
        }
        let i = c as u32 - S_BASE;
        out.push(to_char(L_BASE + i / 588));
        out.push(to_char(V_BASE + i % 588 / 28));
        if !i.is_multiple_of(28) {
            out.push(to_char(T_BASE + i % 28));
        }
    }
    out
}

/// 첫소리·가운뎃소리·끝소리 자모(U+1100 대)를 음절로 모은다. 음절이 못 되는 자모는 그대로 둔다.
#[must_use]
pub fn jamos_to_syllables(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last: Option<char> = None;
    for c in text.chars() {
        let joined = last.and_then(|p| {
            if is_cho(p) && is_jung(c) {
                Some(to_char(S_BASE + (p as u32 - L_BASE) * 588 + (c as u32 - V_BASE) * 28))
            } else if is_open_syllable(p) && is_jong(c) {
                Some(to_char(p as u32 + c as u32 - T_BASE))
            } else {
                None
            }
        });
        if joined.is_some() {
            last = joined;
        } else {
            out.extend(last.replace(c));
        }
    }
    out.extend(last);
    out
}

/// 첫소리·가운뎃소리·끝소리 자모를 홀로 쓰는 호환 자모(`ㄱ`, `ㅏ`)로 바꾼다.
#[must_use]
pub fn jamo_to_compat(c: char) -> Option<char> {
    let code = c as u32;
    if is_cho(c) {
        COMPAT_CHO.chars().nth((code - L_BASE) as usize)
    } else if is_jung(c) {
        Some(to_char(code - V_BASE + 0x314F))
    } else if is_jong(c) {
        COMPAT_JONG.chars().nth((code - T_BASE - 1) as usize)
    } else {
        None
    }
}

/// 글을 사람이 보는 한 글자씩 나눈다. 풀어 쓴 자모는 한 음절로 묶고, 다른 글자는 하나씩 나온다.
pub fn syllables(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let mut chars = rest.char_indices();
        let (_, mut prev) = chars.next()?;
        let end = chars
            .find(|&(_, c)| {
                let joins = (is_cho(prev) && is_jung(c)) || ((is_jung(prev) || is_open_syllable(prev)) && is_jong(c));
                prev = c;
                !joins
            })
            .map_or(rest.len(), |(i, _)| i);
        let (head, tail) = rest.split_at(end);
        rest = tail;
        Some(head)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_syllable_round_trips_through_jamos() {
        for s in '가'..='힣' {
            let jamos = syllables_to_jamos(&s.to_string());
            assert_eq!(jamos_to_syllables(&jamos), s.to_string());
            assert_eq!(syllables(&jamos).count(), 1, "{s}");
        }
    }

    #[test]
    fn other_text_and_stray_jamos_are_kept() {
        assert_eq!(syllables_to_jamos("a한ㅋ"), "a\u{1112}\u{1161}\u{11AB}ㅋ");
        // 완성 음절 뒤의 끝소리는 붙고, 이미 받침이 있으면 붙지 않는다.
        assert_eq!(jamos_to_syllables("가\u{11A8}\u{11A8}"), "각\u{11A8}");
        assert_eq!(jamos_to_syllables("\u{1100}\u{1100}\u{1161}"), "\u{1100}가");
        assert_eq!(syllables("한\u{1100}\u{1161}\u{11A8}a").collect::<Vec<_>>(), ["한", "\u{1100}\u{1161}\u{11A8}", "a"]);
        assert_eq!(syllables("").count(), 0);
    }

    #[test]
    fn jamos_have_compat_letters() {
        assert_eq!(jamo_to_compat('\u{1112}'), Some('ㅎ'));
        assert_eq!(jamo_to_compat('\u{1175}'), Some('ㅣ'));
        assert_eq!(jamo_to_compat('\u{11AC}'), Some('ㄵ'));
        assert_eq!(jamo_to_compat('\u{11C2}'), Some('ㅎ'));
        assert_eq!(jamo_to_compat('가'), None);
    }
}
