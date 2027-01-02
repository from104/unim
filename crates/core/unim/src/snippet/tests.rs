use super::*;

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "unim-snippet-test-{}-{}-{}",
        tag,
        std::process::id(),
        now_unix()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---- 검사 규칙 ---------------------------------------------------------------

#[test]
fn abbr_rules() {
    assert_eq!(validate_abbr("a"), Err(SnippetError::AbbrTooShort));
    assert_eq!(validate_abbr("가"), Err(SnippetError::AbbrTooShort));
    assert!(validate_abbr("ab").is_ok());
    assert!(validate_abbr("주소").is_ok());
    assert!(validate_abbr("ㄱㅅ").is_ok());
    assert!(validate_abbr("e-mail").is_ok());
    assert_eq!(validate_abbr("a.b"), Err(SnippetError::AbbrHasDot));
    assert_eq!(validate_abbr("a b"), Err(SnippetError::AbbrHasSpace));
    assert_eq!(validate_abbr("ab\n"), Err(SnippetError::AbbrHasSpace));
    assert!(validate_abbr(ABBR_SYMBOLS).is_ok());
    for bad in ["住所", "a😀", "café", "a\"b", "a(b", "a\\b", "ａｂ", "a\u{3164}", "a\u{200b}", "\u{1100}\u{1161}"] {
        assert_eq!(validate_abbr(bad), Err(SnippetError::AbbrBadChar), "{bad:?}");
    }
    assert!(validate_abbr(&"x".repeat(MAX_ABBR_CHARS)).is_ok());
    assert_eq!(
        validate_abbr(&"x".repeat(MAX_ABBR_CHARS + 1)),
        Err(SnippetError::AbbrTooLong)
    );
}

#[test]
fn text_rules() {
    assert_eq!(validate_text(""), Err(SnippetError::TextEmpty));
    assert!(validate_text("한 줄\t내용").is_ok());
    for nl in ["\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}"] {
        assert_eq!(validate_text(&format!("가{nl}나")), Err(SnippetError::TextHasNewline), "{nl:?}");
    }
    assert_eq!(MAX_TEXT_CHARS, 255);
    assert!(validate_text(&"가".repeat(MAX_TEXT_CHARS)).is_ok());
    assert_eq!(
        validate_text(&"가".repeat(MAX_TEXT_CHARS + 1)),
        Err(SnippetError::TextTooLong)
    );
}

#[test]
fn trigger_rules() {
    assert!(validate_trigger("..").is_ok());
    assert!(validate_trigger(";;").is_ok());
    assert!(validate_trigger(",.").is_ok());
    for bad in ["……", "·", "。", "가", "\t"] {
        assert_eq!(validate_trigger(bad), Err(SnippetError::TriggerInvalid), "{bad:?}");
    }
    assert!(validate_trigger(".").is_ok());
    assert_eq!(validate_trigger(""), Err(SnippetError::TriggerInvalid));
    assert_eq!(validate_trigger("....."), Err(SnippetError::TriggerInvalid));
    assert_eq!(validate_trigger("a."), Err(SnippetError::TriggerInvalid));
    assert_eq!(validate_trigger("ㄱ."), Err(SnippetError::TriggerInvalid));
    assert_eq!(validate_trigger(". "), Err(SnippetError::TriggerInvalid));
    assert_eq!(validate_trigger("1."), Err(SnippetError::TriggerInvalid));
}

#[test]
fn error_messages_do_not_carry_user_text() {
    // 오류 문구는 고정 문자열이다 — 약어·내용을 담을 자리가 없다.
    let mut s = SnippetStore::default();
    s.add("비밀약어", "비밀내용").unwrap();
    let e = s.add("비밀약어", "x").unwrap_err();
    let msg = e.to_string();
    assert!(!msg.contains("비밀"));
}

// ---- 편집 --------------------------------------------------------------------

