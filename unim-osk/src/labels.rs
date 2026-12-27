//! 칸에 적을 글자와 화면 읽기용 이름.

use std::collections::HashMap;

use rust_i18n::t;
use unim::keystroke::profile::{KeyMeta, LayoutProfile, build_key_meta_char_map};
use unim_keymap_common::board::{ROLE_JONG, ROLE_JUNG, char_key, jamo_display, profile_labels};

/// 갈마들이 자판에서 보는 차례.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Turn {
    #[default]
    Cho,
    Jung,
    Jong,
}

impl Turn {
    pub fn next(self) -> Self {
        match self {
            Self::Cho => Self::Jung,
            Self::Jung => Self::Jong,
            Self::Jong => Self::Cho,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Cho => "turn_cho",
            Self::Jung => "turn_jung",
            Self::Jong => "turn_jong",
        }
    }
}

/// 글자키 하나의 글자.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Face {
    pub en_upper: String,
    pub en_lower: String,
    pub ko_upper: String,
    pub ko_lower: String,
    pub ko_upper_role: i32,
    pub ko_lower_role: i32,
}

/// 지금 쓰는 자판.
pub struct Layouts {
    ko: LayoutProfile,
    en: Option<LayoutProfile>,
    meta: HashMap<char, KeyMeta>,
}

impl Layouts {
    pub fn load() -> Self {
        use unim_keymap_common::active_layout::{load_active_english_profile, load_active_profile};
        Self::new(load_active_profile().1, load_active_english_profile().1)
    }

    fn new(ko: LayoutProfile, en: Option<LayoutProfile>) -> Self {
        let meta = build_key_meta_char_map(&ko);
        Self { ko, en, meta }
    }

    /// 화면 언어로 적은 한글 자판 이름.
    pub fn korean_name(&self) -> &str {
        let shown = self.ko.metadata.display_name.as_ref().map(|n| n.resolve(&rust_i18n::locale()));
        shown.filter(|n| !n.is_empty()).unwrap_or(&self.ko.name)
    }

    pub fn uses_galma(&self) -> bool {
        self.meta.values().any(|m| m.galma.as_ref().is_some_and(|g| !g.is_empty()))
    }

    pub fn face(&self, ascii: u8, turn: Turn) -> Face {
        let Some(key) = char_key(ascii) else {
            return Face::default();
        };
        let (en_lower, en_upper) = match &self.en {
            Some(p) => profile_labels(p, key),
            None => (key.eng_lower.to_string(), key.eng_upper.to_string()),
        };
        let (lower, upper) = profile_labels(&self.ko, key);
        let shown = |label: &str, c: &str| {
            let (text, role) = jamo_display(label);
            self.turn_jamo(c.chars().next(), turn).unwrap_or((text, role))
        };
        let (ko_lower, ko_lower_role) = shown(&lower, key.eng_lower);
        let (ko_upper, ko_upper_role) = shown(&upper, key.eng_upper);
        let same = !ko_upper.is_empty() && ko_upper == ko_lower;
        let en_same = en_upper == en_lower;
        // 두 자판이 같은 숫자·기호를 내면 한쪽만 적는다.
        if ko_lower == en_lower && ko_upper == en_upper {
            return Face { en_upper: if en_same { String::new() } else { en_upper }, en_lower, ..Face::default() };
        }
        Face {
            en_upper: if en_same { String::new() } else { en_upper },
            en_lower,
            // 위아래가 같은 글자면 한 번만 적는다.
            ko_upper: if same { String::new() } else { ko_upper },
            ko_lower,
            ko_upper_role,
            ko_lower_role,
        }
    }

    /// 이 차례에 이 글쇠가 대신 내는 자모.
    fn turn_jamo(&self, c: Option<char>, turn: Turn) -> Option<(String, i32)> {
        let galma = self.meta.get(&c?)?.galma.as_ref()?;
        let (jamo, role) = match turn {
            Turn::Cho => return None,
            Turn::Jung => (galma.jung.as_ref().or(galma.jung_join.as_ref())?, ROLE_JUNG),
            Turn::Jong => (galma.jong.as_ref()?, ROLE_JONG),
        };
        Some((jamo_display(jamo).0, role))
    }
}

/// 자모의 이름. 화면 읽기 프로그램은 낱자를 건너뛰거나 엉뚱하게 읽는 일이 잦다.
fn jamo_name(text: &str, role: i32) -> String {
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

/// 글자키의 화면 읽기용 이름: 「기역, 시프트 쌍기역, r」.
pub fn a11y_name(f: &Face, korean: bool) -> String {
    let pair = |lower: String, upper: String| match (lower.is_empty(), upper.is_empty()) {
        (false, false) => format!("{lower}, {}", t!("a11y_shift", name = upper)),
        (true, false) => t!("a11y_shift", name = upper).into_owned(),
        _ => lower,
    };
    // 영문 대문자는 같은 글자라 덧붙이지 않는다.
    let en_upper = if f.en_upper.eq_ignore_ascii_case(&f.en_lower) { String::new() } else { f.en_upper.clone() };
    let en = pair(f.en_lower.clone(), en_upper);
    let ko = pair(jamo_name(&f.ko_lower, f.ko_lower_role), jamo_name(&f.ko_upper, f.ko_upper_role));
    if ko.is_empty() {
        return en;
    }
    if korean { format!("{ko}, {en}") } else { format!("{en}, {ko}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::keystroke::profile::ProfileRegistry;

    fn layouts(ko: &str) -> Layouts {
        let r = ProfileRegistry::new();
        let get = |n: &str| unim::keystroke::profile::resolve_inherits(&r.find_raw(n).unwrap(), &r).unwrap();
        Layouts::new(get(ko), Some(get("en_qwerty")))
    }

    #[test]
    fn faces_and_names_follow_the_layout() {
        rust_i18n::set_locale("ko");
        let l = layouts("ko_2bulstd");
        let f = l.face(b'r', Turn::Cho);
        assert_eq!((f.ko_lower.as_str(), f.ko_upper.as_str(), f.en_lower.as_str()), ("ㄱ", "ㄲ", "r"));
        assert_eq!(a11y_name(&f, true), "기역, 시프트 쌍기역, r");
        assert_eq!(a11y_name(&l.face(b'1', Turn::Cho), true), "1, 시프트 !");
        assert_eq!(a11y_name(&l.face(b'k', Turn::Cho), false), "k, 아");
        assert!(!l.uses_galma());
        assert_eq!(jamo_name("\u{11B0}", ROLE_JONG), "받침 리을 기역");
    }
}
