//! 사용자 영문 자판이 엔진·자동 오타 교정·한글 맵·팝업 라벨에서 같은 배열로 쓰이는지.
//!
//! 환경변수(`UNIM_CONFIG_DIR`)를 건드리므로 이 파일은 테스트 함수 하나만 둔다.

use unim::auto_typefix::{KeystrokeBuffer, check_forward_for_config};
use unim::config::{Config, InputCategory, english_layout_home_row_labels, english_layout_top_row_labels};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode as K, ModifierState};
use unim::keystroke::profile::ProfileRegistry;
use unim::typefix::{KorToEng, KoreanSimulator};
use unim::typefix_blacklist::Blacklist;
use unim::keystroke::{EnglishKeymap, cached_english_keymap, user_english_layouts};

fn config(english: &str, korean: &str) -> Config {
    let mut c = Config::default();
    c.engine.korean.layout = korean.into();
    c.engine.english.layout = english.into();
    c.engine.auto_english.enabled = false;
    c
}

fn type_keys(e: &mut InputEngine, c: &Config, mode: InputCategory, keys: &[(K, bool)]) -> String {
    e.set_input_category(mode);
    let mut out = String::new();
    for &(k, shift) in keys {
        if e.press_key(k, ModifierState { shift, ..ModifierState::default() }, c).commit_changed {
            out.push_str(e.commit_str());
            e.clear_commit();
        }
    }
    out + e.preedit_str()
}

fn run(english: &str, korean: &str, mode: InputCategory, keys: &[(K, bool)]) -> String {
    let c = config(english, korean);
    type_keys(&mut InputEngine::new(&c), &c, mode, keys)
}

/// 내장·사용자 영문 자판의 모든 글쇠가 한글 상태에서 QWERTY 와 같은 글자를 내는지. 사용자 자판을 써 둔 뒤 부른다.
fn check_korean_positions() {
    use InputCategory::{English, Korean};
    // 자모가 없는 자리의 부호·숫자도 영문 자판과 상관없이 QWERTY 자리대로 나온다(Dvorak 의 `.` 자리에서 `v` 가
    // 나오던 결함). 글자열로 바꾸는 쪽(자동 오타 교정·선택한 글 바꾸기)도 엔진과 같아야 한다.
    let all: Vec<K> = (1..60).map(K::from_evdev_keycode).filter(|k| k.is_character_key() && *k != K::Space).collect();
    assert_eq!(all.len(), 47);
    let strokes: Vec<(K, bool)> = all.iter().flat_map(|&k| [(k, false), (k, true)]).collect();
    let each_key = |english: &str, korean: &str| -> Vec<String> {
        let c = config(english, korean);
        let mut e = InputEngine::new(&c);
        strokes
            .iter()
            .map(|&key| {
                let out = type_keys(&mut e, &c, Korean, &[key]);
                e.reset();
                out
            })
            .collect()
    };
    for korean in ["ko_2bulstd", "ko_2bul_noshift", "ko_3bul390", "ko_3bul_noshift", "ko_3bul_p3", "ko_3bul_anmatae"] {
        let expected = each_key("qwerty", korean);
        for name in ["dvorak", "colemak", "colemak_dh", "workman", "my_swap", "my_dvorak", "my_twice", "my_same"] {
            assert_eq!(each_key(name, korean), expected, "{name} {korean}");
            let keymap = EnglishKeymap::for_layout(&ProfileRegistry::new(), name);
            let mut to_korean = KoreanSimulator::from_layouts(korean, name);
            let mut to_keys = KorToEng::new(korean, name);
            // 띄어쓰기와 글에 섞인 영문자는 그대로 둔다.
            assert_eq!(to_korean.convert(" "), " ", "{name} {korean}");
            assert_eq!(to_keys.convert("FREE Q"), "FREE Q", "{name} {korean}");
            for (&(k, shift), out) in strokes.iter().zip(&expected) {
                let typed = keymap.get_char(k, shift).unwrap();
                if keymap.is_shared(typed) {
                    continue;
                }
                let typed = typed.to_string();
                assert_eq!(&to_korean.convert(&typed), out, "{name} {korean} {k:?} {shift}");
                if korean == "ko_2bulstd" && out.is_ascii() {
                    assert_eq!(to_keys.convert(out), typed, "{name} {k:?} {shift}");
                }
            }
        }
    }
    assert_eq!(run("dvorak", "ko_2bulstd", Korean, &[(K::R, false), (K::K, false), (K::Period, false)]), "가.");
    // Colemak·Workman 자판 파일의 `}` 앞에 빈칸이 있어 영문 상태에서 빈칸이 나오던 결함.
    for name in ["colemak", "colemak_dh", "workman"] {
        assert_eq!(run(name, "ko_2bulstd", English, &[(K::BracketRight, true)]), "}", "{name}");
    }
    assert_eq!(run("colemak", "ko_2bulstd", Korean, &[(K::Semicolon, false), (K::Semicolon, true)]), ";:");
}

