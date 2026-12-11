//! TypeFix 모듈
//!
//! 한/영 오타 변환 기능을 제공합니다.
//! - `eng_to_kor`: 영문 타이핑을 한글로 변환 ("gksrmf" → "한글")
//! - `kor_to_eng`: 한글을 영문 키스트로크로 변환 ("한글" → "gksrmf")

use crate::hangul::input_context::{ComposerType, HangulInputContext};
use crate::hangul::jamo::JamoEnum;
use crate::keystroke::korean_to_keystrokes::korean_to_keystrokes;
use crate::keystroke::{get_keymap_json, KeyboardMap};
use std::collections::HashMap;

/// 영문 키스트로크 → 한글 조합 시뮬레이터.
///
/// 실제 엔진(`InputEngine`)과 **같은 방식**으로 한글을 조합한다.
/// - 컨텍스트: `build_korean_context` (자판 프로필의 `combinations`·활성 `rule_sets`,
///   config 의 `active_rule_sets` override, `bidirectional_combine` 반영)
/// - 키별 메타: 자판의 `key_meta` (`vowel_combine_head`, `context_alt` 등)를 키마다 적용
///
/// 한계: 모아치기(chord) 동시 입력은 키 사이 시간 정보가 필요해 키 목록만으로는 재현할 수
/// 없다. 순차(non-chord) 입력 결과만 시뮬레이션하며, `bidirectional_combine=true`의
/// 순차 역순 재결합은 컨텍스트가 그대로 처리한다.
pub struct KoreanSimulator {
    keyboard_map: HashMap<char, JamoEnum>,
    key_meta: HashMap<char, crate::keystroke::profile::KeyMeta>,
    context: HangulInputContext,
}

thread_local! {
    static SIM_CACHE: std::cell::RefCell<Option<(String, KoreanSimulator)>> =
        const { std::cell::RefCell::new(None) };
}

/// [`KoreanSimulator::cached`] 가 빌려준 시뮬레이터. 다 쓰면(Drop) 스레드 캐시로 되돌린다.
pub struct CachedSimulator {
    key: String,
    sim: Option<KoreanSimulator>,
}

impl std::ops::Deref for CachedSimulator {
    type Target = KoreanSimulator;
    fn deref(&self) -> &KoreanSimulator {
        self.sim.as_ref().expect("CachedSimulator 는 Drop 전까지 시뮬레이터를 갖는다")
    }
}

impl std::ops::DerefMut for CachedSimulator {
    fn deref_mut(&mut self) -> &mut KoreanSimulator {
        self.sim.as_mut().expect("CachedSimulator 는 Drop 전까지 시뮬레이터를 갖는다")
    }
}

impl Drop for CachedSimulator {
    fn drop(&mut self) {
        if let Some(sim) = self.sim.take() {
            let key = std::mem::take(&mut self.key);
            SIM_CACHE.with(|c| *c.borrow_mut() = Some((key, sim)));
        }
    }
}

impl KoreanSimulator {
    /// 사용자 설정(`layout`, `active_rule_sets`, `bidirectional_combine` 등)을 그대로 반영해 만든다.
    pub fn new(config: &crate::config::Config) -> Self {
        let korean_layout = &config.engine.korean.layout;
        let is_three_bul = crate::config::is_sebeolsik_layout(korean_layout);
        let composer_type = if is_three_bul {
            ComposerType::ThreeBul
        } else {
            ComposerType::TwoBul
        };

        let en_keymap = crate::config::english_layout_keymap_name(&config.engine.english.layout);
        let en_json = get_keymap_json(&en_keymap);
        let ko_json = get_keymap_json(korean_layout);
        let keyboard_map =
            KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, is_three_bul);

        // 엔진 `create_key_meta_map` 과 동일: schema v2 가 아니면 빈 맵.
        let key_meta = match crate::keystroke::profile::parse_profile_str(ko_json) {
            Ok(profile) => crate::keystroke::profile::build_key_meta_char_map(&profile),
            Err(_) => HashMap::new(),
        };

