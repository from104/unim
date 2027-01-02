//! libhangul 0.2.0 이 낸 결과와 글쇠마다 비교한다. 자료는 `tools/gen_libhangul_golden.py` 로 만든다.

use unim_hangul::keystroke::profile::ProfileRegistry;
use unim_hangul::{HangulInput, InputOptions};

/// 글쇠마다 화면에 보이는 글(확정 + 조합). `<` 는 Backspace.
fn run(input: &mut HangulInput, keys: &str) -> Vec<String> {
    input.reset();
    let mut done = String::new();
    keys.chars()
        .map(|key| {
            if key == '<' {
                if !input.backspace() {
                    done.pop();
                }
                done += &input.take_commit();
            } else {
                let used = input.press(key);
                done += &input.take_commit();
                if !used {
                    done.push(key);
                }
            }
            format!("{done}{}", input.preedit())
        })
        .collect()
}

/// 첫소리 없는 겹자음을 libhangul 은 한 글자(`ㄺ`)로, UNIM 은 두 글자(`ㄹㄱ`)로 보인다. 일부러 둔 차이라 두 글자로 맞춘다.
fn split_lone_clusters(text: &str) -> String {
    let clusters: Vec<char> = "ㄳㄱㅅㄵㄴㅈㄶㄴㅎㄺㄹㄱㄻㄹㅁㄼㄹㅂㄽㄹㅅㄾㄹㅌㄿㄹㅍㅀㄹㅎㅄㅂㅅ".chars().collect();
    let mut out = String::new();
    for c in text.chars() {
        match clusters.chunks(3).find(|p| p[0] == c) {
            Some(p) => out.extend(&p[1..]),
            None => out.push(c),
        }
    }
    out
}

#[test]
fn matches_libhangul() {
    // UNIM 이 더한 규칙 세트(빈 칸의 `/` 등)를 꺼야 같은 자판이 된다.
    let options = InputOptions { active_rule_sets: Some(Vec::new()), ..Default::default() };
    let registry = ProfileRegistry::builtin_only();
    let mut total = 0;
    let mut bad = Vec::new();
    for layout in ["ko_2bulstd", "ko_3bul390", "ko_3bul391"] {
        let mut input = HangulInput::with_registry(&registry, layout, "en_qwerty", &options).unwrap();
        for line in include_str!("libhangul.tsv").lines() {
            let mut cols = line.split('\t');
            let (name, keys, want) = (cols.next().unwrap(), cols.next().unwrap(), cols.next().unwrap());
            if name != layout {
                continue;
            }
            total += 1;
            // libhangul 은 가운뎃소리를 지운 자리에 첫소리를 이어 치면 채움 문자(U+1160)가 낀 글을 내고, 그 뒤로는
            // 완성 음절을 만들지 못한다. 그 글쇠부터는 비교하지 않는다.
            let want: Vec<&str> = want.split('|').take_while(|step| !step.contains('\u{1160}')).collect();
            let got = &run(&mut input, keys)[..want.len()];
            if split_lone_clusters(&got.join("|")) != split_lone_clusters(&want.join("|")) {
                bad.push(format!("{layout} {keys}\n  libhangul {want:?}\n  unim      {got:?}"));
            }
        }
    }
    assert!(total > 3000, "자료가 비었다: {total}");
    assert!(bad.is_empty(), "{total}개 중 {}개가 다름\n{}", bad.len(), bad[..bad.len().min(25)].join("\n"));
}

#[test]
fn only_noshift_two_bul_doubles_by_repeating() {
    let mut standard = HangulInput::new("ko_2bulstd").unwrap();
    for (keys, want) in [("rrk", "ㄱ가"), ("dltt", "잇ㅅ"), ("qkrr", "박ㄱ"), ("ajrrh", "먹고"), ("dlT", "있"), ("qkR", "밖")] {
        assert_eq!(standard.convert(keys), want, "{keys}");
    }
    let mut noshift = HangulInput::new("ko_2bul_noshift").unwrap();
    for (keys, want) in [("rrk", "까"), ("dltt", "있"), ("qkrr", "밖")] {
        assert_eq!(noshift.convert(keys), want, "{keys}");
    }
}
