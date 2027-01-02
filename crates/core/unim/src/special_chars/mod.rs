//! 초성 기반 특수문자 매핑 모듈
//!
//! Windows 한글 IME의 초성+한자키 특수문자 입력 기능과 동일한 매핑을 제공합니다.
//! 한글 초성(ㄱ~ㅎ)에 대응하는 특수문자 세트를 정의하고 검색합니다.

mod data;

use data::SPECIAL_CHAR_TABLE;

/// 초성 특수문자 항목
#[derive(Clone, Debug)]
pub struct SpecialCharEntry {
    /// 초성 문자 (예: 'ㄱ')
    pub choseong: char,
    /// 카테고리명 (예: "특수기호")
    pub category: &'static str,
    /// 특수문자 목록
    pub characters: &'static [char],
}

/// 주어진 문자가 한글 초성(자음)인지 판별합니다.
#[must_use]
pub fn is_choseong(ch: char) -> bool {
    // 한글 호환 자모 자음 범위: ㄱ(U+3131) ~ ㅎ(U+314E)
    ('\u{3131}'..='\u{314E}').contains(&ch)
}

/// 초성 문자로 특수문자 항목을 검색합니다.
///
/// # 인자
///
/// * `ch` - 검색할 초성 문자 (예: 'ㄱ')
///
/// # 반환
///
/// 해당 초성의 특수문자 항목. 매핑이 없으면 None.
#[must_use]
pub fn search_by_choseong(ch: char) -> Option<&'static SpecialCharEntry> {
    SPECIAL_CHAR_TABLE.iter().find(|entry| entry.choseong == ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_choseong_mapped() {
        // 14개 기본 초성 모두 매핑 확인
        let choseongs = [
            'ㄱ', 'ㄴ', 'ㄷ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅅ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
        ];
        for ch in choseongs {
            let result = search_by_choseong(ch);
            assert!(result.is_some(), "'{ch}' 매핑이 없음");
            assert!(
                !result.unwrap().characters.is_empty(),
                "'{ch}' 문자 목록이 비어 있음"
            );
        }
    }

    /// 쌍자음 표는 한글 윈도우와 같은 자리다. ㅉ 은 정해진 표가 없다.
    #[test]
    fn double_consonants_open_foreign_letters() {
        for (ch, first, last, count) in [
            ('ㄲ', 'Æ', 'ŉ', 27),
            ('ㄸ', 'ぁ', 'ん', 83),
            ('ㅃ', 'ァ', 'ヶ', 86),
            ('ㅆ', 'А', 'я', 66),
        ] {
            let chars = search_by_choseong(ch).unwrap().characters;
            assert_eq!(chars.first(), Some(&first), "{ch}");
            assert_eq!(chars.last(), Some(&last), "{ch}");
            assert_eq!(chars.len(), count, "{ch}");
        }
        assert!(search_by_choseong('ㅉ').is_none());
    }

    #[test]
    fn no_symbol_is_listed_twice_in_one_table() {
        for entry in SPECIAL_CHAR_TABLE {
            let unique: std::collections::HashSet<_> = entry.characters.iter().collect();
            assert_eq!(unique.len(), entry.characters.len(), "{}", entry.choseong);
        }
    }

    #[test]
    fn test_is_choseong() {
        // 기본 자음
        assert!(is_choseong('ㄱ'));
        assert!(is_choseong('ㅎ'));
        assert!(is_choseong('ㄴ'));

        // 쌍자음
        assert!(is_choseong('ㄲ'));
        assert!(is_choseong('ㄸ'));
        assert!(is_choseong('ㅃ'));
        assert!(is_choseong('ㅆ'));
        assert!(is_choseong('ㅉ'));

        // 비-자음
        assert!(!is_choseong('가'));
        assert!(!is_choseong('a'));
        assert!(!is_choseong('ㅏ')); // 모음
    }
}