#[test]
fn add_edit_remove() {
    let mut s = SnippetStore::default();
    s.add("addr", "서울시").unwrap();
    assert_eq!(s.add("addr", "x"), Err(SnippetError::Duplicate));
    s.add("tel", "010").unwrap();
    // 약어 바꾸기: 다른 항목과 겹치면 거부
    assert_eq!(s.edit("addr", Some("tel"), None), Err(SnippetError::Duplicate));
    // 같은 약어로 "바꾸기"는 허용(내용만 수정)
    s.edit("addr", Some("addr"), Some("부산시")).unwrap();
    assert_eq!(s.get("addr").unwrap().text, "부산시");
    s.edit("addr", Some("주소"), None).unwrap();
    assert!(s.get("addr").is_none());
    assert_eq!(s.get("주소").unwrap().text, "부산시");
    assert_eq!(s.edit("없음", None, Some("x")), Err(SnippetError::NotFound));
    assert_eq!(s.edit("주소", Some("a"), None), Err(SnippetError::AbbrTooShort));
    s.remove("주소").unwrap();
    assert_eq!(s.remove("주소"), Err(SnippetError::NotFound));
    assert_eq!(s.len(), 1);
}

#[test]
fn search_and_sort() {
    let mut s = SnippetStore::default();
    s.add("bb", "Hello World").unwrap();
    s.add("aa", "안녕하세요").unwrap();
    s.add("cc", "zeta").unwrap();
    assert_eq!(s.search("hello").len(), 1);
    assert_eq!(s.search("AA").len(), 1);
    assert_eq!(s.search("안녕").len(), 1);
    assert_eq!(s.search("").len(), 3);
    let by_abbr: Vec<&str> = s.sorted(SortKey::Abbr, false).iter().map(|x| x.abbr.as_str()).collect();
    assert_eq!(by_abbr, ["aa", "bb", "cc"]);
    let by_text_desc: Vec<&str> = s.sorted(SortKey::Text, true).iter().map(|x| x.abbr.as_str()).collect();
    assert_eq!(by_text_desc, ["aa", "cc", "bb"]);
}

// ---- 파일 --------------------------------------------------------------------

#[test]
fn hand_written_file_loads_and_drops_bad_entries() {
    let d = tmp_dir("hand");
    let p = d.join(FILE_NAME);
    std::fs::write(
        &p,
        "[[snippet]]\nabbr = \"ok\"\ntext = \"좋음\"\n\n\
         [[snippet]]\nabbr = \"a.b\"\ntext = \"점 있음\"\n\n\
         [[snippet]]\nabbr = \"ok\"\ntext = \"중복\"\n",
    )
    .unwrap();
    let mut l = SnippetStore::load_from_path(&p);
    assert_eq!(l.len(), 3, "파일 항목은 그대로 보관");
    assert_eq!(l.rejected_count(), 2);
    let i = l.index();
    assert_eq!(i.len(), 1);
    assert_eq!(i.get("ok"), Some("좋음"), "앞 항목이 이긴다");
    // 새 항목을 더해 저장해도 규칙 위반 항목은 지워지지 않는다.
    l.add("new", "추가").unwrap();
    l.save_to_path(&p).unwrap();
    let again = SnippetStore::load_from_path(&p);
    assert_eq!(again.len(), 4);
    assert_eq!(again.rejected_count(), 2);
    std::fs::remove_dir_all(&d).ok();
}

