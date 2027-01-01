//! 키패드 자판(자판 명세 v6 `type: "keypad"`) — 숫자패드 열두 글쇠로 한글을 조합하는 자판.
//!
//! 명세: `docs/dev/architecture/LAYOUT_PROFILE_V6.md`.
//!
//! 본 자판(두벌식·세벌식)과 생김새가 달라 `LayoutProfile` 과 섞지 않고 따로 읽는다. 그래서 본 자판
//! 목록과 자판 해석 경로에는 나오지 않고, 설정 `engine.korean.keypad_layout` 으로만 고른다.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::loader::{precheck_schema_version, LoadError};
use super::schema::LayoutMetadata;

/// 천지인 — 내장.
pub const KO_PAD_CHEONJIIN: &str = include_str!("../keymap/ko_pad_cheonjiin.json");
/// 나랏글 — 내장.
pub const KO_PAD_NARATGUL: &str = include_str!("../keymap/ko_pad_naratgul.json");
/// 스카이 — 내장.
pub const KO_PAD_SKY: &str = include_str!("../keymap/ko_pad_sky.json");

/// 내장 키패드 자판 이름. 설정 화면에 이 차례로 보인다.
pub const BUILTIN_KEYPAD_NAMES: [&str; 3] = ["ko_pad_cheonjiin", "ko_pad_naratgul", "ko_pad_sky"];

/// 내장 키패드 자판 JSON.
#[must_use]
pub fn get_builtin_keypad_json(name: &str) -> Option<&'static str> {
    match name {
        "ko_pad_cheonjiin" => Some(KO_PAD_CHEONJIIN),
        "ko_pad_naratgul" => Some(KO_PAD_NARATGUL),
        "ko_pad_sky" => Some(KO_PAD_SKY),
        _ => None,
    }
}

/// 글쇠 자리 — 줄(0~3)과 칸(0~2). 휴대폰 글쇠판을 위에서 아래로, 왼쪽에서 오른쪽으로 센다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PadPos {
    pub row: u8,
    pub col: u8,
}

impl PadPos {
    /// 열두 자리 전부(위에서 아래로, 왼쪽에서 오른쪽으로).
    pub fn all() -> impl Iterator<Item = PadPos> {
        (0..4).flat_map(|row| (0..3).map(move |col| PadPos { row, col }))
    }

    /// 명세의 글쇠 이름(`r1c1` ~ `r4c3`)을 읽는다.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::all().find(|p| p.to_string() == name)
    }
}

impl fmt::Display for PadPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "r{}c{}", self.row + 1, self.col + 1)
    }
}

/// 엔진 기능을 부르는 글쇠.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadAction {
    /// 한자 글쇠와 같다(조합 중이면 한자·기호 후보, 아니면 이모지).
    Hanja,
}

/// 글쇠 하나가 하는 일.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadKey {
    /// 거듭 누르면 차례로 바뀌는 자모. 자모가 하나뿐이면 거듭 눌러도 바뀌지 않고 새 글자가 된다.
    Cycle(Vec<char>),
    /// 모음 획(`ㅣ`·`ㆍ`·`ㅡ`). `vowel_strokes` 로 모음이 된다.
    Stroke(char),
    /// 바로 앞 자모를 `transforms` 의 같은 이름 표로 바꾼다(획추가, 쌍자음).
    Op(String),
    /// 거듭 누르면 차례로 바뀌는 문장부호.
    Symbols(Vec<char>),
    /// 엔진 기능.
    Action(PadAction),
}

/// 명세의 `keypad` 블록.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeypadBlock {
    /// 글쇠 자리(`r1c1` ~ `r4c3`) → 하는 일.
    pub keys: BTreeMap<String, PadKey>,
    /// 획을 누른 차례 → 모음.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vowel_strokes: BTreeMap<String, char>,
    /// 이어 누른 두 모음 → 합친 모음. 열쇠는 두 글자(`"ㅗㅏ"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vowel_joins: BTreeMap<String, char>,
    /// 바꾸기 글쇠 이름 → (앞 자모 → 바뀐 자모).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub transforms: BTreeMap<String, BTreeMap<char, char>>,
    /// 글쇠에 적힌 글(없으면 `keys` 에서 만든다). 화면 키보드가 쓴다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

/// 키패드 자판 하나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeypadProfile {
    pub schema_version: u8,
    pub language: String,
    pub name: String,
    #[serde(rename = "type")]
    pub layout_type: String,
    #[serde(default)]
    pub metadata: PadMetadata,
    pub keypad: KeypadBlock,
}

/// 본 자판과 같은 `metadata` 블록. 비교할 수 있게 감싼다.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PadMetadata(pub LayoutMetadata);

impl PartialEq for PadMetadata {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(&self.0).ok() == serde_json::to_value(&other.0).ok()
    }
}
impl Eq for PadMetadata {}

/// 키패드 자판 명세의 `type`.
pub const KEYPAD_TYPE: &str = "keypad";
/// 키패드 자판을 쓸 수 있는 가장 낮은 명세 버전.
pub const KEYPAD_MIN_VERSION: u8 = 6;

/// 획으로 쓸 수 있는 글자.
const STROKES: [char; 3] = ['ㅣ', 'ㆍ', 'ㅡ'];

