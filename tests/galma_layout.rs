//! 갈마들이 자판(명세 v5 `key_meta.galma`)과 글쇠 자리 이름 — 엔진·ATF 시뮬레이터·역변환.
//!
//! 내장 390 을 상속해 모음 글쇠에 받침을 얹은 시험 자판을 쓴다. 환경변수(`UNIM_CONFIG_DIR`)를
//! 건드리므로 이 파일은 테스트 함수 하나만 둔다(`user_layout_engine.rs` 와 같은 까닭).

use unim::config::{Config, InputCategory};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};
use unim::typefix::{eng_to_kor, kor_to_eng, syllable_keystrokes};

const KEYS: &[KeyCode] = &[
    KeyCode::A, KeyCode::B, KeyCode::C, KeyCode::D, KeyCode::E, KeyCode::F, KeyCode::G,
    KeyCode::H, KeyCode::I, KeyCode::J, KeyCode::K, KeyCode::L, KeyCode::M, KeyCode::N,
    KeyCode::O, KeyCode::P, KeyCode::Q, KeyCode::R, KeyCode::S, KeyCode::T, KeyCode::U,
    KeyCode::V, KeyCode::W, KeyCode::X, KeyCode::Y, KeyCode::Z, KeyCode::Num4, KeyCode::Num6, KeyCode::Num8,
    KeyCode::Num9, KeyCode::Semicolon, KeyCode::Quote, KeyCode::Slash, KeyCode::Backspace,
];

const LAYOUT: &str = r#"{
  "schema_version": 5, "language": "korean", "name": "galma_test", "type": "3bul",
  "inherits": "ko_3bul390", "layout": {"upper": {}, "lower": {}},
  "rule_sets": {
    "vowel_strict": {"active": false},
    "slash_context_alt": {"active": false},
    "double_final": {"active": false, "key_meta": {"D": {"galma": {"jong": "ᆲ"}}}}
  },
  "key_meta": {
    "/": {"vowel_combine_head": true},
    "b": {"vowel_combine_head": false},
    "e": {"galma": {"jong": "ᇀ"}}, "d": {"galma": {"jong": "ᇂ"}}, "f": {"galma": {"jong": "ᇁ"}},
    "v": {"galma": {"jong": "ᆽ"}}, "s": {"galma": {"jung": "ㅖ"}},
    "D": {"galma": {"jung_join": "ㅣ"}}
  }
}"#;

fn run(layout: &str, english: &str, rules: Option<&[&str]>, seq: &[(KeyCode, bool)]) -> String {
    let mut config = Config::default();
    config.engine.korean.layout = layout.to_string();
    config.engine.korean.active_rule_sets = rules.map(|r| r.iter().map(ToString::to_string).collect());
    config.engine.english.layout = english.to_string();
    config.engine.auto_english.enabled = false;
    let mut e = InputEngine::new(&config);
    e.set_input_category(InputCategory::Korean);
    let mut out = String::new();
    for &(k, shift) in seq {
        let m = ModifierState { shift, ..ModifierState::default() };
        if e.press_key(k, m, &config).commit_changed {
            out.push_str(e.commit_str());
            e.clear_commit();
        }
    }
    out.push_str(e.preedit_str());
    out
}

/// QWERTY 자리로 적은 키열(`<` 는 백스페이스) → 키 코드.
fn to_keys(s: &str) -> Vec<(KeyCode, bool)> {
    s.chars()
        .map(|c| {
            if c == '<' {
                return (KeyCode::Backspace, false);
            }
            let lower = c.to_ascii_lowercase();
            let k = KEYS.iter().copied().find(|k| k.to_char() == Some(lower)).expect("key");
            (k, c.is_ascii_uppercase())
        })
        .collect()
}

