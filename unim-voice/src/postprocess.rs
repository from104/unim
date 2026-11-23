//! 인식 결과 후처리 — 공백 정리와 지어낸 문장 거르기.

/// 앞뒤 공백을 지우고 안쪽 연속 공백을 하나로 줄인다.
pub fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// whisper 가 무음·잡음에서 자주 지어내는 문장(한국어 학습 데이터의 방송 자막 흔적).
/// 결과 **전체**가 이 중 하나와 같을 때만 버린다 — 문장 일부로 말한 경우는 살린다.
const HALLUCINATIONS: &[&str] = &[
    "시청해주셔서감사합니다",
    "시청해주셔서고맙습니다",
    "봐주셔서감사합니다",
    "감사합니다",
    "구독과좋아요부탁드립니다",
    "구독과좋아요알림설정부탁드립니다",
    "다음영상에서만나요",
    "자막제공및자막편집",
    "한글자막by한효정",
    "mbc뉴스이덕영입니다",
    "mbc뉴스김성현입니다",
    "kbs뉴스",
    "thankyouforwatching",
    "thanksforwatching",
];

/// 비교용 정규화 — 공백·문장부호를 빼고 소문자로.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 결과가 통째로 지어낸 문장인가.
///
/// "감사합니다" 한마디는 실제로 말할 수도 있지만, 무음 구간 환각 1순위라 단독이면 버린다.
/// 짧은 실제 발화가 사라지는 비용보다 엉뚱한 문장이 대화방에 들어가는 비용이 크다.
pub fn is_hallucination(text: &str) -> bool {
    let n = norm(text);
    n.is_empty() || HALLUCINATIONS.contains(&n.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_trims_and_collapses() {
        assert_eq!(clean("  안녕   하세요 \n"), "안녕 하세요");
        assert_eq!(clean(""), "");
    }

    #[test]
    fn known_hallucinations_are_dropped() {
        assert!(is_hallucination("시청해 주셔서 감사합니다."));
        assert!(is_hallucination(" 구독과 좋아요 부탁드립니다! "));
        assert!(is_hallucination("Thank you for watching."));
        assert!(is_hallucination("..."));
        assert!(is_hallucination(""));
    }

    #[test]
    fn real_sentences_survive() {
        assert!(!is_hallucination("오늘 회의에 와 주셔서 감사합니다."));
        assert!(!is_hallucination("시청해 주셔서 감사합니다라고 말했다"));
        assert!(!is_hallucination("네"));
    }
}
