
use super::tr_context::{TR_SOURCES, collect_tr_contexts, contextualize_po, parse_po};

const SLINT: &str = concat!(
    include_str!("../ui/settings.slint"),
    include_str!("../ui/parts.slint"),
    include_str!("../ui/strings.slint"),
    include_str!("../ui/snippet_add.slint"),
);
const PO_EN: &str = include_str!("../translations/en/LC_MESSAGES/unim-settings.po");

/// 화면의 모든 `@tr` 문자열에 영어 번역이 있어야 한다(빠지면 영어 화면에 한국어가 섞인다).
#[test]
fn every_tr_string_has_english_translation() {
    let contexts = collect_tr_contexts(SLINT);
    let (_, entries) = parse_po(PO_EN);
    let translated: std::collections::BTreeSet<&str> = entries
        .iter()
        // msgstr 줄들의 따옴표 안이 모두 비었으면 미번역이다.
        .filter(|e| {
            e.raw_msgstr
                .iter()
                .any(|l| !l.trim().trim_start_matches("msgstr").trim().trim_matches('"').is_empty())
        })
        .map(|e| e.msgid.as_str())
        .collect();
    let missing: Vec<&String> = contexts.keys().filter(|id| !translated.contains(id.as_str())).collect();
    assert!(missing.is_empty(), "영어 번역 없는 @tr {}건: {:?}", missing.len(), missing);
}

/// 영어 번역의 `{}` 자리표시자 개수가 원문과 같아야 한다(어긋나면 값이 빠지거나 `{}` 가 그대로 보인다).
/// 어순을 바꾸려고 번호를 붙인 `{0}`·`{1}` 도 같은 개수로 센다.
#[test]
fn english_placeholders_match_msgid() {
    let count = |s: &str| {
        let b = s.as_bytes();
        let mut n = 0;
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'{' {
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if j < b.len() && b[j] == b'}' {
                    n += 1;
                    i = j;
                }
            }
            i += 1;
        }
        n
    };
    let (_, entries) = parse_po(PO_EN);
    let bad: Vec<&str> = entries
        .iter()
        .filter(|e| {
            let msgstr: String = e
                .raw_msgstr
                .iter()
                .map(|l| l.trim().trim_start_matches("msgstr").trim().trim_matches('"'))
                .collect();
            !msgstr.is_empty() && count(&msgstr) != count(&e.msgid)
        })
        .map(|e| e.msgid.as_str())
        .collect();
    assert!(bad.is_empty(), "자리표시자 개수가 다른 번역: {bad:?}");
}

/// `@tr` 은 `TR_SOURCES` 의 파일에서만 모은다 — 다른 .slint 에 문자열을 두면 영어 번역에서 통째로 빠진다.
#[test]
fn only_listed_slint_files_carry_tr_strings() {
    let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut listed = String::new();
    for f in TR_SOURCES {
        listed.push_str(&std::fs::read_to_string(ui.join(f)).unwrap());
    }
    assert_eq!(listed, SLINT, "시험의 SLINT 와 TR_SOURCES 가 어긋남");
    for e in std::fs::read_dir(&ui).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.extension().is_some_and(|x| x == "slint") && !TR_SOURCES.contains(&name.as_str()) {
            let src = std::fs::read_to_string(&path).unwrap();
            assert!(!src.contains("@tr("), "{name} 에는 @tr 를 두지 않는다(TR_SOURCES 의 파일에서 넘겨 받을 것)");
        }
    }
}

/// 안내 문구의 '몇 초' 숫자(한국어 'N초 안에', 영어 'N seconds')가 되돌리기 시간과 모두 같다.
#[test]
fn undo_seconds_in_texts_match_window() {
    let secs = crate::UNDO_WINDOW_MS / 1000;
    let numbers_before = |text: &str, pat: &str| -> Vec<i32> {
        text.match_indices(pat)
            .filter_map(|(i, _)| {
                let head = &text[..i];
                let digits: String = head
                    .chars()
                    .rev()
                    .take_while(char::is_ascii_digit)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                digits.parse().ok()
            })
            .collect()
    };
    let ko = numbers_before(SLINT, "초 안에");
    assert_ne!(ko, [] as [i32; 0]);
    assert!(ko.iter().all(|&n| n == secs), "한국어 안내의 초가 다름: {ko:?}");
    let en = numbers_before(PO_EN, " seconds");
    assert!(en.contains(&secs), "영어 안내에 {secs} seconds 가 있어야 함");
}

/// 문맥 없는 .po 항목이 쓰인 컴포넌트마다 msgctxt 를 달고 복제돼야 한다.
#[test]
fn contextualize_adds_msgctxt_per_component() {
    let slint = "global Tr {\n    out property <string> a: @tr(\"가\");\n}\nexport component W inherits Window {\n    Text { text: @tr(\"가\"); }\n    Text { text: @tr(\"나\\n다\"); }\n}\n";
    let po = "msgid \"\"\nmsgstr \"\"\n\"Language: en\\n\"\n\nmsgid \"가\"\nmsgstr \"A\"\n\nmsgid \"나\\n다\"\nmsgstr \"B\"\n\nmsgid \"안 씀\"\nmsgstr \"X\"\n";
    let out = contextualize_po(po, &collect_tr_contexts(slint));
    assert!(out.contains("msgctxt \"Tr\"\nmsgid \"가\""));
    assert!(out.contains("msgctxt \"W\"\nmsgid \"가\""));
    assert!(out.contains("msgctxt \"W\"\nmsgid \"나\\n다\""));
    assert!(!out.contains("안 씀"));
    assert!(out.starts_with("msgid \"\"\nmsgstr \"\"\n\"Language: en\\n\""));
}
