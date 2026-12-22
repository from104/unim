use crate::hangul::jamo::{JamoEnum, Cho, Jung, Jong};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Raw(char),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Keystroke {
    pub key: Key,
    pub shifted: bool,
}

/// 키보드 자판 레이아웃 파일을 읽어 영어 키와 한국어 자모를 매핑하는 기능을 제공합니다.
///
/// 현재 2벌식 표준과 3벌식 390 자판을 지원합니다.
/// 키맵 파일은 특정 JSON 형식을 따라야 합니다.
///
/// # JSON 형식 예시 (2벌식 기준)
/// ```json
/// {
///   "layout": {
///     "upper": {
///       "1st": ["~", "!", "@", "#", "$", "%", "^", "&", "*", "(", ")", "_", "+"],
///       "2nd": ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "{", "}", "|"],
///       "3rd": ["A", "S", "D", "F", "G", "H", "J", "K", "L", ":", "\""],
///       "4th": ["Z", "X", "C", "V", "B", "N", "M", "<", ">", "?"]
///     },
///     "lower": {
///       "1st": ["`", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="],
///       "2nd": ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p", "[", "]", "\\"],
///       "3rd": ["a", "s", "d", "f", "g", "h", "j", "k", "l", ";", "'"],
///       "4th": ["z", "x", "c", "v", "b", "n", "m", ",", ".", "/"]
///     },
///   }
/// }
/// ```
pub struct KeyboardMap;

impl KeyboardMap {
    /// 지정된 영어 및 한국어 키맵 파일을 로드하고, 자판 종류(2벌식/3벌식)에 따라
    /// 영어 키(`char`)를 해당하는 한국어 자모(`JamoEnum`)로 매핑하는 `HashMap`을 생성합니다.
    ///
    /// Shift 키를 누르지 않았을 때(lower)의 매핑을 우선 적용하고,
    /// Shift 키를 눌렀을 때(upper)의 매핑은 lower에 없는 키에 대해서만 추가합니다.
    ///
    /// # Arguments
    /// * `en_keymap_file` - 영어 키 레이아웃을 정의한 JSON 파일 경로.
    /// * `ko_keymap_file` - 한국어 자모 레이아웃을 정의한 JSON 파일 경로.
    /// * `is_3bul` - `true`이면 3벌식(390), `false`이면 2벌식(표준)으로 처리합니다.
    ///
    /// # Returns
    /// 영어 키(`char`)와 한국어 자모(`JamoEnum`)가 매핑된 `HashMap`.
    ///
    /// # Panics
    /// * 키맵 파일 열기 또는 읽기에 실패할 경우 패닉이 발생합니다.
    /// * 키맵 파일의 JSON 파싱에 실패할 경우 패닉이 발생합니다.
    /// * JSON 구조가 예상과 다를 경우(예: `layout`, `lower`, `upper` 키 부재 또는 배열 타입 아님) 패닉이 발생할 수 있습니다.
    #[must_use]
    pub fn create_keyboard_map(
        en_keymap_file: &str,
        ko_keymap_file: &str,
        is_3bul: bool,
    ) -> HashMap<char, JamoEnum> {
        let en_keymap_content = std::fs::read_to_string(en_keymap_file).unwrap_or_else(|e| {
            panic!(
                "Failed to read English keymap file '{en_keymap_file}': {e}"
            )
        });
        let ko_keymap_content = std::fs::read_to_string(ko_keymap_file).unwrap_or_else(|e| {
            panic!(
                "Failed to read Korean keymap file '{ko_keymap_file}': {e}"
            )
        });

        Self::create_keyboard_map_from_str(&en_keymap_content, &ko_keymap_content, is_3bul)
    }