/// 예전 규칙으로 저장한 여러 줄·긴 내용과 기호 약어는 쓰지 않되 파일에서 지우지 않는다.
#[test]
fn entries_from_older_rules_are_kept_but_not_used() {
    let d = tmp_dir("older");
    let p = d.join(FILE_NAME);
    let long = "가".repeat(256);
    std::fs::write(
        &p,
        format!(
            "[[snippet]]\nabbr = \"multi\"\ntext = \"첫 줄\\n둘째 줄\"\ncreated_at = 7\n\n\
             [[snippet]]\nabbr = \"long\"\ntext = \"{long}\"\n\n\
             [[snippet]]\nabbr = \"住所\"\ntext = \"서울\"\n"
        ),
    )
    .unwrap();
    let mut s = SnippetStore::load_from_path(&p);
    assert_eq!(s.rejected_count(), 3);
    assert!(s.index().is_empty());
    s.add("new", "추가").unwrap();
    s.save_to_path(&p).unwrap();
    let mut s = SnippetStore::load_from_path(&p);
    assert_eq!(s.get("multi").unwrap().text, "첫 줄\n둘째 줄");
    assert_eq!(s.get("long").unwrap().text, long);
    assert_eq!(s.get("住所").unwrap().text, "서울");
    // 지웠다가 되돌려도 내용과 시각이 남는다.
    let entry = s.get("multi").unwrap().clone();
    s.remove("multi").unwrap();
    s.restore(&[entry.clone(), entry.clone()]).unwrap();
    assert_eq!(s.get("multi"), Some(&entry));
    assert_eq!(s.len(), 5, "같은 약어가 여럿이어도 모두 되살린다");
    assert_eq!(s.restore(&[entry]), Err(SnippetError::Duplicate));
    // 줄바꿈을 없애면 다시 쓴다.
    s.edit("multi", None, Some("첫 줄 둘째 줄")).unwrap();
    assert_eq!(s.index().get("multi"), Some("첫 줄 둘째 줄"));
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn unreadable_file_refuses_save() {
    let d = tmp_dir("bad");
    let p = d.join(FILE_NAME);
    std::fs::write(&p, "[[snippet]\nabbr = ").unwrap();
    let mut l = SnippetStore::load_from_path(&p);
    assert!(l.is_unreadable());
    assert!(l.is_empty());
    let e = l.save_to_path(&p).unwrap_err();
    assert!(crate::atomic_io::is_unreadable_err(&e));
    // 다른 인스턴스(정상 상태)라도 디스크 파일이 깨져 있으면 거부
    let mut fresh = SnippetStore::default();
    fresh.add("ab", "x").unwrap();
    assert!(crate::atomic_io::is_unreadable_err(&fresh.save_to_path(&p).unwrap_err()));
    // 원본은 그대로
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "[[snippet]\nabbr = ");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn newer_version_is_read_only() {
    let d = tmp_dir("ver");
    let p = d.join(FILE_NAME);
    std::fs::write(&p, "version = 9\n[[snippet]]\nabbr = \"ab\"\ntext = \"x\"\n").unwrap();
    let mut l = SnippetStore::load_from_path(&p);
    assert!(l.is_unreadable());
    assert!(l.save_to_path(&p).is_err());
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn snippets_file_is_private() {
    assert!(crate::private_files::is_private(Path::new("/x/snippets.toml")));
}

// ---- TSV ---------------------------------------------------------------------

#[test]
fn tsv_round_trip() {
    let mut s = SnippetStore::default();
    s.add("sig", "앞\t탭\\역슬래시").unwrap();
    s.add("ab", "plain").unwrap();
    let out = export_tsv(s.snippets());
    assert_eq!(out.lines().count(), 2, "한 항목 한 줄: {out:?}");
    let (ok, errs) = parse_tsv(&out);
    assert_eq!(errs, [] as [crate::snippet::TsvLineError; 0]);
    assert_eq!(ok[0], ("sig".into(), "앞\t탭\\역슬래시".into()));
    assert_eq!(ok[1], ("ab".into(), "plain".into()));
}

#[test]
fn tsv_parse_errors_and_skips() {
    let input = "\u{feff}# 주석\r\n\r\nab\t내용\r\nnotab\nx\t짧은 약어\na.b\t점\nok\t\nunk\t\\q그대로\nml\t첫\\n둘\n";
    let (ok, errs) = parse_tsv(input);
    assert_eq!(
        ok,
        vec![("ab".into(), "내용".into()), ("unk".into(), "\\q그대로".into())]
    );
    let lines: Vec<(usize, TsvError)> = errs.into_iter().map(|e| (e.line, e.error)).collect();
    assert_eq!(
        lines,
        vec![
            (4, TsvError::MissingTab),
            (5, TsvError::Invalid(SnippetError::AbbrTooShort)),
            (6, TsvError::Invalid(SnippetError::AbbrHasDot)),
            (7, TsvError::Invalid(SnippetError::TextEmpty)),
            (9, TsvError::Invalid(SnippetError::TextHasNewline)),
        ]
    );
}

#[test]
fn import_modes() {
    let mut s = SnippetStore::default();
    s.add("ab", "old").unwrap();
    s.add("cd", "same").unwrap();
    let entries = vec![
        ("ab".to_string(), "new".to_string()),
        ("cd".to_string(), "same".to_string()),
        ("ef".to_string(), "added".to_string()),
        ("x".to_string(), "bad".to_string()),
    ];
    let r = s.clone().import(&entries, false);
    assert_eq!(
        r,
        ImportReport { added: 1, updated: 0, skipped: 1, unchanged: 1, invalid: 1 }
    );
    let r = s.import(&entries, true);
    assert_eq!(r.updated, 1);
    assert_eq!(s.get("ab").unwrap().text, "new");
}
