//! 인식 결과 후처리 — 공백 정리와 지어낸 문장 거르기(알려진 문장 통째·이상한 결과).

/// 앞뒤 공백을 지우고 안쪽 연속 공백을 하나로 줄인다.
pub fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 문장부호 처리([`Punctuation`](crate::Punctuation)). 지어낸 문장 거르기가 끝난 글에 쓴다.
/// - `StripEnd`: 끝의 마침표·물음표·느낌표(`. ? ! 。 ？ ！ …`)를 지운다. 끝의 닫는 따옴표·괄호는 남기고 그 앞의
///   부호를 지운다(`그래요."` → `그래요"`).
/// - `StripAll`: 위 부호와 쉼표(`, 、 ，`)를 다 지운다. 숫자 사이의 `.`·`,`(`3.5`, `3,000`)는 남긴다. 지운 부호가
///   한글·로마자 두 낱말을 띄어쓰기 없이 잇고 있었으면 그 자리를 한 칸 띄운다(`그래서...그렇게` → `그래서 그렇게`).
///   공백이 겹치면 하나로 줄인다.
pub fn apply_punctuation(text: &str, mode: crate::Punctuation) -> String {
    use crate::Punctuation;
    const END: &[char] = &['.', '?', '!', '。', '？', '！', '…'];
    const MID: &[char] = &[',', '、', '，'];
    const CLOSE: &[char] = &['"', '\'', '”', '’', ')', ']', '」', '』', '）'];
    let wordy = |c: char| c.is_alphanumeric() && (c.is_ascii() || ('\u{AC00}'..='\u{D7A3}').contains(&c) || ('\u{3131}'..='\u{318E}').contains(&c));
    match mode {
        Punctuation::Keep => text.to_string(),
        Punctuation::StripEnd => {
            let t = text.trim_end();
            let body = t.trim_end_matches(CLOSE);
            let tail = &t[body.len()..];
            format!("{}{tail}", body.trim_end_matches(END).trim_end())
        }
        Punctuation::StripAll => {
            let cs: Vec<char> = text.chars().collect();
            let mut out = String::with_capacity(text.len());
            let mut i = 0;
            while i < cs.len() {
                let c = cs[i];
                let in_number = matches!(c, '.' | ',')
                    && i > 0
                    && cs[i - 1].is_ascii_digit()
                    && cs.get(i + 1).is_some_and(|n| n.is_ascii_digit());
                if (END.contains(&c) || MID.contains(&c)) && !in_number {
                    // 이어진 부호 묶음을 한 번에 건너뛴다.
                    let start = i;
                    while i < cs.len() && (END.contains(&cs[i]) || MID.contains(&cs[i])) {
                        i += 1;
                    }
                    let before = start.checked_sub(1).map(|j| cs[j]);
                    let after = cs.get(i).copied();
                    if before.is_some_and(wordy) && after.is_some_and(wordy) {
                        out.push(' ');
                    }
                    continue;
                }
                out.push(c);
                i += 1;
            }
            clean(&out)
        }
    }
}

/// 인식 모델이 무음·잡음에서 자주 지어내는 문장(한국어 학습 데이터의 방송 자막 흔적).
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

/// 결과가 지어낸 글로 **보이는** 까닭. 아니면 `None`.
///
/// 잘못 버리면 기현님이 다시 말해야 하므로, 확실한 신호만 본다(2026-11-27 실측 환각에서 뽑음).
/// - 한글·라틴 말고 다른 글자(가나·한자·키릴 등)가 섞임 — 언어를 한국어로 고정했으니 나올 까닭이 없다.
/// - 같은 어절이 다섯 번 넘게 잇달아 나옴 — 디코더가 한 자리에서 맴돈 것.
///
/// 라틴 글자 비율·말 빠르기는 보지 않는다 — 기술 용어("git push origin main")를 말로 넣는다.
pub fn suspicion(text: &str) -> Option<&'static str> {
    if text.chars().any(|c| c.is_alphabetic() && !is_hangul(c) && (c as u32) > 0x024F) {
        return Some("다른 나라 글자가 섞임");
    }

    let mut run = 1;
    let mut prev = None;
    for w in text.split_whitespace().map(norm) {
        if w.is_empty() {
            continue;
        }
        if prev.as_ref() == Some(&w) {
            run += 1;
            if run > 5 {
                return Some("같은 말이 되풀이됨");
            }
        } else {
            run = 1;
            prev = Some(w);
        }
    }
    None
}

/// 한글 음절·자모.
fn is_hangul(c: char) -> bool {
    matches!(c as u32, 0xAC00..=0xD7A3 | 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xD7B0..=0xD7FF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_modes() {
        use crate::Punctuation::*;
        let t = "오늘 회의는 오후 3.5시, 3,000원입니다. 정말요?";
        assert_eq!(apply_punctuation(t, Keep), t);
        assert_eq!(apply_punctuation(t, StripEnd), "오늘 회의는 오후 3.5시, 3,000원입니다. 정말요");
        assert_eq!(apply_punctuation(t, StripAll), "오늘 회의는 오후 3.5시 3,000원입니다 정말요");
        assert_eq!(apply_punctuation("다 됐다...!  ", StripEnd), "다 됐다");
        assert_eq!(apply_punctuation("끝。", StripAll), "끝");
        assert_eq!(apply_punctuation("[웃음] 그래, 가자 .", StripAll), "[웃음] 그래 가자");
        assert_eq!(apply_punctuation("", StripAll), "");
        assert_eq!(apply_punctuation("?", StripEnd), "");
        // 닫는 따옴표·괄호 앞의 부호
        assert_eq!(apply_punctuation("그래요.\"", StripEnd), "그래요\"");
        assert_eq!(apply_punctuation("(좋아요.)", StripEnd), "(좋아요)");
        // 낱말을 이어 붙이지 않는다. 한자·가나 사이는 띄우지 않는다.
        assert_eq!(apply_punctuation("그래서...그렇게", StripAll), "그래서 그렇게");
        assert_eq!(apply_punctuation("yes,no", StripAll), "yes no");
        assert_eq!(apply_punctuation("好，的", StripAll), "好的");
    }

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

    #[test]
    fn foreign_script_is_suspicious() {
        assert!(suspicion("오늘은 날씨가 좋습니다 ありがとう").is_some());
        assert!(suspicion("회의는 내일입니다 Привет").is_some());
        assert!(suspicion("문서를 보내 드립니다 東京").is_some());
    }

    #[test]
    fn repetition_is_suspicious() {
        assert!(suspicion("네 그래서 그래서 그래서 그래서 그래서 그래서").is_some());
    }

    #[test]
    fn ordinary_dictation_is_not_suspicious() {
        for s in [
            "오늘 회의는 세 시에 시작합니다.",
            "git push origin main 해 주세요",
            "UNIM 을 Wayland 와 GNOME 에서 시험했어요",
            "사과, 배, 감을 샀어요",
            "가치이룸, 파워싸커 행사 안내",
            "café 에서 만나요",
            "네 네 네",
            "",
        ] {
            assert_eq!(suspicion(s), None, "{s}");
        }
    }
}