        Self {
            keyboard_map,
            key_meta,
            context: crate::input_engine::build_korean_context(config, composer_type),
        }
    }

    /// 설정이 같으면 스레드마다 한 번 만든 시뮬레이터를 다시 빌려준다.
    /// 자판 프로필 파싱·컨텍스트 구성은 수 ms 라, 영문 모드 키마다 새로 만들지 않으려는 것이다.
    /// 키는 `engine.korean` 전체와 영문 자판이라 설정이 바뀌면 저절로 새로 만든다.
    pub fn cached(config: &crate::config::Config) -> CachedSimulator {
        let key = format!("{:?}|{:?}", config.engine.korean, config.engine.english.layout);
        let hit = SIM_CACHE.with(|c| match c.borrow_mut().take() {
            Some((k, sim)) if k == key => Some(sim),
            _ => None,
        });
        let sim = hit.unwrap_or_else(|| Self::new(config));
        CachedSimulator { key, sim: Some(sim) }
    }

    /// 레이아웃 이름만 아는 호출자용. 자판 프로필의 기본 활성 규칙(rule_sets)을 쓴다.
    pub fn from_layouts(korean_layout: &str, english_layout: &str) -> Self {
        let mut config = crate::config::Config::default();
        config.engine.korean.layout = korean_layout.to_string();
        config.engine.english.layout = english_layout.to_string();
        Self::new(&config)
    }

    /// 영문 키스트로크를 한글로 변환한다. 호출마다 조합 상태를 비우고 시작한다.
    pub fn convert(&mut self, text: &str) -> String {
        use crate::keystroke::profile::ContextCondition as C;

        self.context.clear();

        for c in text.chars() {
            // 엔진 룰 B (`key_meta.context_alt`): 조건 불충족이면 조합을 닫고 리터럴 commit.
            if let Some(alt) = self.key_meta.get(&c).and_then(|m| m.context_alt.clone()) {
                let ctx = &mut self.context;
                let cond_ok = match alt.when {
                    C::Empty => !ctx.is_composing(),
                    C::Composing => ctx.is_composing(),
                    C::ChoseongOnly => ctx.is_only_cho_filled(),
                    C::JungseongOnly => ctx.is_only_jung_filled(),
                    C::ChoJungFilled => ctx.is_cho_jung_filled(),
                    C::JongseongFilled => ctx.is_jong_filled(),
                    C::LastIsCho => ctx.last_jamo_is_cho(),
                    C::LastIsJung => ctx.last_jamo_is_jung(),
                    C::LastIsJong => ctx.last_jamo_is_jong(),
                };
                if !cond_ok {
                    ctx.commit();
                    for fc in alt.fallback.chars() {
                        ctx.append_to_committed(fc);
                    }
                    continue;
                }
            }

            match self.keyboard_map.get(&c).copied() {
                Some(JamoEnum::Special(special)) => {
                    self.context.commit();
                    self.context.append_to_committed(special);
                }
                Some(jamo) => {
                    let meta = self
                        .key_meta
                        .get(&c)
                        .map(|km| km.to_jamo_meta())
                        .unwrap_or_default();
                    self.context.process_jamo_with_meta(jamo, meta);
                }
                None => {
                    // 자모 매핑이 없는 문자는 그대로 통과
                    self.context.commit();
                    self.context.append_to_committed(c);
                }
            }
        }

        self.context.commit();
        self.context.get_committed().to_string()
    }
}

/// 영문 키스트로크를 한글로 변환합니다.
///
/// 사용자가 한글 모드를 켜지 않고 영문으로 입력한 경우의 변환입니다.
/// 예: "gksrmf" → "한글"
///
/// 자판 프로필의 기본 활성 규칙(rule_sets)·`key_meta`를 엔진과 같게 적용합니다.
/// 사용자 config 의 `active_rule_sets` 등을 반영하려면 [`KoreanSimulator::new`] 를 쓰세요.
///
/// # Arguments
/// * `text` - 영문 키스트로크 문자열
/// * `korean_layout` - 한국어 키보드 레이아웃
/// * `english_layout` - 영어 키보드 레이아웃
pub fn eng_to_kor(text: &str, korean_layout: &str, english_layout: &str) -> String {
    KoreanSimulator::from_layouts(korean_layout, english_layout).convert(text)
}

