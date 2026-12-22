//! 인식 결과 후처리 — 공백 정리와 지어낸 문장 거르기(알려진 문장 통째·이상한 결과).

/// 앞뒤 공백을 지우고 안쪽 연속 공백을 하나로 줄인다.
#[must_use]
pub fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 문장부호 처리([`Punctuation`](crate::Punctuation)). 지어낸 문장 거르기가 끝난 글에 쓴다.
/// - `StripEnd`: 끝의 마침표·물음표·느낌표(`. ? ! 。 ？ ！ …`)를 지운다. 끝의 닫는 따옴표·괄호는 남기고 그 앞의
///   부호를 지운다(`그래요."` → `그래요"`).
/// - `StripAll`: 위 부호와 쉼표(`, 、 ，`)를 다 지운다. 숫자 사이의 `.`·`,`(`3.5`, `3,000`)는 남긴다. 지운 부호가
///   한글·로마자 두 낱말을 띄어쓰기 없이 잇고 있었으면 그 자리를 한 칸 띄운다(`그래서...그렇게` → `그래서 그렇게`).
///   공백이 겹치면 하나로 줄인다.
#[must_use]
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
                    && cs.get(i + 1).is_some_and(char::is_ascii_digit);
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

/// 지어낸 문장을 얼마나 버릴까.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HallucinationRules {
    /// 받아쓰기(UNIM 음성 입력). 목록 전부를 버린다 — "감사합니다" 단독도.
    #[default]
    Dictation,
    /// 회의록·녹취. 방송 자막 흔적만 버린다. "감사합니다" 단독은 실제 발화일 때가 많아 남긴다.
    Transcript,
}

/// 녹취에서도 실제로 자주 말하는 짧은 인사 — [`HallucinationRules::Transcript`] 는 버리지 않는다.
const SPOKEN_ALONE: &[&str] = &["감사합니다"];

/// 결과가 통째로 지어낸 문장인가(받아쓰기 규칙).
///
/// "감사합니다" 한마디는 실제로 말할 수도 있지만, 무음 구간 환각 1순위라 단독이면 버린다.
/// 짧은 실제 발화가 사라지는 비용보다 엉뚱한 문장이 대화방에 들어가는 비용이 크다.
#[must_use]
pub fn is_hallucination(text: &str) -> bool {
    is_hallucination_with(text, HallucinationRules::Dictation)
}

/// 결과가 통째로 지어낸 문장인가. 빈 결과는 규칙과 상관없이 버린다.
#[must_use]
pub fn is_hallucination_with(text: &str, rules: HallucinationRules) -> bool {
    let n = norm(text);
    if n.is_empty() {
        return true;
    }
    match rules {
        HallucinationRules::Dictation => HALLUCINATIONS.contains(&n.as_str()),
        HallucinationRules::Transcript => HALLUCINATIONS.contains(&n.as_str()) && !SPOKEN_ALONE.contains(&n.as_str()),
    }
}

/// 한국어 결과가 지어낸 글로 **보이는** 까닭. 아니면 `None`. [`suspicion_for`] 의 `"ko"`.
#[must_use]
pub fn suspicion(text: &str) -> Option<&'static str> {
    suspicion_for(text, "ko")
}

