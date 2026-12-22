//! 사용자 자판(`~/.config/unim/layouts/*.json`)이 내장과 똑같이 동작하는지 — 엔진·ATF 시뮬레이터.
//!
//! 내장 `ko_3bul390` 을 이름만 `my390` 으로 바꿔 사용자 폴더에 둔 뒤, 같은 키열을 두 자판에
//! 넣어 결과가 같아야 한다. 환경변수(`UNIM_CONFIG_DIR`)를 건드리므로 이 파일은 테스트 함수
//! 하나만 둔다(통합 테스트는 파일마다 별도 프로세스라 다른 테스트와 경합하지 않는다).

use unim::config::{Config, InputCategory};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};

const KEYS: &[KeyCode] = &[
    KeyCode::A, KeyCode::B, KeyCode::C, KeyCode::D, KeyCode::E, KeyCode::F, KeyCode::G,
    KeyCode::H, KeyCode::I, KeyCode::J, KeyCode::K, KeyCode::L, KeyCode::M, KeyCode::N,
    KeyCode::O, KeyCode::P, KeyCode::Q, KeyCode::R, KeyCode::S, KeyCode::T, KeyCode::U,
    KeyCode::V, KeyCode::W, KeyCode::X, KeyCode::Y, KeyCode::Z, KeyCode::Num1, KeyCode::Num2,
    KeyCode::Num3, KeyCode::Num4, KeyCode::Num5, KeyCode::Num6, KeyCode::Num7, KeyCode::Num8,
    KeyCode::Num9, KeyCode::Num0, KeyCode::Semicolon, KeyCode::Quote, KeyCode::Comma,
    KeyCode::Period, KeyCode::Slash,
];

fn run(layout: &str, seq: &[(KeyCode, bool)]) -> String {
    let mut config = Config::default();
    config.engine.korean.layout = layout.to_string();
    config.engine.auto_english.enabled = false;
    let mut e = InputEngine::new(&config);
    e.set_input_category(InputCategory::Korean);
    let mut out = String::new();
    for &(k, shift) in seq {
        let m = ModifierState { shift, ..ModifierState::default() };
        let r = e.press_key(k, m, &config);
        if r.commit_changed {
            out.push_str(e.commit_str());
            e.clear_commit();
        }
    }
    out.push_str(e.preedit_str());
    out
}

fn to_keys(s: &str) -> Vec<(KeyCode, bool)> {
    s.chars()
        .map(|c| {
            let lower = c.to_ascii_lowercase();
            let k = KEYS.iter().copied().find(|k| k.to_char() == Some(lower)).expect("key");
            (k, c.is_ascii_uppercase())
        })
        .collect()
}

#[test]
fn user_copy_of_390_types_like_builtin() {
    let root = std::env::temp_dir().join(format!("unim-ul-{}", std::process::id()));
    let layouts = root.join("unim").join("layouts");
    std::fs::create_dir_all(&layouts).unwrap();
    let json = unim::keystroke::get_keymap_json("ko_3bul390")
        .replacen("\"name\": \"3bul390\"", "\"name\": \"my390\"", 1);
    assert!(json.contains("\"my390\""), "builtin name field not found");
    std::fs::write(layouts.join("my390.json"), json).unwrap();
    // SAFETY: 서버와 연결을 띄우기 전에 프로세스에서 한 번만 부른다.
    unsafe { std::env::set_var("UNIM_CONFIG_DIR", &root) };

    // 알려진 값: k,f = 가 (내장은 물론 사용자 자판도).
    assert_eq!(run("ko_3bul390", &to_keys("kf")), "가");
    assert_eq!(run("my390", &to_keys("kf")), "가");

    // 결정적 의사난수 키열(Shift 종성·`/` vowel_strict 포함) — 두 자판 결과가 같아야 한다.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..400 {
        let len = 3 + (next() % 8) as usize;
        let seq: Vec<(KeyCode, bool)> = (0..len)
            .map(|_| (KEYS[usize::try_from(next() % KEYS.len() as u64).unwrap_or(usize::MAX)], next() % 3 == 0))
            .collect();
        assert_eq!(run("ko_3bul390", &seq), run("my390", &seq), "seq={seq:?}");
    }

    // ATF 시뮬레이터·역변환도 같은 해석.
    for s in ["kf", "gksrmf", "fkdl"] {
        assert_eq!(
            unim::typefix::eng_to_kor(s, "ko_3bul390", "qwerty"),
            unim::typefix::eng_to_kor(s, "my390", "qwerty"),
            "eng_to_kor {s}"
        );
    }
    for s in ["가나다", "한글", "꿈"] {
        assert_eq!(
            unim::typefix::kor_to_eng(s, "ko_3bul390", "qwerty"),
            unim::typefix::kor_to_eng(s, "my390", "qwerty"),
            "kor_to_eng {s}"
        );
    }
    assert_eq!(unim::typefix::eng_to_kor("kf", "my390", "qwerty"), "가");
    assert!(unim::keystroke::korean_is_three_bul("my390"));
    // 타자 연습 키열 탐색도 사용자 자판에서 같은 결과(과 = k / f).
    assert_eq!(
        unim::typefix::syllable_keystrokes("my390", "en_qwerty", '과').as_deref(),
        Some("k/f")
    );

    let _ = std::fs::remove_dir_all(&root);
}