/// 한글을 영문 키스트로크로 변환합니다.
///
/// 사용자가 영문 모드를 켜지 않고 한글로 입력한 경우의 변환입니다.
/// 예: "한글" → "gksrmf"
///
/// # Arguments
/// * `text` - 한글 문자열
/// * `korean_layout` - 한국어 키보드 레이아웃
/// * `english_layout` - 영어 키보드 레이아웃
pub fn kor_to_eng(text: &str, korean_layout: &str, english_layout: &str) -> String {
    let is_three_bul = crate::config::is_sebeolsik_layout(korean_layout);

    let en_keymap = crate::config::english_layout_keymap_name(english_layout);
    let en_json = get_keymap_json(&en_keymap);
    let ko_json = get_keymap_json(korean_layout);

    let keyboard_map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, is_three_bul);

    korean_to_keystrokes(text, &keyboard_map, is_three_bul)
}

/// 텍스트가 영문 키스트로크(한글로 변환 가능)인지 판별합니다.
///
/// 주어진 텍스트가 한글 키보드 매핑에 속하는 영문 문자로만 구성되어 있으면 true.
pub fn is_english_keystrokes(text: &str, keyboard_map: &HashMap<char, JamoEnum>) -> bool {
    if text.is_empty() {
        return false;
    }
    text.chars()
        .all(|c| keyboard_map.contains_key(&c) || c == ' ')
}

/// 텍스트가 한글(영문으로 변환 가능)인지 판별합니다.
pub fn is_korean_text(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    text.chars().all(|c| {
        // 한글 음절 범위: U+AC00 ~ U+D7A3
        // 한글 자모 범위: U+3131 ~ U+3163
        ('\u{AC00}'..='\u{D7A3}').contains(&c) || ('\u{3131}'..='\u{3163}').contains(&c) || c == ' '
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_eng_to_kor_basic() {
        // "gksrmf" → "한글" (두벌식 + QWERTY)
        let result = eng_to_kor("gksrmf", "ko_2bulstd", "qwerty");
        assert_eq!(result, "한글");
    }

    #[test]
    fn test_eng_to_kor_sentence() {
        // "dkssudgktpdy" → "안녕하세요" (두벌식 + QWERTY)
        let result = eng_to_kor("dkssudgktpdy", "ko_2bulstd", "qwerty");
        assert_eq!(result, "안녕하세요");
    }

    #[test]
    fn test_kor_to_eng_basic() {
        // "한글" → "gksrmf" (두벌식 + QWERTY)
        let result = kor_to_eng("한글", "ko_2bulstd", "qwerty");
        assert_eq!(result, "gksrmf");
    }

    #[test]
    fn test_kor_to_eng_sentence() {
        // "안녕하세요" → "dkssudgktpdy" (두벌식 + QWERTY)
        let result = kor_to_eng("안녕하세요", "ko_2bulstd", "qwerty");
        assert_eq!(result, "dkssudgktpdy");
    }

    #[test]
    fn test_roundtrip_eng_kor_eng() {
        let original = "gksrmf";
        let korean = eng_to_kor(original, "ko_2bulstd", "qwerty");
        let back = kor_to_eng(&korean, "ko_2bulstd", "qwerty");
        assert_eq!(back, original);
    }

    #[test]
    fn test_roundtrip_kor_eng_kor() {
        let original = "한글";
        let english = kor_to_eng(original, "ko_2bulstd", "qwerty");
        let back = eng_to_kor(&english, "ko_2bulstd", "qwerty");
        assert_eq!(back, original);
    }

    #[test]
    fn test_is_korean_text() {
        assert!(is_korean_text("한글"));
        assert!(is_korean_text("안녕하세요"));
        assert!(!is_korean_text("hello"));
        assert!(!is_korean_text("한글hello"));
        assert!(!is_korean_text(""));
    }

    #[test]
    fn test_eng_to_kor_mixed() {
        // 영문+숫자 혼합: 숫자는 그대로
        let result = eng_to_kor("gksrmf123", "ko_2bulstd", "qwerty");
        assert_eq!(result, "한글123");
    }
}
