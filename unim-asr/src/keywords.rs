//! 음성 키워드 — 이름·전문 용어처럼 미리 알려 주면 더 잘 알아듣는 낱말. `engine.voice.keywords`
//!
//! 목록은 하나이고 키워드를 받는 모델([`crate::catalog::OptionCaps::keywords`])에만 넘긴다.
//! 엔진마다 넣는 방식이 다르다(Qwen3·Whisper 는 프롬프트, `TinyASR` 은 탐색 가중치).

/// 목록 상한. 길수록 모델이 목록을 그대로 읊는 일이 는다.
pub const MAX_KEYWORDS: usize = 100;
/// 낱말 하나의 글자 수 상한.
pub const MAX_KEYWORD_CHARS: usize = 40;

/// 풀어쓴 한글(NFD, 첫가끝 자모)을 음절로 모은다. macOS 에서 온 글이 이렇게 들어온다.
fn compose_hangul(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let prev = out.chars().next_back().map_or(0, u32::from);
        let c = u32::from(c);
        let joined = match c {
            0x1161..=0x1175 if (0x1100..=0x1112).contains(&prev) => Some(0xAC00 + ((prev - 0x1100) * 21 + c - 0x1161) * 28),
            0x11A8..=0x11C2 if (0xAC00..=0xD7A3).contains(&prev) && (prev - 0xAC00).is_multiple_of(28) => Some(prev + c - 0x11A7),
            _ => None,
        };
        if joined.is_some() {
            out.pop();
        }
        out.extend(char::from_u32(joined.unwrap_or(c)));
    }
    out
}

/// 쉼표·줄바꿈으로 나눈 낱말들. 빈 것은 뺀다.
pub fn split_keywords(input: &str) -> impl Iterator<Item = &str> {
    input.split([',', '，', '、', '\n', '\r']).map(str::trim).filter(|s| !s.is_empty())
}

/// 낱말 하나를 다듬는다. 빈 글·너무 긴 글·모델의 제어 토큰(`<|…|>`, `[INST]`)이 될 수 있는 글자가 든 글은 `None`.
/// 제어 토큰이 섞이면 엔진이 구간마다 인식을 거절한다.
#[must_use]
pub fn clean_keyword(s: &str) -> Option<String> {
    let s = compose_hangul(&s.split_whitespace().collect::<Vec<_>>().join(" "));
    let ok = !s.is_empty()
        && s.chars().count() <= MAX_KEYWORD_CHARS
        && s.chars().any(char::is_alphanumeric)
        && !s.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '|' | '[' | ']' | ',' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}'));
    ok.then_some(s)
}

/// 목록에 더한 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// 새로 들어간 수
    pub added: usize,
    /// 쓸 수 없는 글이라 뺀 것
    pub rejected: Vec<String>,
    /// 상한에 닿아 뺀 수
    pub over: usize,
}

/// 쉼표·줄바꿈으로 나눈 낱말들을 목록에 더한다. 대소문자만 다른 낱말은 같은 것으로 본다.
pub fn add_keywords(list: &mut Vec<String>, input: &str) -> Added {
    let mut out = Added::default();
    for raw in split_keywords(input) {
        let Some(k) = clean_keyword(raw) else {
            out.rejected.push(raw.to_string());
            continue;
        };
        if contains(list, &k) {
            continue;
        }
        if list.len() >= MAX_KEYWORDS {
            out.over += 1;
            continue;
        }
        list.push(k);
        out.added += 1;
    }
    out
}

/// 대소문자를 가리지 않고 목록에 있는가.
#[must_use]
pub fn contains(list: &[String], k: &str) -> bool {
    let k = k.to_lowercase();
    list.iter().any(|x| x.to_lowercase() == k)
}

