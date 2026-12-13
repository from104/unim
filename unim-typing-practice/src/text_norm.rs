//! 연습 문장·입력 정규화 — 한글 NFC 합성과 "칠 수 있는 글자" 판정.
//!
//! 워크스페이스에 유니코드 정규화 크레이트가 없어 한글 부분만 직접 합성한다
//! (조합형 자모 L+V(+T) → 완성형 음절). 연습 대상은 한글·영문이므로 이것으로 충분하다.

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// 한글 조합형 자모를 완성형 음절로 합성한다(NFC 의 한글 부분). 그 밖의 글자는 그대로.
pub fn nfc_hangul(s: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    for c in s.chars() {
        let cp = c as u32;
        if let Some(&last) = out.last() {
            let lp = last as u32;
            // L + V → LV
            if (L_BASE..L_BASE + L_COUNT).contains(&lp) && (V_BASE..V_BASE + V_COUNT).contains(&cp)
            {
                let syl = S_BASE + ((lp - L_BASE) * V_COUNT + (cp - V_BASE)) * T_COUNT;
                *out.last_mut().unwrap() = char::from_u32(syl).unwrap();
                continue;
            }
            // LV + T → LVT
            if (S_BASE..S_BASE + S_COUNT).contains(&lp)
                && (lp - S_BASE).is_multiple_of(T_COUNT)
                && (T_BASE + 1..T_BASE + T_COUNT).contains(&cp)
            {
                *out.last_mut().unwrap() = char::from_u32(lp + (cp - T_BASE)).unwrap();
                continue;
            }
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// 자판에서 칠 수 없는 흔한 타이포그래피 기호를 칠 수 있는 ASCII 로 바꾼다.
fn ascii_punct(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{2014}' | '\u{2013}' | '\u{2012}' | '\u{2015}' | '\u{2212}' => "-",
        '\u{2018}' | '\u{2019}' | '\u{201B}' => "'",
        '\u{201C}' | '\u{201D}' | '\u{201F}' => "\"",
        '\u{2026}' => "...",
        '\u{00A0}' | '\u{3000}' | '\u{2009}' | '\u{200A}' | '\u{202F}' => " ",
        _ => return None,
    })
}

/// 한국어·영문 자판으로 칠 수 있는 글자인가 — 줄바꿈·공백, ASCII 출력 문자,
/// 한글 음절·자모.
pub fn is_typeable(c: char) -> bool {
    c == '\n'
        || c == '\t'
        || c == ' '
        || c.is_ascii_graphic()
        || ('\u{AC00}'..='\u{D7A3}').contains(&c)
        || ('\u{3131}'..='\u{318E}').contains(&c)
        || ('\u{1100}'..='\u{11FF}').contains(&c)
}

/// 가져온 연습 문장을 타이핑 가능한 형태로 만든다 — NFC 합성, 타이포그래피 기호의 ASCII
/// 치환, 그래도 칠 수 없는 글자는 제거. 두 번째 값은 제거한 글자 수(경고용).
pub fn sanitize_for_typing(text: &str) -> (String, usize) {
    let composed = nfc_hangul(text);
    let mut out = String::with_capacity(composed.len());
    let mut dropped = 0usize;
    for c in composed.chars() {
        if is_typeable(c) {
            out.push(c);
        } else if let Some(r) = ascii_punct(c) {
            out.push_str(r);
        } else if c == '\r' || c == '\u{200B}' || c == '\u{FEFF}' {
            // 줄끝·제로폭 문자는 조용히 버린다(경고 대상 아님).
        } else {
            dropped += 1;
        }
    }
    (out, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfc_composes_conjoining_jamo() {
        // ᄒ + ᅡ + ᆫ → 한
        assert_eq!(nfc_hangul("\u{1112}\u{1161}\u{11AB}"), "한");
        // L+V 만 → 하
        assert_eq!(nfc_hangul("\u{1112}\u{1161}"), "하");
        // 이미 완성형 + 받침 → 합성
        assert_eq!(nfc_hangul("하\u{11AB}"), "한");
        // 받침 있는 음절에는 붙지 않는다.
        assert_eq!(nfc_hangul("한\u{11AB}"), "한\u{11AB}");
        assert_eq!(nfc_hangul("abc 한글"), "abc 한글");
    }

    #[test]
    fn sanitize_replaces_punctuation_and_drops_untypeable() {
        let (s, d) = sanitize_for_typing("가 — 나…\u{201C}다\u{201D}");
        assert_eq!(s, "가 - 나...\"다\"");
        assert_eq!(d, 0);
        let (s, d) = sanitize_for_typing("가😀나漢");
        assert_eq!(s, "가나");
        assert_eq!(d, 2);
    }

    #[test]
    fn builtin_corpus_is_fully_typeable() {
        let (_, dropped) = sanitize_for_typing(include_str!("../data/corpus_ko.txt"));
        assert_eq!(dropped, 0, "내장 연습 문장에 칠 수 없는 글자가 있다");
        assert!(!include_str!("../data/corpus_ko.txt").contains('\u{2014}'));
    }
}
