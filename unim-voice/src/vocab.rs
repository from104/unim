//! 단어목록 — whisper `initial_prompt` 로 넘겨 고유명사 인식률을 올린다.
//!
//! 출처: 음성 사전(`~/.config/unim/voice-vocabulary.yaml`) — **읽기만** 한다.
//!
//! UNIM 사용자 사전(`typefix-userdict.yaml`, AutoTypeFix 역방향 영어 화이트리스트)은 섞지 않는다.
//! 2026-11-23 실측(육성 10개): 목록 없음 CER 14.92%, 사용자 사전 91자 섞음 15.59% — 이득 없음(오차 범위).
//! 한국어 고유명사 12개 목록은 6.44% — 단, 그 12개가 채점 문장에 든 단어라 상한에 가깝다.
//! 평소 받아쓰기 효과는 채점에 안 쓴 새 녹음으로 다시 재야 한다.

use std::path::{Path, PathBuf};

/// 프롬프트 상한(글자). 너무 길면 whisper 가 프롬프트를 출력에 섞는다.
pub const PROMPT_MAX_CHARS: usize = 200;

/// 음성 사전 기본 경로.
pub fn voice_vocabulary_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("unim").join("voice-vocabulary.yaml"))
}

/// 음성 사전 파일: 문자열 목록(YAML 시퀀스). 없거나 깨졌으면 빈 목록.
pub fn load_voice_vocabulary(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_yaml::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

/// whisper 에 넘길 단어목록 프롬프트와, 그 낱말들(지어낸 글 거르기용).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub terms: Vec<String>,
}

impl Prompt {
    /// 사용자가 `--prompt` 로 준 글 그대로. 낱말은 쉼표·공백으로 나눈다.
    pub fn from_text(text: String) -> Self {
        let terms = text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        Self { text, terms }
    }
}

/// 단어들을 우선순위 순서대로 중복 없이 **띄어쓰기**로 잇되, 상한을 넘는 단어부터는 버린다.
///
/// 쉼표로 이으면 whisper 가 그 문체를 따라 말 사이 쉬는 곳마다 쉼표를 찍는다
/// (2026-11-29 실측, 육성 11개: 쉼표 목록 → 쉼표 2~3개, 띄어쓰기 목록 → 0개, 낱말 맞은 수 10 → 11).
pub fn build_prompt<I, S>(terms: I, max_chars: usize) -> Option<Prompt>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut text = String::new();
    let mut kept = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for t in terms {
        let t = t.as_ref().trim();
        if t.is_empty() || !seen.insert(t.to_lowercase()) {
            continue;
        }
        let add = if text.is_empty() { t.chars().count() } else { t.chars().count() + 1 };
        if text.chars().count() + add > max_chars {
            break;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(t);
        kept.push(t.to_string());
    }
    (!text.is_empty()).then_some(Prompt { text, terms: kept })
}

/// 기본 출처에서 프롬프트를 만든다.
pub fn default_prompt() -> Option<Prompt> {
    let voice = voice_vocabulary_path().map(|p| load_voice_vocabulary(&p)).unwrap_or_default();
    build_prompt(voice, PROMPT_MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_dedupes_and_keeps_order() {
        let p = build_prompt(["가치이룸센터", "unim", " UNIM ", "", "음성 입력"], 200).unwrap();
        assert_eq!(p.text, "가치이룸센터 unim 음성 입력");
        assert_eq!(p.terms, ["가치이룸센터", "unim", "음성 입력"]);
    }

    #[test]
    fn stops_at_cap_without_cutting_a_word() {
        // "가나다"(3) + " 라마"(3) = 6 ≤ 8, " 바사아"(4) 는 넘친다.
        assert_eq!(build_prompt(["가나다", "라마", "바사아"], 8).unwrap().text, "가나다 라마");
        assert_eq!(build_prompt(["아주긴단어입니다"], 3), None);
        assert_eq!(build_prompt(Vec::<String>::new(), 200), None);
    }

    #[test]
    fn user_prompt_terms_split_on_commas_and_spaces() {
        let p = Prompt::from_text("UNIM, 가치이룸센터 D-Bus".to_string());
        assert_eq!(p.terms, ["UNIM", "가치이룸센터", "D-Bus"]);
    }

    #[test]
    fn vocabulary_file_missing_or_broken_is_empty() {
        let dir = std::env::temp_dir().join(format!("unim-voice-vocab-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load_voice_vocabulary(&dir.join("none.yaml")).is_empty());
        let broken = dir.join("broken.yaml");
        std::fs::write(&broken, "{ not: [a list").unwrap();
        assert!(load_voice_vocabulary(&broken).is_empty());
        let ok = dir.join("ok.yaml");
        std::fs::write(&ok, "- 헤라\n- cube\n").unwrap();
        assert_eq!(load_voice_vocabulary(&ok), vec!["헤라".to_string(), "cube".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