#[test]
fn galma_layout_types_the_same_everywhere() {
    let root = std::env::temp_dir().join(format!("unim-galma-{}", std::process::id()));
    let layouts = root.join("unim").join("layouts");
    std::fs::create_dir_all(&layouts).unwrap();
    std::fs::write(layouts.join("galma_test.json"), LAYOUT).unwrap();
    // SAFETY: 이 프로세스의 유일한 테스트가 다른 스레드를 띄우기 전에 한 번만 부른다.
    unsafe { std::env::set_var("UNIM_CONFIG_DIR", &root) };

    for (keys, want) in [
        // 모음 뒤 모음 글쇠 = 받침, 받침 뒤에서는 겹받침이 될 때만 받침.
        ("htd", "넣"), ("pfe", "팥"), ("jfsv", "앉"), ("kfsf", "간ㅏ"),
        // 첫소리가 없으면 배열 칸 그대로.
        ("f", "ㅏ"), ("fd", "ㅏㅣ"),
        // 이중모음 우선 글쇠 뒤에서는 이중모음, 아닌 모음 뒤에서는 받침, 받침 없는 글쇠와는 합쳐짐.
        ("k/f", "과"), ("k/fd", "괗"), ("kvf", "곺"), ("kvr", "괘"), ("k/v", "곶"),
        // 칸이 받침인 글쇠: 첫소리 뒤 모음, 모음 뒤 받침.
        ("ks", "계"), ("kss", "곈"),
        // Shift 로 이중모음. 안 합쳐지면 배열 칸. 합치지 않는 글쇠(`false`) 뒤에서는 합치지 않는다.
        ("kvD", "괴"), ("kvDd", "굏"), ("k/D", "괴"),
        // ⌫ 뒤에는 남은 자모로 다시 판정한다.
        ("htd<d", "넣"), ("htd<<d", "니"), ("k/f<f", "과"),
    ] {
        for english in ["en_qwerty", "en_dvorak", "en_colemak", "en_colemak_dh", "en_workman"] {
            assert_eq!(run("galma_test", english, None, &to_keys(keys)), want, "{keys} ({english})");
        }
        if !keys.contains('<') {
            assert_eq!(eng_to_kor(keys, "galma_test", "en_qwerty"), want, "시뮬레이터 {keys}");
        }
    }
    assert_ne!(run("galma_test", "en_qwerty", None, &to_keys("kbD")), "귀", "false 글쇠는 합치지 않는다");
    // 규칙 세트의 galma 는 전역 값을 통째로 바꾼다.
    assert_eq!(run("galma_test", "en_qwerty", Some(&["double_final"]), &to_keys("kvD")), "곫");

    // 내장 갈마들이 자판. 3-P2 와 3-P3 은 한글 배열이 같다.
    let p3 = [
        ("hrd", "넣"), ("mfskgw", "한글"), ("jfsv", "앉"), ("pfe", "팥"), ("kkf", "까"),
        ("k/fs", "관"), ("k/ts", "괜"), ("j9cx", "웩"), ("j8d", "의"), ("kT", "걔"),
        ("u/d", "되"), ("uvD", "되"), ("uvd", "돟"), ("kfW", "갉"),
    ];
    let sin3 = [
        ("hrd", "넣"), ("mfskgw", "한글"), ("jfsv", "앉"), ("pfr", "팥"), ("kkf", "까"),
        ("k/fs", "관"), ("k/es", "괜"), ("jocc", "웩"), ("jid", "의"), ("kqs", "걘"),
        ("u/d", "되"), ("uvd", "돟"), ("kfwc", "갉"), ("ip", "ㅁㅍ"),
    ];
    for (layout, cases, double_final) in [
        ("ko_3bul_p3", &p3, ("mfE", "핥")),
        ("ko_3bul_p2", &p3, ("mfE", "핥")),
        ("ko_3bul_sin3_p2", &sin3, ("hrE", "넓")),
    ] {
        for (keys, want) in cases {
            assert_eq!(run(layout, "en_qwerty", None, &to_keys(keys)), *want, "{layout} {keys}");
            assert_eq!(eng_to_kor(keys, layout, "en_qwerty"), *want, "{layout} 시뮬레이터 {keys}");
        }
        let (keys, want) = double_final;
        assert_eq!(run(layout, "en_qwerty", Some(&["double_final_ext"]), &to_keys(keys)), want, "{layout}");
        let text = "값없이 되찾은 왜곡 의회 얘기 젖혀 읊다 꽃밭 부엌 쐐기 훑고 몫 뛰어";
        assert_eq!(eng_to_kor(&kor_to_eng(text, layout, "en_qwerty"), layout, "en_qwerty"), text, "{layout}");
    }

    // 역변환·타자 연습은 Shift 없는 글쇠를 찾는다(390 은 숫자열 `1` 에도 ㅎ 받침이 있다).
    assert_eq!(kor_to_eng("넣팥 되앉", "galma_test", "en_qwerty"), "ht1pfe u/djfsv");
    assert_eq!(syllable_keystrokes("galma_test", "en_qwerty", '팥').as_deref(), Some("pfe"));

    // 그 밖의 내장 세벌식. 표준어 받침과 이중모음을 모두 치고 되돌릴 수 있어야 한다.
    let text = "값없이 되찾은 왜곡 의회 얘기 젖혀 읊다 꽃밭 부엌 쐐기 훑고 몫 뛰어 앉아 닳은 삶 여덟 외곬 궤도 믿을 있는 싫다 많고 예쁜 교육 귤 야호";
    for (layout, cases, double_final) in [
        ("ko_3bul_87", &[("mfsugw", "한글")][..], None),
        ("ko_3bul_89", &[("mfskgw", "한글")], None),
        ("ko_3bul_sun1990", &[("mfskgw", "한글"), ("jf/", "앋")], None),
        ("ko_3bul_95", &[("mfskgw", "한글"), ("kG", "걔")], None),
        ("ko_3bul_2011", &[("mfskgw", "한글"), ("krs", "건"), ("kT", "걔"), ("kdt", "걔"), ("kdc", "계")], None),
        ("ko_3bul_2012", &[("mfskgw", "한글"), ("kfV", "갂"), ("kdt", "걔")], None),
        ("ko_3bul_314", &[("mfskgw", "한글"), ("krR", "갡"), ("kD", "걔"), ("k6d", "걔")], None),
        ("ko_3bul_2014", &[("kfd", "갇"), ("pff", "팥"), ("jfsd", "안ㅣ"), ("jfse", "앉"), ("kdt", "걔"), ("ktt", "걔"), ("k/fs", "관")], Some(("jfE", "앉"))),
        ("ko_3bul_2015", &[("kfd", "갛"), ("jfsd", "않"), ("kdt", "걔"), ("ktt", "개ㅐ"), ("k/fs", "관")], Some(("kfR", "갏"))),
        ("ko_3bul_2015m", &[("kfd", "갛"), ("kttk", "걔ㄱ"), ("krt", "걔"), ("krs", "갠")], Some(("kfR", "갏"))),
        ("ko_3bul_2015p", &[("kfd", "갛"), ("kdt", "걔"), ("ktt", "걔")], Some(("kfR", "갌"))),
        ("ko_3bul_18na", &[
            ("gkhrmn", "한글"), ("rkn", "갈"), ("rknn", "갘"), ("rkhh", "같"), ("rkhi", "갆"), ("rkii", "갛"),
            ("dmnbb", "읊"), ("rknh", "갍"), ("rk;", "갖"), ("rk;;", "갗"), ("rkJ", "값"), ("rkK", "갉"), ("roo", "걔"), ("rpp", "계"),
        ], None),
        ("ko_3bul_sin3_1995", &[("kfa", "강"), ("mfskgw", "한글"), ("k/fs", "관"), ("jocc", "웿"), ("Hf", "나")], None),
        ("ko_3bul_sin3_2003", &[("kfa", "강"), ("ji", "의"), ("k/fs", "관")], None),
        ("ko_3bul_sin3_2012", &[("kfa", "강"), ("ji", "의"), ("k/fs", "관"), ("kVF", "과"), ("kGD", "긔")], Some(("kfA", "갅"))),
        ("ko_3bul_sin3_2015", &[("kfe", "강"), ("kfs", "간"), ("js", "의"), ("k/fs", "관"), ("kvD", "괴")], None),
    ] {
        for (keys, want) in cases {
            assert_eq!(run(layout, "en_qwerty", None, &to_keys(keys)), *want, "{layout} {keys}");
            assert_eq!(eng_to_kor(keys, layout, "en_qwerty"), *want, "{layout} 시뮬레이터 {keys}");
        }
        if let Some((keys, want)) = double_final {
            assert_eq!(run(layout, "en_qwerty", Some(&["double_final_ext"]), &to_keys(keys)), want, "{layout} {keys}");
        }
        assert_eq!(eng_to_kor(&kor_to_eng(text, layout, "en_qwerty"), layout, "en_qwerty"), text, "{layout}");
    }

    // `key_meta` 글쇠 이름은 QWERTY 자리다: 같은 자리를 치면 영문 자판과 상관없이 같은 글이 나온다.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % n as u64).unwrap()
    };
    for _ in 0..150 {
        let len = 3 + next(6);
        let seq: Vec<(KeyCode, bool)> = (0..len).map(|_| (KEYS[next(KEYS.len())], next(4) == 0)).collect();
        for layout in ["ko_3bul390", "galma_test"] {
            let want = run(layout, "en_qwerty", None, &seq);
            for english in ["en_dvorak", "en_colemak"] {
                assert_eq!(run(layout, english, None, &seq), want, "{layout}+{english} {seq:?}");
            }
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}