pub(crate) fn is_consonant(c: char) -> bool {
    ('ㄱ'..='ㅎ').contains(&c) && crate::hangul::keypad::cho_index(c).is_some()
}

pub(crate) fn is_vowel(c: char) -> bool {
    ('ㅏ'..='ㅣ').contains(&c)
}

impl KeypadProfile {
    /// 자리의 글쇠.
    #[must_use]
    pub fn key(&self, pos: PadPos) -> Option<&PadKey> {
        self.keypad.keys.get(&pos.to_string())
    }

    /// 글쇠에 보일 글. 글쇠가 없는 자리는 빈 글.
    #[must_use]
    pub fn label(&self, pos: PadPos) -> String {
        if let Some(l) = self.keypad.labels.get(&pos.to_string()) {
            return l.clone();
        }
        match self.key(pos) {
            Some(PadKey::Cycle(v) | PadKey::Symbols(v)) => v.iter().collect(),
            Some(PadKey::Stroke(c)) => c.to_string(),
            Some(PadKey::Op(name)) => name.clone(),
            Some(PadKey::Action(PadAction::Hanja)) => "漢".to_string(),
            None => String::new(),
        }
    }

    /// 화면에 보일 이름. `lang` 은 `ko`·`en`.
    #[must_use]
    pub fn display_name(&self, lang: &str) -> String {
        self.metadata
            .0
            .display_name
            .as_ref()
            .map(|t| t.resolve(lang).to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.name.clone())
    }

    /// 명세가 말이 되는지 본다. 어긋나면 사람이 읽을 까닭.
    fn problem(&self) -> Option<String> {
        if self.language != "korean" {
            return Some("a keypad layout needs language \"korean\"".into());
        }
        let k = &self.keypad;
        if k.keys.is_empty() {
            return Some("keypad.keys is empty".into());
        }
        for (name, key) in &k.keys {
            if PadPos::parse(name).is_none() {
                return Some(format!("keypad.keys: unknown key '{name}' (expected r1c1-r4c3)"));
            }
            let bad = match key {
                PadKey::Cycle(v) => {
                    v.is_empty() || has_repeats(v) || !(v.iter().all(|c| is_consonant(*c)) || v.iter().all(|c| is_vowel(*c)))
                }
                PadKey::Stroke(c) => !STROKES.contains(c) || k.vowel_strokes.is_empty(),
                PadKey::Op(op) => !k.transforms.contains_key(op),
                PadKey::Symbols(v) => {
                    v.is_empty() || has_repeats(v) || v.iter().any(|c| c.is_control() || is_consonant(*c) || is_vowel(*c))
                }
                PadKey::Action(_) => false,
            };
            if bad {
                return Some(format!("keypad.keys.{name}: not usable"));
            }
        }
        for name in k.labels.keys() {
            if PadPos::parse(name).is_none() {
                return Some(format!("keypad.labels: unknown key '{name}'"));
            }
        }
        for (from, to) in &k.vowel_strokes {
            if from.is_empty() || !from.chars().all(|c| STROKES.contains(&c)) || !is_vowel(*to) {
                return Some(format!("keypad.vowel_strokes: '{from}' is not usable"));
            }
        }
        for (from, to) in &k.vowel_joins {
            if from.chars().count() != 2 || !from.chars().all(is_vowel) || !is_vowel(*to) {
                return Some(format!("keypad.vowel_joins: '{from}' is not usable"));
            }
        }
        for (op, table) in &k.transforms {
            for (from, to) in table {
                let same_kind = (is_consonant(*from) && is_consonant(*to)) || (is_vowel(*from) && is_vowel(*to));
                if !same_kind {
                    return Some(format!("keypad.transforms.{op}: '{from}' is not usable"));
                }
            }
        }
        None
    }
}

fn has_repeats(v: &[char]) -> bool {
    v.iter().enumerate().any(|(i, c)| v[..i].contains(c))
}

/// 이 JSON 이 키패드 자판(`type: "keypad"`)인가. 못 읽는 글이면 `false`.
#[must_use]
pub fn is_keypad_json(json: &str) -> bool {
    #[derive(Deserialize)]
    struct Head {
        #[serde(rename = "type", default)]
        kind: Option<serde_json::Value>,
    }
    serde_json::from_str::<Head>(json).is_ok_and(|h| h.kind.as_ref().and_then(|v| v.as_str()) == Some(KEYPAD_TYPE))
}

/// 키패드 자판 JSON 을 읽고 검사한다.
///
/// # Errors
///
/// 버전이 맞지 않거나 명세에 어긋나면 `LoadError` 를 돌려준다.
pub fn parse_keypad_str(json: &str) -> Result<KeypadProfile, LoadError> {
    precheck_schema_version(json)?;
    let p: KeypadProfile = serde_json::from_str(json)?;
    if p.schema_version < KEYPAD_MIN_VERSION {
        return Err(LoadError::FieldNeedsVersion {
            profile_name: p.name,
            field: "keypad",
            min_version: KEYPAD_MIN_VERSION,
        });
    }
    let problem = if p.layout_type == KEYPAD_TYPE {
        p.problem()
    } else {
        Some(format!("type '{}' is not \"{KEYPAD_TYPE}\"", p.layout_type))
    };
    match problem {
        Some(reason) => Err(LoadError::InvalidKeypad { profile_name: p.name, reason }),
        None => Ok(p),
    }
}
