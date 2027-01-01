use super::*;
use crate::config::{Config, InputCategory};
use crate::typefix::KorToEng;

/// QWERTY 글자로 적은 글쇠를 `mode` 에서 친 낱말로 판정한다.
fn better(korean: &str, keys: &str, mode: InputCategory, ended: bool) -> Option<Reading> {
    let mut sim = KoreanSimulator::from_layouts(korean, "en_qwerty");
    judge(
        &Keys::new(keys.chars().map(|c| (c, c))),
        &mut sim,
        Some(mode),
        [None, None],
        ended,
    )
    .better(mode, !ended, 0.0)
}

#[test]
fn korean_is_recognised_on_any_layout() {
    for layout in ["ko_2bulstd", "ko_3bul390", "ko_3bul_anmatae", "ko_3bul_p3"] {
        let mut keys = KorToEng::new(layout, "en_qwerty");
        for word in ["안녕하세요", "그런데", "사람들이"] {
            let keys = keys.convert(word);
            assert_eq!(
                better(layout, &keys, InputCategory::English, true),
                Some(Reading::Korean),
                "{layout} {word}"
            );
            assert_eq!(
                better(layout, &keys, InputCategory::Korean, true),
                None,
                "{layout} {word}"
            );
        }
        for word in ["because", "didn't", "meeting.", "kubectl"] {
            assert_eq!(
                better(layout, word, InputCategory::Korean, true),
                Some(Reading::English),
                "{layout} {word}"
            );
            assert_eq!(
                better(layout, word, InputCategory::English, true),
                None,
                "{layout} {word}"
            );
        }
    }
}

#[test]
fn suffix_after_english_is_split_only_when_the_word_ends() {
    assert_eq!(
        better("ko_2bulstd", "GUIsms", InputCategory::English, true),
        Some(Reading::Split(3))
    );
    assert_eq!(
        better("ko_2bulstd", "GUIsms", InputCategory::English, false),
        None
    );
    assert_eq!(
        better("ko_2bulstd", "1234", InputCategory::English, true),
        None
    );
}

/// 부호 자리는 영문 자판과 상관없이 QWERTY 로 읽고, 영어는 영문 자판의 글자로 읽는다.
#[test]
fn typed_letters_and_key_positions_are_read_apart() {
    let mut sim = KoreanSimulator::from_layouts("ko_2bulstd", "en_qwerty");
    // Dvorak 에서 `this` 는 QWERTY 의 `kjg;` 자리다.
    let keys = Keys::new("this".chars().zip("kjg;".chars()));
    let judged = judge(
        &keys,
        &mut sim,
        Some(InputCategory::Korean),
        [None, None],
        true,
    );
    assert_eq!(
        judged.better(InputCategory::Korean, false, 0.0),
        Some(Reading::English)
    );
}

/// 신경망에 넣는 언어 모델이 확률 모델답다: 한 문맥의 다음 글자 확률 합이 1을 넘지 않는다.
#[test]
fn language_model_is_a_distribution() {
    let text: Vec<char> = "th".chars().collect();
    let base = MODEL.en.log_prob(&text, false);
    let sum: f64 = ('a'..='z')
        .chain(['\''])
        .map(|c| (MODEL.en.log_prob(&[text.as_slice(), &[c]].concat(), false) - base).exp())
        .sum();
    assert!(sum > 0.8 && sum < 1.05, "{sum}");
}

/// 설정에서 만든 시뮬레이터도 같은 답을 낸다(자판 이름만으로 만든 것과 갈라지지 않는다).
#[test]
fn best_reading_needs_no_mode() {
    let mut sim = KoreanSimulator::new(&Config::default());
    for (keys, want) in [
        ("dkssud", Reading::Korean),
        ("Windows", Reading::English),
        ("USBfmf", Reading::Split(3)),
    ] {
        let keys = Keys::new(keys.chars().map(|c| (c, c)));
        assert_eq!(
            judge(&keys, &mut sim, None, [Some(Kind::Korean), None], true).best(),
            want
        );
    }
}
