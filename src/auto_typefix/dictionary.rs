//! 한글 음절 카운트 + 영어 사전 조회

use super::DICTIONARY;

/// 한글 텍스트에서 음절 수 카운트
///
/// 초성+중성 이상이면 1음절로 카운트:
/// - 완성형 음절 (U+AC00~U+D7A3): 항상 1음절
/// - 호환 자모 중 모음 (ㅏ~ㅣ): preedit에서 초+중 조합 진행 중일 수 있으나
///   독립 모음은 카운트하지 않음
/// - 독립 자음 (ㄱ~ㅎ): 카운트하지 않음
#[must_use]
pub fn count_korean_syllables(text: &str) -> usize {
    let mut count = 0;
    for c in text.chars() {
        if ('\u{AC00}'..='\u{D7A3}').contains(&c) {
            // 완성형 음절: 항상 초+중 이상
            count += 1;
        }
        // 독립 자모(ㄱ~ㅎ, ㅏ~ㅣ)는 카운트하지 않음
        // eng_to_kor 결과에서 preedit 잔여물은 독립 자모로 나옴
    }
    count
}

/// 영어 사전에 단어가 있는지 확인 (외부 사용)
pub fn dictionary_contains(word: &str) -> bool {
    DICTIONARY.contains(word)
}

/// 정렬된 영어 사전(접두 질의용). 처음 쓸 때 한 번 만든다 — 접두 집합을 따로 만들면 수십 MB 라
/// 단어 목록 슬라이스만 정렬해 이진 탐색한다.
static SORTED_WORDS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    let mut v: Vec<&'static str> = DICTIONARY.iter().copied().collect();
    v.sort_unstable();
    v
});

/// `lower` 가 영어 사전 단어의 **진짜 앞부분**(그 단어보다 짧음)인지.
///
/// 순방향 ATF 가 영어 단어를 치는 도중("auth" → 한글 "며쇼")에 끼어들지 않게 하는 데 쓴다 —
/// 아직 끝나지 않은 영어 단어와 한글 오타를 구별할 수 없는 동안은 기다린다.
/// 사전 단어와 똑같은 경우는 여기 포함하지 않는다(그건 `DICTIONARY.contains` 가 따로 본다).
pub(crate) fn is_english_word_prefix(lower: &str) -> bool {
    if lower.is_empty() {
        return false;
    }
    let words = &*SORTED_WORDS;
    let start = words.partition_point(|w| *w < lower);
    words[start..]
        .iter()
        .take_while(|w| w.starts_with(lower))
        .any(|w| w.len() > lower.len())
}