    /// JSON 문자열로부터 키보드 자판 매핑을 생성합니다.
    #[must_use]
    pub fn create_keyboard_map_from_str(
        en_json: &str,
        ko_json: &str,
        is_3bul: bool,
    ) -> HashMap<char, JamoEnum> {
        let en_keymap = Self::parse_keymap(en_json, "English");
        let ko_keymap = Self::parse_keymap(ko_json, "Korean");
        Self::create_keyboard_map_from_values(&en_keymap, &ko_keymap, is_3bul)
    }

    /// 이미 파싱된 `{"layout": {...}}` 문서 두 개로 키보드 자판 매핑을 생성합니다.
    ///
    /// 사용자 프로필(`inherits` 해석 후 `KeyLayout` 을 값으로 옮긴 것)도 같은 경로를 타도록
    /// `create_keyboard_map_from_str` 의 본체를 분리한 것입니다.
    #[must_use]
    pub fn create_keyboard_map_from_values(
        en_keymap: &Value,
        ko_keymap: &Value,
        is_3bul: bool,
    ) -> HashMap<char, JamoEnum> {
        let mut keyboard_map = HashMap::new();

        // 3벌식은 1행부터, 2벌식은 2행부터 사용합니다. (JSON 구조상 행 이름 사용)
        let rows = if is_3bul {
            ["1st", "2nd", "3rd", "4th"]
        } else {
            ["dummy", "2nd", "3rd", "4th"] // 2벌식은 "1st" 행 대신 dummy 값 사용
        };

        // 소문자(Shift 안 누름) 레이아웃 처리
        Self::process_layout_case(
            en_keymap,
            ko_keymap,
            &rows,
            "lower",
            is_3bul,
            &mut keyboard_map,
            false, // 기존 매핑 덮어쓰기 허용 (첫 처리이므로)
        );

        // 대문자(Shift 누름) 레이아웃 처리
        Self::process_layout_case(
            en_keymap,
            ko_keymap,
            &rows,
            "upper",
            is_3bul,
            &mut keyboard_map,
            true, // 이미 소문자 매핑이 존재하면 건너뛰기
        );

        keyboard_map
    }

    /// JSON 키맵 문자열을 파싱합니다.
    fn parse_keymap(json_str: &str, language_name: &str) -> Value {
        serde_json::from_str(json_str)
            .unwrap_or_else(|e| panic!("Failed to parse {language_name} keymap JSON: {e}"))
    }