/// 결과가 지어낸 글로 **보이는** 까닭. 아니면 `None`. `lang` 은 받아쓴 언어(ISO 639-1)다.
///
/// 잘못 버리면 다시 말해야 하므로, 확실한 신호만 본다(2026-11-27 실측 환각에서 뽑음).
/// - 그 언어가 쓰는 글자와 라틴 말고 다른 글자가 섞임 — 언어를 정해 받아썼으니 나올 까닭이 없다.
///   한국어는 한글, 일본어는 가나·한자, 중국어는 한자를 본다. 글자 범위를 모르는 언어는 보지 않는다.
/// - 같은 어절이 다섯 번 넘게 잇달아 나옴 — 디코더가 한 자리에서 맴돈 것.
///
/// 라틴 글자 비율·말 빠르기는 보지 않는다 — 기술 용어("git push origin main")를 말로 넣는다.
pub fn suspicion_for(text: &str, lang: &str) -> Option<&'static str> {
    if let Some(allowed) = script_of(lang) {
        if text.chars().any(|c| c.is_alphabetic() && !is_latin(c) && !allowed(c)) {
            return Some("다른 나라 글자가 섞임");
        }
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

/// 언어가 쓰는 글자(라틴 밖). 라틴 글자로만 쓰는 언어는 라틴 밖 글자를 하나도 허용하지 않는다.
fn script_of(lang: &str) -> Option<fn(char) -> bool> {
    let lang = lang.split(['-', '_']).next().unwrap_or(lang).to_ascii_lowercase();
    Some(match lang.as_str() {
        "ko" => is_hangul,
        "ja" => |c| is_kana(c) || is_han(c),
        "zh" | "yue" => |c| is_han(c) || matches!(c as u32, 0x3100..=0x312F | 0x31A0..=0x31BF),
        "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "ky" | "mn" | "tg" => is_cyrillic,
        "el" => |c| matches!(c as u32, 0x0370..=0x03FF | 0x1F00..=0x1FFF),
        "ar" | "fa" | "ur" | "ps" => |c| matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF),
        "he" | "yi" => |c| matches!(c as u32, 0x0590..=0x05FF | 0xFB1D..=0xFB4F),
        "hi" | "mr" | "ne" | "sa" => |c| matches!(c as u32, 0x0900..=0x097F),
        "th" => |c| matches!(c as u32, 0x0E00..=0x0E7F),
        "en" | "fr" | "de" | "es" | "it" | "pt" | "nl" | "pl" | "cs" | "sk" | "sl" | "hr" | "ro" | "hu" | "sv" | "da"
        | "no" | "nb" | "nn" | "fi" | "et" | "lv" | "lt" | "tr" | "id" | "ms" | "vi" | "ca" | "eu" | "gl" | "af"
        | "sw" | "tl" | "is" | "ga" | "cy" | "sq" | "az" | "uz" => |_| false,
        _ => return None,
    })
}

/// 라틴 글자(기본·확장 A/B·IPA·확장 추가 — 베트남어 성조 글자 포함).
fn is_latin(c: char) -> bool {
    matches!(c as u32, 0..=0x024F | 0x1E00..=0x1EFF)
}

/// 한글 음절·자모.
fn is_hangul(c: char) -> bool {
    matches!(c as u32, 0xAC00..=0xD7A3 | 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xD7B0..=0xD7FF)
}

/// 히라가나·가타카나(반각 포함)·장음 부호.
fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F)
}

/// 한자(CJK 통합·확장·호환).
fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF | 0x3005 | 0x3007)
}

fn is_cyrillic(c: char) -> bool {
    matches!(c as u32, 0x0400..=0x052F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F)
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

    #[test]
    fn transcript_rules_keep_spoken_thanks() {
        assert!(is_hallucination("감사합니다."));
        assert!(!is_hallucination_with("감사합니다.", HallucinationRules::Transcript));
        assert!(is_hallucination_with("시청해 주셔서 감사합니다!", HallucinationRules::Transcript));
        assert!(is_hallucination_with("  ", HallucinationRules::Transcript));
        assert!(!is_hallucination_with("회의를 시작하겠습니다", HallucinationRules::Transcript));
    }

    #[test]
    fn suspicion_follows_language() {
        // 한국어: 가나·한자는 의심, 라틴은 아님
        assert!(suspicion("안녕 こんにちは").is_some());
        assert!(suspicion_for("git push 했다", "ko").is_none());
        // 일본어·중국어 구간은 제 글자로 의심받지 않는다
        assert!(suspicion_for("今日は良い天気です", "ja").is_none());
        assert!(suspicion_for("今天天气很好", "zh").is_none());
        assert!(suspicion_for("今天天气很好", "zh-CN").is_none());
        // 일본어 결과에 한글이 섞이면 의심
        assert!(suspicion_for("今日は 안녕", "ja").is_some());
        // 영어에 키릴이 섞이면 의심, 베트남어 성조 글자는 라틴
        assert!(suspicion_for("hello привет", "en").is_some());
        assert!(suspicion_for("Tiếng Việt", "vi").is_none());
        assert!(suspicion_for("привет мир", "ru").is_none());
        // 모르는 언어는 글자를 보지 않고 되풀이만 본다
        assert!(suspicion_for("ሰላም", "am").is_none());
        assert!(suspicion_for("a a a a a a", "am").is_some());
    }
}
