//! 칸에 적을 글자와 화면 읽기용 이름.

use std::collections::HashMap;

use rust_i18n::t;
use unim::config::{Config, KeypadArrangement};
use unim::keystroke::profile::keypad::PadKey;
use unim::keystroke::profile::{
    KeyMeta, KeypadProfile, LayoutProfile, PadPos, ProfileRegistry, build_key_meta_char_map,
};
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
    has_finals: bool,
}

impl Layouts {
    pub fn load() -> Self {
        use unim_keymap_common::active_layout::{load_active_english_profile, load_active_profile};
        Self::new(load_active_profile().1, load_active_english_profile().1)
    }

    fn new(ko: LayoutProfile, en: Option<LayoutProfile>) -> Self {
        let meta = build_key_meta_char_map(&ko);
        let final_key = |label: &str| jamo_display(label).1 == ROLE_JONG;
        let has_finals = (b'!'..=b'~').filter_map(char_key).any(|k| {
            let (lower, upper) = profile_labels(&ko, k);
            final_key(&lower) || final_key(&upper)
        });
        Self { ko, en, meta, has_finals }
    }

    /// 첫소리와 받침 글쇠가 따로인 자판(세벌식). 글자만으로는 둘이 같아 보여 색으로도 가른다.
    pub fn has_finals(&self) -> bool {
        self.has_finals || self.uses_galma()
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

/// 설정에서 고른 키패드 자판(숫자패드로 치는 천지인·나랏글 등).
#[derive(Default)]
pub struct Keypad {
    profile: Option<KeypadProfile>,
    pub by_digit: bool,
    /// 이만큼 쉬었다 누르면 엔진이 새 글자로 본다. 0 = 끔.
    pub repeat_timeout_ms: u16,
}

impl Keypad {
    pub fn load(config: &Config) -> Self {
        let k = &config.engine.korean;
        Self {
            profile: ProfileRegistry::new().find_keypad(&k.keypad_layout),
            by_digit: k.keypad_arrangement == KeypadArrangement::Digit,
            repeat_timeout_ms: k.keypad_repeat_timeout_ms,
        }
    }

    pub fn on(&self) -> bool {
        self.profile.is_some()
    }

    pub fn name(&self) -> Option<String> {
        Some(self.profile.as_ref()?.display_name(&rust_i18n::locale()))
    }

    /// 다음 자판의 이름. 마지막 다음은 빈 글(끔)이고, 끔 다음은 첫 자판이다.
    pub fn next(&self) -> String {
        let names = ProfileRegistry::new().keypad_names();
        let at = self.profile.as_ref().and_then(|p| names.iter().position(|n| *n == p.name));
        names.get(at.map_or(0, |i| i + 1)).cloned().unwrap_or_default()
    }

    pub fn label(&self, row: u8, col: u8) -> Option<String> {
        self.profile.as_ref().map(|p| p.label(PadPos { row, col })).filter(|l| !l.is_empty())
    }

    /// 거듭 누르면 다른 글자가 되는 자리인가.
    pub fn cycles(&self, row: u8, col: u8) -> bool {
        match self.profile.as_ref().and_then(|p| p.key(PadPos { row, col })) {
            Some(PadKey::Cycle(v) | PadKey::Symbols(v)) => v.len() > 1,
            // ㅣ·ㅡ 는 거듭하면 홀모음만 늘어난다(ㅣㅣㅣ). ㅑ·ㅛ 를 만드는 ㆍ 만 이어 넣는다.
            Some(PadKey::Stroke(c)) => *c == 'ㆍ',
            Some(PadKey::Op(_)) => true,
            Some(PadKey::Action(_)) | None => false,
        }
    }
}

/// 키패드 글쇠의 읽는 이름: 「기역 키읔 쌍기역, 7」.
pub fn pad_a11y_name(label: &str, digit: &str) -> String {
    let jamo = |c: char| ('ㄱ'..='ㆎ').contains(&c);
    let spoken = if label.chars().all(jamo) {
        let one = |c: char| if c == 'ㆍ' { t!("a11y_dot").into_owned() } else { jamo_name(&c.to_string(), 0) };
        label.chars().map(one).collect::<Vec<_>>().join(" ")
    } else {
        label.to_string()
    };
    format!("{spoken}, {digit}")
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
        assert_eq!(pad_a11y_name("ㄱㅋㄲ", "4"), "기역 키읔 쌍기역, 4");
        assert_eq!(pad_a11y_name("획추가", "*"), "획추가, *");
    }

    #[test]
    fn keypad_layouts_cycle_through_off() {
        let mut config = Config::default();
        let mut seen = Vec::new();
        for _ in 0..3 {
            let pad = Keypad::load(&config);
            config.engine.korean.keypad_layout = pad.next();
            seen.push(config.engine.korean.keypad_layout.clone());
        }
        assert_eq!(seen, ["ko_pad_cheonjiin", "ko_pad_naratgul", "ko_pad_sky"]);
        let pad = Keypad::load(&config);
        assert_eq!((pad.label(0, 0).as_deref(), pad.cycles(0, 0)), (Some("ㄱㅋㄲ"), true));
        config.engine.korean.keypad_layout = "ko_pad_cheonjiin".into();
        let pad = Keypad::load(&config);
        assert_eq!([0, 1, 2].map(|col| pad.cycles(0, col)), [false, true, false]);
        assert!(!Keypad::default().on() && Keypad::default().label(0, 0).is_none());
    }
}