    /// JSON 키맵 데이터에서 특정 케이스("lower" 또는 "upper")와 행들의 레이아웃을 처리하여
    /// `keyboard_map`에 영어-한국어 자모 매핑을 추가합니다.
    ///
    /// # Arguments
    /// * `en_keymap` - 파싱된 영어 키맵 JSON 데이터.
    /// * `ko_keymap` - 파싱된 한국어 키맵 JSON 데이터.
    /// * `rows` - 처리할 행 이름 슬라이스 (e.g., `["2nd", "3rd", "4th"]`).
    /// * `case` - 처리할 케이스 이름 ("lower" 또는 "upper").
    /// * `is_3bul` - 3벌식 여부.
    /// * `keyboard_map` - 매핑을 추가할 `HashMap`.
    /// * `skip_if_exists` - `true`이면 `keyboard_map`에 이미 해당 영어 키가 존재할 경우 매핑을 건너뛰기
    ///
    /// # Panics
    /// * JSON 구조가 예상과 다를 경우(예: `layout`, `lower`/`upper` 또는 특정 행 키 부재, 배열 타입 아님) 패닉이 발생할 수 있습니다.
    fn process_layout_case(
        en_keymap: &Value,
        ko_keymap: &Value,
        rows: &[&str],
        case: &str,
        is_3bul: bool,
        keyboard_map: &mut HashMap<char, JamoEnum>,
        skip_if_exists: bool,
    ) {
        for &row in rows {
            // 2벌식의 dummy 행은 건너뜁니다.
            if row == "dummy" {
                continue;
            }

            // JSON 구조에서 해당 행의 영어/한국어 키 배열을 가져옵니다.
            // 안마태 등 layout이 비어있는 v3 자판은 해당 행이 없을 수 있음 → skip.
            let en_row = en_keymap["layout"][case][row]
                .as_array()
                .unwrap_or_else(|| panic!("Expected an array for English layout.{case}.{row}"));
            let Some(ko_row) = ko_keymap["layout"][case][row].as_array() else {
                continue; // 안마태 등 v3 자판: layout 비어있으면 이 행 skip.
            };

            // 영어 키와 한국어 키를 순서대로 짝지어 처리합니다.
            for (en_val, ko_val) in en_row.iter().zip(ko_row.iter()) {
                if let (Some(en_str), Some(ko_str)) = (en_val.as_str(), ko_val.as_str()) {
                    // 문자열의 첫 번째 글자만 사용합니다.
                    if let Some(en_char) = en_str.chars().next() {
                        // `skip_if_exists`가 true이고 이미 맵에 키가 존재하면 건너뛰기
                        if skip_if_exists && keyboard_map.contains_key(&en_char) {
                            continue;
                        }

                        // 한국어 문자열을 `JamoEnum`으로 변환합니다.
                        if let Some(ko_char) = ko_str.chars().next() {
                            if let Some(jamo) = Self::char_to_jamo(ko_char, is_3bul) {
                                keyboard_map.insert(en_char, jamo);
                            }
                        } else if let Some(_jamo) = Self::char_to_jamo(' ', is_3bul) {
                            // 빈 문자열 처리 (예: 특수 자모)
                            if let Some(special_char) = ko_str.chars().next() {
                                // 빈 문자열 대신 실제 문자열을 JamoEnum::Special 로 매핑
                                if special_char != ' ' {
                                    keyboard_map.insert(en_char, JamoEnum::Special(special_char));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// 주어진 한국어 문자(`char`)를 대응하는 `JamoEnum` variant로 변환합니다.
    ///
    /// 2벌식과 3벌식 자판에 따라 변환 규칙이 달라집니다.
    /// 3벌식의 경우, 초성, 중성 외에 종성 자모 매핑과 `JamoEnum::Special` 매핑도 처리합니다.
    ///
    /// # Arguments
    /// * `c` - 변환할 한국어 문자 또는 기타 문자.
    /// * `is_3bul` - `true`이면 3벌식 규칙을 적용합니다.
    ///
    /// # Returns
    /// * 변환된 `JamoEnum`을 `Some`으로 감싸 반환합니다.
    /// * 매핑되는 자모가 없거나, 2벌식에서 3벌식 전용 자모가 입력된 경우 `None`을 반환합니다.
    /// * `is_3bul`이 `true`이고 자모가 아닌 문자가 들어오면 `JamoEnum::Special(c)`를 반환합니다.
    pub(crate) fn char_to_jamo(c: char, is_3bul: bool) -> Option<JamoEnum> {
        match c {
            // 초성 (Cho)
            'ㄱ' => Some(JamoEnum::Cho(Cho::G)),
            'ㄲ' => Some(JamoEnum::Cho(Cho::GG)),
            'ㄴ' => Some(JamoEnum::Cho(Cho::N)),
            'ㄷ' => Some(JamoEnum::Cho(Cho::D)),
            'ㄸ' => Some(JamoEnum::Cho(Cho::DD)),
            'ㄹ' => Some(JamoEnum::Cho(Cho::R)),
            'ㅁ' => Some(JamoEnum::Cho(Cho::M)),
            'ㅂ' => Some(JamoEnum::Cho(Cho::B)),
            'ㅃ' => Some(JamoEnum::Cho(Cho::BB)),
            'ㅅ' => Some(JamoEnum::Cho(Cho::S)),
            'ㅆ' => Some(JamoEnum::Cho(Cho::SS)),
            'ㅇ' => Some(JamoEnum::Cho(Cho::E)), // 초성 'ㅇ' (이응)
            'ㅈ' => Some(JamoEnum::Cho(Cho::J)),
            'ㅉ' => Some(JamoEnum::Cho(Cho::JJ)),
            'ㅊ' => Some(JamoEnum::Cho(Cho::C)),
            'ㅋ' => Some(JamoEnum::Cho(Cho::K)),
            'ㅌ' => Some(JamoEnum::Cho(Cho::T)),
            'ㅍ' => Some(JamoEnum::Cho(Cho::P)),
            'ㅎ' => Some(JamoEnum::Cho(Cho::H)),

            // 중성 (Jung)
            'ㅏ' => Some(JamoEnum::Jung(Jung::A)),
            'ㅐ' => Some(JamoEnum::Jung(Jung::AE)),
            'ㅑ' => Some(JamoEnum::Jung(Jung::YA)),
            'ㅒ' => Some(JamoEnum::Jung(Jung::YAE)),
            'ㅓ' => Some(JamoEnum::Jung(Jung::EO)),
            'ㅔ' => Some(JamoEnum::Jung(Jung::E)),
            'ㅕ' => Some(JamoEnum::Jung(Jung::YEO)),
            'ㅖ' => Some(JamoEnum::Jung(Jung::YE)),
            'ㅗ' => Some(JamoEnum::Jung(Jung::O)),
            'ㅘ' => Some(JamoEnum::Jung(Jung::WA)),
            'ㅙ' => Some(JamoEnum::Jung(Jung::WAE)),
            'ㅚ' => Some(JamoEnum::Jung(Jung::OE)),
            'ㅛ' => Some(JamoEnum::Jung(Jung::YO)),
            'ㅜ' => Some(JamoEnum::Jung(Jung::U)),
            'ㅝ' => Some(JamoEnum::Jung(Jung::WEO)),
            'ㅞ' => Some(JamoEnum::Jung(Jung::WE)),
            'ㅟ' => Some(JamoEnum::Jung(Jung::WI)),
            'ㅠ' => Some(JamoEnum::Jung(Jung::YU)),
            'ㅡ' => Some(JamoEnum::Jung(Jung::EU)),
            'ㅢ' => Some(JamoEnum::Jung(Jung::YI)),
            'ㅣ' => Some(JamoEnum::Jung(Jung::I)),

            // 종성 (Jong) - 3벌식 전용 또는 공통
            'ᆨ' if is_3bul => Some(JamoEnum::Jong(Jong::G)),
            'ᆩ' if is_3bul => Some(JamoEnum::Jong(Jong::GG)),
            'ᆪ' if is_3bul => Some(JamoEnum::Jong(Jong::GS)),
            'ᆫ' if is_3bul => Some(JamoEnum::Jong(Jong::N)),
            'ᆬ' if is_3bul => Some(JamoEnum::Jong(Jong::NJ)),
            'ᆭ' if is_3bul => Some(JamoEnum::Jong(Jong::NH)),
            'ᆮ' if is_3bul => Some(JamoEnum::Jong(Jong::D)),
            'ᆯ' if is_3bul => Some(JamoEnum::Jong(Jong::L)),
            'ᆰ' if is_3bul => Some(JamoEnum::Jong(Jong::LG)),
            'ᆱ' if is_3bul => Some(JamoEnum::Jong(Jong::LM)),
            'ᆲ' if is_3bul => Some(JamoEnum::Jong(Jong::LB)),
            'ᆳ' if is_3bul => Some(JamoEnum::Jong(Jong::LS)),
            'ᆴ' if is_3bul => Some(JamoEnum::Jong(Jong::LT)),
            'ᆵ' if is_3bul => Some(JamoEnum::Jong(Jong::LP)),
            'ᆶ' if is_3bul => Some(JamoEnum::Jong(Jong::LH)),
            'ᆷ' if is_3bul => Some(JamoEnum::Jong(Jong::M)),
            'ᆸ' if is_3bul => Some(JamoEnum::Jong(Jong::B)),
            'ᆹ' if is_3bul => Some(JamoEnum::Jong(Jong::BS)),
            'ᆺ' if is_3bul => Some(JamoEnum::Jong(Jong::S)),
            'ᆻ' if is_3bul => Some(JamoEnum::Jong(Jong::SS)),
            'ᆼ' if is_3bul => Some(JamoEnum::Jong(Jong::NG)), // 종성 'ㅇ' (이응)
            'ᆽ' if is_3bul => Some(JamoEnum::Jong(Jong::J)),
            'ᆾ' if is_3bul => Some(JamoEnum::Jong(Jong::C)),
            'ᆿ' if is_3bul => Some(JamoEnum::Jong(Jong::K)),
            'ᇀ' if is_3bul => Some(JamoEnum::Jong(Jong::T)),
            'ᇁ' if is_3bul => Some(JamoEnum::Jong(Jong::P)),
            'ᇂ' if is_3bul => Some(JamoEnum::Jong(Jong::H)),

            // 기타 특수 문자 또는 3벌식 전용 (자모 아님)
            other => {
                if is_3bul {
                    // 3벌식이고 위에서 매칭되지 않은 모든 문자는 Special로 처리
                    // 단, Null 문자는 제외 (빈 문자열 처리용)
                    if other != ' ' && other != ' ' {
                        Some(JamoEnum::Special(other))
                    } else {
                        None // Null 문자는 매핑하지 않음
                    }
                } else {
                    // 2벌식에서는 초성/중성 외에는 매핑하지 않음
                    None
                }
            }
        }
    }
}

// ============================================================================
// 영어 키보드 레이아웃 매핑
// ============================================================================

use crate::keycode::KeyCode;

/// 물리적 키 위치를 JSON 키맵의 행(row)과 인덱스(index)로 매핑합니다.
///
/// JSON 키맵 파일 구조:
/// - 1st: 숫자행 (`` ` ``, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, -, =, \)
/// - 2nd: 상단 알파벳행 (Q, W, E, R, T, Y, U, I, O, P, [, ])
/// - 3rd: 중간 알파벳행 (A, S, D, F, G, H, J, K, L, ;, ')
/// - 4th: 하단 알파벳행 (Z, X, C, V, B, N, M, ,, ., /)
const KEYCODE_ROW_INDEX: &[(KeyCode, &str, usize)] = &[
    // 1st row (숫자행)
    (KeyCode::Backquote, "1st", 0),
    (KeyCode::Num1, "1st", 1),
    (KeyCode::Num2, "1st", 2),
    (KeyCode::Num3, "1st", 3),
    (KeyCode::Num4, "1st", 4),
    (KeyCode::Num5, "1st", 5),
    (KeyCode::Num6, "1st", 6),
    (KeyCode::Num7, "1st", 7),
    (KeyCode::Num8, "1st", 8),
    (KeyCode::Num9, "1st", 9),
    (KeyCode::Num0, "1st", 10),
    (KeyCode::Minus, "1st", 11),
    (KeyCode::Equal, "1st", 12),
    (KeyCode::Backslash, "1st", 13),
    // 2nd row (상단 알파벳행)
    (KeyCode::Q, "2nd", 0),
    (KeyCode::W, "2nd", 1),
    (KeyCode::E, "2nd", 2),
    (KeyCode::R, "2nd", 3),
    (KeyCode::T, "2nd", 4),
    (KeyCode::Y, "2nd", 5),
    (KeyCode::U, "2nd", 6),
    (KeyCode::I, "2nd", 7),
    (KeyCode::O, "2nd", 8),
    (KeyCode::P, "2nd", 9),
    (KeyCode::BracketLeft, "2nd", 10),
    (KeyCode::BracketRight, "2nd", 11),
    // 3rd row (중간 알파벳행 - Home row)
    (KeyCode::A, "3rd", 0),
    (KeyCode::S, "3rd", 1),
    (KeyCode::D, "3rd", 2),
    (KeyCode::F, "3rd", 3),
    (KeyCode::G, "3rd", 4),
    (KeyCode::H, "3rd", 5),
    (KeyCode::J, "3rd", 6),
    (KeyCode::K, "3rd", 7),
    (KeyCode::L, "3rd", 8),
    (KeyCode::Semicolon, "3rd", 9),
    (KeyCode::Quote, "3rd", 10),
    // 4th row (하단 알파벳행)
    (KeyCode::Z, "4th", 0),
    (KeyCode::X, "4th", 1),
    (KeyCode::C, "4th", 2),
    (KeyCode::V, "4th", 3),
    (KeyCode::B, "4th", 4),
    (KeyCode::N, "4th", 5),
    (KeyCode::M, "4th", 6),
    (KeyCode::Comma, "4th", 7),
    (KeyCode::Period, "4th", 8),
    (KeyCode::Slash, "4th", 9),
];

/// 영어 키보드 레이아웃 맵
///
/// JSON 키맵 파일에서 파싱하여 물리적 키 위치(KeyCode)와 해당 문자를 매핑합니다.
/// 이를 통해 QWERTY, Dvorak, Colemak 등 다양한 레이아웃을 동적으로 지원할 수 있습니다.
#[derive(Debug, Clone)]
pub struct EnglishKeymap {
    /// lower case 매핑 (`KeyCode` → char)
    lower_map: HashMap<KeyCode, char>,
    /// upper case 매핑 (Shift 누름, `KeyCode` → char)
    upper_map: HashMap<KeyCode, char>,
}

impl EnglishKeymap {
    /// JSON 문자열에서 영문 키맵을 생성합니다.
    ///
    /// # Arguments
    ///
    /// * `json_str` - 키맵 JSON 문자열 (`en_qwerty.json`, `en_dvorak.json` 등)
    ///
    /// # Returns
    ///
    /// 파싱된 `EnglishKeymap`
    ///
    /// # Panics
    ///
    /// `json_str` 가 JSON 으로 읽히지 않으면 멈춘다. 내장 키맵 JSON 만 넘긴다.
    #[must_use]
    pub fn from_json(json_str: &str) -> Self {
        let keymap: Value =
            serde_json::from_str(json_str).expect("Failed to parse English keymap JSON");

        let mut lower_map = HashMap::new();
        let mut upper_map = HashMap::new();

        for &(keycode, row, index) in KEYCODE_ROW_INDEX {
            // lower case
            if let Some(chars) = keymap["layout"]["lower"][row].as_array() {
                if let Some(char_val) = chars.get(index) {
                    if let Some(s) = char_val.as_str() {
                        if let Some(c) = s.chars().next() {
                            lower_map.insert(keycode, c);
                        }
                    }
                }
            }

            // upper case
            if let Some(chars) = keymap["layout"]["upper"][row].as_array() {
                if let Some(char_val) = chars.get(index) {
                    if let Some(s) = char_val.as_str() {
                        if let Some(c) = s.chars().next() {
                            upper_map.insert(keycode, c);
                        }
                    }
                }
            }
        }

        Self {
            lower_map,
            upper_map,
        }
    }

    /// `KeyCode`에 해당하는 문자를 반환합니다.
    ///
    /// # Arguments
    ///
    /// * `keycode` - 물리적 키 코드
    /// * `shifted` - Shift 키 눌림 여부
    ///
    /// # Returns
    ///
    /// 해당 키의 문자, 매핑이 없으면 `None`
    #[must_use]
    pub fn get_char(&self, keycode: KeyCode, shifted: bool) -> Option<char> {
        if shifted {
            self.upper_map.get(&keycode).copied()
        } else {
            self.lower_map.get(&keycode).copied()
        }
    }

    /// Space 키는 별도 처리 (레이아웃 무관)
    #[must_use]
    pub fn get_space() -> char {
        ' '
    }
}

impl Default for EnglishKeymap {
    fn default() -> Self {
        // 기본값으로 QWERTY 사용
        Self::from_json(crate::keystroke::get_keymap_json("en_qwerty"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystroke::get_keymap_json;

    // === 키보드 맵 생성 테스트 ===

    #[test]
    fn test_2bul_keyboard_map_creation() {
        let en_json = get_keymap_json("en_qwerty");
        let ko_json = get_keymap_json("2bul");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, false);

        // r → ㄱ (초성)
        assert!(matches!(map.get(&'r'), Some(JamoEnum::Cho(Cho::G))));
        // k → ㅏ (중성)
        assert!(matches!(map.get(&'k'), Some(JamoEnum::Jung(Jung::A))));
        // s → ㄴ (초성)
        assert!(matches!(map.get(&'s'), Some(JamoEnum::Cho(Cho::N))));
    }

    #[allow(clippy::similar_names, reason = "jung·jong 은 한글 중성·종성의 표준 용어라 바꾸지 않는다")]
    #[test]
    fn test_3bul390_keyboard_map_creation() {
        let en_json = get_keymap_json("en_qwerty");
        let ko_json = get_keymap_json("3bul390");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, true);

        // 3벌식은 종성 키가 별도로 존재해야 함
        assert!(!map.is_empty());
        // 초성과 종성 모두 존재 확인
        let has_cho = map.values().any(|v| matches!(v, JamoEnum::Cho(_)));
        let has_jung = map.values().any(|v| matches!(v, JamoEnum::Jung(_)));
        let has_jong = map.values().any(|v| matches!(v, JamoEnum::Jong(_)));
        assert!(has_cho, "3벌식 맵에 초성이 없음");
        assert!(has_jung, "3벌식 맵에 중성이 없음");
        assert!(has_jong, "3벌식 맵에 종성이 없음");
    }

    #[test]
    fn test_3bul391_keyboard_map_creation() {
        let en_json = get_keymap_json("en_qwerty");
        let ko_json = get_keymap_json("3bul391");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, true);
        assert!(!map.is_empty());
    }

    #[test]
    fn test_3bul_noshift_keyboard_map_creation() {
        let en_json = get_keymap_json("en_qwerty");
        let ko_json = get_keymap_json("3bul_noshift");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, true);
        assert!(!map.is_empty());
    }

    // === 영문 레이아웃 키맵 테스트 ===

    #[test]
    fn test_english_keymap_qwerty() {
        let keymap = EnglishKeymap::from_json(get_keymap_json("en_qwerty"));
        assert_eq!(keymap.get_char(KeyCode::Q, false), Some('q'));
        assert_eq!(keymap.get_char(KeyCode::Q, true), Some('Q'));
        assert_eq!(keymap.get_char(KeyCode::A, false), Some('a'));
        assert_eq!(keymap.get_char(KeyCode::Z, false), Some('z'));
    }

    #[test]
    fn test_english_keymap_dvorak() {
        let keymap = EnglishKeymap::from_json(get_keymap_json("en_dvorak"));
        // Dvorak: Q 위치 → ', W 위치 → ,
        assert_eq!(keymap.get_char(KeyCode::Q, false), Some('\''));
        assert_eq!(keymap.get_char(KeyCode::W, false), Some(','));
        // Dvorak: S 위치 → o, D 위치 → e
        assert_eq!(keymap.get_char(KeyCode::S, false), Some('o'));
        assert_eq!(keymap.get_char(KeyCode::D, false), Some('e'));
    }

    #[test]
    fn test_english_keymap_colemak() {
        let keymap = EnglishKeymap::from_json(get_keymap_json("en_colemak"));
        // Colemak: E 위치 → f, R 위치 → p
        assert_eq!(keymap.get_char(KeyCode::E, false), Some('f'));
        assert_eq!(keymap.get_char(KeyCode::R, false), Some('p'));
    }

    #[test]
    fn test_english_keymap_colemak_dh() {
        let keymap = EnglishKeymap::from_json(get_keymap_json("en_colemak_dh"));
        assert!(!keymap.lower_map.is_empty());
        assert!(!keymap.upper_map.is_empty());
    }

    #[test]
    fn test_english_keymap_workman() {
        let keymap = EnglishKeymap::from_json(get_keymap_json("en_workman"));
        assert!(!keymap.lower_map.is_empty());
        assert!(!keymap.upper_map.is_empty());
    }

    #[test]
    fn test_english_keymap_unknown_key() {
        let keymap = EnglishKeymap::default();
        // 매핑에 없는 키
        assert_eq!(keymap.get_char(KeyCode::Unknown, false), None);
    }

    // === 비-QWERTY 영문 레이아웃 + 한글 키맵 테스트 ===

    #[test]
    fn test_dvorak_with_2bul() {
        let en_json = get_keymap_json("en_dvorak");
        let ko_json = get_keymap_json("2bul");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, false);

        // Dvorak에서도 한글 매핑이 생성되어야 함
        assert!(!map.is_empty());
        let has_cho = map.values().any(|v| matches!(v, JamoEnum::Cho(_)));
        let has_jung = map.values().any(|v| matches!(v, JamoEnum::Jung(_)));
        assert!(has_cho);
        assert!(has_jung);
    }

    #[test]
    fn test_colemak_with_2bul() {
        let en_json = get_keymap_json("en_colemak");
        let ko_json = get_keymap_json("2bul");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, false);
        assert!(!map.is_empty());
    }

    #[test]
    fn test_workman_with_2bul() {
        let en_json = get_keymap_json("en_workman");
        let ko_json = get_keymap_json("2bul");
        let map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, false);
        assert!(!map.is_empty());
    }

    // === char_to_jamo 변환 테스트 ===

    #[test]
    fn test_char_to_jamo_cho() {
        assert_eq!(
            KeyboardMap::char_to_jamo('ㄱ', false),
            Some(JamoEnum::Cho(Cho::G))
        );
        assert_eq!(
            KeyboardMap::char_to_jamo('ㅎ', false),
            Some(JamoEnum::Cho(Cho::H))
        );
    }

    #[test]
    fn test_char_to_jamo_jung() {
        assert_eq!(
            KeyboardMap::char_to_jamo('ㅏ', false),
            Some(JamoEnum::Jung(Jung::A))
        );
        assert_eq!(
            KeyboardMap::char_to_jamo('ㅣ', false),
            Some(JamoEnum::Jung(Jung::I))
        );
    }

    #[test]
    fn test_char_to_jamo_jong_3bul() {
        assert_eq!(
            KeyboardMap::char_to_jamo('ᆨ', true),
            Some(JamoEnum::Jong(Jong::G))
        );
        // 2벌식에서는 종성 변환 안됨
        assert_eq!(KeyboardMap::char_to_jamo('ᆨ', false), None);
    }

    #[test]
    fn test_char_to_jamo_special_3bul() {
        // 3벌식에서 자모 아닌 문자 → Special
        assert_eq!(
            KeyboardMap::char_to_jamo('!', true),
            Some(JamoEnum::Special('!'))
        );
        // 2벌식에서는 None
        assert_eq!(KeyboardMap::char_to_jamo('!', false), None);
    }

    #[test]
    fn test_char_to_jamo_space() {
        // Space는 매핑하지 않음
        assert_eq!(KeyboardMap::char_to_jamo(' ', false), None);
        assert_eq!(KeyboardMap::char_to_jamo(' ', true), None);
    }

    // === EnglishKeymap default 테스트 ===

    #[test]
    fn test_english_keymap_default_is_qwerty() {
        let default_keymap = EnglishKeymap::default();
        let qwerty_keymap = EnglishKeymap::from_json(get_keymap_json("en_qwerty"));

        // 같은 결과를 반환해야 함
        assert_eq!(
            default_keymap.get_char(KeyCode::A, false),
            qwerty_keymap.get_char(KeyCode::A, false)
        );
    }
}