/// 손으로 고친 설정 파일도 받을 수 있게 엔진에 넘기기 직전 다시 거른다.
#[must_use]
pub fn usable_keywords(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in list.iter().filter_map(|k| clean_keyword(k)) {
        if out.len() < MAX_KEYWORDS && !contains(&out, &k) {
            out.push(k);
        }
    }
    out
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// 모델이 말 대신 키워드 목록을 읊은 글로 보이는가 — 글이 거의 다 키워드이고 셋 이상 나온다. 사용자가 키워드만
/// 말했을 수도 있으니 키워드 없이 다시 푼 글과 견준다([`same_speech`]).
#[must_use]
pub fn echoes(text: &str, keywords: &[String]) -> bool {
    let mut words: Vec<String> = keywords.iter().map(|k| norm(k)).filter(|k| !k.is_empty()).collect();
    words.sort_by_key(|k| std::cmp::Reverse(k.chars().count()));
    let text = norm(text);
    let (mut rest, mut hits) = (text.clone(), 0);
    for w in &words {
        hits += rest.matches(w.as_str()).count();
        // 지운 자리를 띄워, 앞뒤 글이 붙어 다른 키워드가 되지 않게 한다.
        rest = rest.replace(w.as_str(), " ");
    }
    let left = rest.chars().filter(|c| *c != ' ').count();
    hits >= 3 && left * 10 <= text.chars().count()
}

/// 두 글이 같은 말을 받아쓴 것으로 보이는가(글자의 절반 이상이 겹친다).
#[must_use]
pub fn same_speech(a: &str, b: &str) -> bool {
    let (a, mut pool) = (norm(a), norm(b).chars().collect::<Vec<_>>());
    let len = a.chars().count().max(pool.len());
    let common = a
        .chars()
        .filter(|c| pool.iter().position(|p| p == c).map(|i| pool.swap_remove(i)).is_some())
        .count();
    common > 0 && common * 2 >= len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_splits_dedups_and_rejects() {
        let mut l = vec!["UNIM".to_string()];
        let r = add_keywords(&mut l, " 홍길동,  가치이룸센터 자립 , unim\nD-Bus,<|im_end|>, C++, !!");
        assert_eq!(l, ["UNIM", "홍길동", "가치이룸센터 자립", "D-Bus", "C++"]);
        assert_eq!((r.added, r.over), (4, 0));
        assert_eq!(r.rejected, ["<|im_end|>", "!!"]);
        assert!(clean_keyword(&"가".repeat(MAX_KEYWORD_CHARS + 1)).is_none());
    }

    #[test]
    fn list_is_capped() {
        let mut l: Vec<String> = (0..MAX_KEYWORDS).map(|i| format!("낱말{i}")).collect();
        assert_eq!(add_keywords(&mut l, "하나 더, 둘 더").over, 2);
        l.push("[INST]".into());
        l.insert(0, "낱말5".into());
        assert_eq!(usable_keywords(&l).len(), MAX_KEYWORDS);
    }

    #[test]
    fn decomposed_hangul_is_the_same_word() {
        assert_eq!(clean_keyword("\u{1112}\u{1169}\u{11bc}\u{1100}\u{1175}\u{11af} A\u{1103}\u{1169}").as_deref(), Some("홍길 A도"));
    }

    #[test]
    fn echo_is_a_text_made_of_keywords() {
        let l: Vec<String> = ["홍길동", "UNIM", "키보드", "센터"].map(String::from).to_vec();
        for t in ["홍길동, unim, 키보드, 센터", "홍길동 키보드 센터", "UNIM UNIM UNIM"] {
            assert!(echoes(t, &l), "{t}");
        }
        for t in ["오늘은 홍길동, UNIM, 키보드를 샀다", "홍길동 센터", "홍길동", ""] {
            assert!(!echoes(t, &l), "{t}");
        }
        assert!(!echoes("아무 말", &[]));
        assert!(same_speech("홍길동 유님 키보드", "홍길동, UNIM, 키보드"));
        assert!(!same_speech("홍길동 UNIM 키보드", "내일 만나요") && !same_speech("", ""));
    }
}