#[test]
fn user_english_layout_is_used_everywhere() {
    use InputCategory::{English, Korean};
    let root = std::env::temp_dir().join(format!("unim-uel-{}", std::process::id()));
    let dir = root.join("unim").join("layouts");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, body: &str| {
        let json = format!(r#"{{"schema_version":1,"language":"english","name":"{name}","type":"qwerty",{body}}}"#);
        std::fs::write(dir.join(format!("{name}.json")), json).unwrap();
    };
    let row = |keys: &str| {
        let cells: Vec<String> = keys.chars().map(|c| format!("\"{}\"", if c == '_' { String::new() } else { c.to_string() })).collect();
        format!("[{}]", cells.join(","))
    };
    // Q·W 를 맞바꾸고 나머지는 비운 자판(키맵 스튜디오의 「새 자판」은 빈 글쇠로 시작한다).
    let swapped = format!(
        r#""layout":{{"lower":{{"2nd":{}}},"upper":{{"2nd":{}}}}}"#, row("wq__________"), row("WQ"));
    write("my_swap", &swapped);
    // 드보락을 물려받아 위 줄만 고친 자판.
    write("my_dvorak", &format!(
        r#""inherits":"en_dvorak","layout":{{"lower":{{"2nd":{}}},"upper":{{}}}}"#, row("é,.pyfgcrl/=")));
    // A 자리에도 q 를 둔 자판: 같은 글자를 내는 글쇠가 둘이다.
    write("my_twice", &format!(r#""layout":{{"lower":{{"3rd":{}}},"upper":{{}}}}"#, row("q")));
    // Shift 를 눌러도 같은 글자가 나오는 글쇠가 있고, 두벌식이 안 쓰는 자리(;)에 영문자를 둔 드보락.
    write("my_same", &format!(r#""inherits":"en_dvorak","layout":{{"lower":{{}},"upper":{{"2nd":{}}}}}"#, row("'<>PYFGCRL?+")));
    // 상속할 자판이 없어도 엔진은 있는 글쇠로 쓴다. 목록에서도 고를 수 있어야 한다.
    write("orphan", r#""inherits":"gone","layout":{"lower":{},"upper":{}}"#);
    // 깨진 파일과 언어가 다른 자판은 QWERTY 로 떨어진다.
    std::fs::write(dir.join("broken.json"), "{").unwrap();
    // SAFETY: 다른 스레드를 띄우기 전에 프로세스에서 한 번만 부른다.
    unsafe { std::env::set_var("UNIM_CONFIG_DIR", &root) };

    let hello = [(K::Q, true), (K::W, false), (K::E, false), (K::Num1, true), (K::Backslash, false)];
    assert_eq!(run("my_swap", "ko_2bulstd", English, &hello), "Wqe!\\");
    assert_eq!(run("my_dvorak", "ko_2bulstd", English, &[(K::Q, false), (K::S, false), (K::Minus, false)]), "éo[");
    for name in ["qwerty", "broken", "none", "ko_3bul390"] {
        assert_eq!(run(name, "ko_2bulstd", English, &hello), "Qwe!\\", "{name}");
    }

    // 한글은 영문 자판과 상관없이 글쇠 자리로 나온다. 갈마들이(key_meta)와 겹친 글자도 같다.
    let place = [(K::Q, false), (K::K, false), (K::A, false), (K::Q, true), (K::L, false), (K::W, false), (K::Num1, false)];
    let galma = [(K::H, false), (K::R, false), (K::D, false), (K::Slash, false), (K::A, false)];
    for name in ["my_swap", "my_dvorak", "my_twice", "my_same", "orphan"] {
        for (korean, keys) in [("ko_2bulstd", &place[..]), ("ko_3bul390", &place), ("ko_3bul_p3", &galma)] {
            assert_eq!(run(name, korean, Korean, keys), run("qwerty", korean, Korean, keys), "{name} {korean}");
        }
    }
    check_korean_positions();

    // 어느 글쇠를 눌렀는지 알 수 없는 글자가 섞이면 교정하지 않는다(ㅂㅈ 자리의 `q` 를 ㅁ 으로 볼 수 있다).
    let forward = |name: &str, keys: &[K]| {
        let mut buf = KeystrokeBuffer::new();
        for &k in keys {
            buf.push(k, ModifierState::default());
        }
        let c = config(name, "ko_2bulstd");
        check_forward_for_config(&buf, &c.engine.auto_typefix, &c, &Blacklist::default()).map(|f| f.corrected)
    };
    let hello_keys = [K::D, K::K, K::S, K::S, K::U, K::D];
    assert_eq!(forward("my_twice", &hello_keys).as_deref(), Some("안녕"));
    let bananas = [K::Q, K::K, K::S, K::K, K::S, K::K];
    assert_eq!(forward("my_swap", &bananas).as_deref(), Some("바나나"));
    assert_eq!(forward("my_twice", &bananas), None);

    // 교정이 기억하는 글자는 엔진이 넣은 글자와 같아야 한다.
    let reg = ProfileRegistry::new();
    for name in ["my_swap", "my_dvorak", "my_twice", "dvorak", "en_dvorak", "none"] {
        let keymap = EnglishKeymap::for_layout(&reg, name);
        for k in [K::Q, K::W, K::A, K::S, K::Z, K::Slash, K::Backquote, K::Backslash] {
            for shift in [false, true] {
                assert_eq!(k.to_char_for_layout(name, shift), keymap.get_char(k, shift), "{name} {k:?}");
            }
        }
    }
    assert_eq!(unim::typefix::eng_to_kor("wk", "ko_2bulstd", "my_swap"), "바");
    assert_eq!(unim::typefix::kor_to_eng("바", "ko_2bulstd", "my_swap"), "wk");
    assert_eq!(english_layout_top_row_labels("my_swap"), "WQERTYUIO");
    assert_eq!(english_layout_home_row_labels("my_twice"), "QSDFGHJKL");

    let names: Vec<String> = user_english_layouts(&reg).into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["my_dvorak", "my_same", "my_swap", "my_twice", "orphan"]);

    // 쓰는 중에 파일을 고치면 이름이 같아도 다시 읽는다(데몬은 폴더 변화를 보고 이 함수를 부른다).
    let c = config("my_swap", "ko_2bulstd");
    let mut e = InputEngine::new(&c);
    assert_eq!(cached_english_keymap("my_swap").get_char(K::E, false), Some('e'));
    write("my_swap", &swapped.replace(&row("wq__________"), &row("wqx")));
    e.rebuild_korean_context(&c);
    assert_eq!(type_keys(&mut e, &c, English, &[(K::E, false)]), "x");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(cached_english_keymap("my_swap").get_char(K::E, false), Some('x'));

    let _ = std::fs::remove_dir_all(&root);
}
