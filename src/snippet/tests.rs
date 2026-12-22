use super::*;

fn idx(pairs: &[(&str, &str)]) -> SnippetIndex {
    let v: Vec<Snippet> = pairs
        .iter()
        .map(|(a, t)| Snippet {
            abbr: a.to_string(),
            text: t.to_string(),
            created_at: 0,
            updated_at: 0,
        })
        .collect();
    SnippetIndex::from_snippets(&v)
}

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
    assert!(validate_abbr(&"x".repeat(MAX_ABBR_CHARS)).is_ok());
    assert_eq!(
        validate_abbr(&"x".repeat(MAX_ABBR_CHARS + 1)),
        Err(SnippetError::AbbrTooLong)
    );
}

#[test]
fn text_rules() {
    assert_eq!(validate_text(""), Err(SnippetError::TextEmpty));
    assert!(validate_text("여러\n줄\t내용").is_ok());
    assert_eq!(
        validate_text(&"가".repeat(MAX_TEXT_CHARS + 1)),
        Err(SnippetError::TextTooLong)
    );
}

#[test]
fn trigger_rules() {
    assert!(validate_trigger("..").is_ok());
    assert!(validate_trigger(";;").is_ok());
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
fn toml_round_trip_with_quotes_and_newlines() {
    let d = tmp_dir("rt");
    let p = d.join(FILE_NAME);
    let mut s = SnippetStore::default();
    s.add("sig", "감사합니다.\n\"홍길동\" 드림\t'끝'\\").unwrap();
    s.add("주소", "서울특별시 # 주석 아님").unwrap();
    s.save_to_path(&p).unwrap();
    let raw = std::fs::read_to_string(&p).unwrap();
    assert!(raw.contains("[[snippet]]"), "표 배열 형식: {raw}");
    let l = SnippetStore::load_from_path(&p);
    assert!(!l.is_unreadable());
    assert_eq!(l.snippets(), s.snippets());
    std::fs::remove_dir_all(&d).ok();
}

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
fn missing_file_is_empty_and_saveable() {
    let d = tmp_dir("miss");
    let p = d.join("sub").join(FILE_NAME);
    let mut l = SnippetStore::load_from_path(&p);
    assert!(!l.is_unreadable());
    l.add("ab", "x").unwrap();
    l.save_to_path(&p).unwrap();
    assert_eq!(SnippetStore::load_from_path(&p).len(), 1);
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
    s.add("sig", "줄1\n줄2\t탭\\역슬래시\r").unwrap();
    s.add("ab", "plain").unwrap();
    let out = export_tsv(s.snippets());
    assert_eq!(out.lines().count(), 2, "한 항목 한 줄: {out:?}");
    let (ok, errs) = parse_tsv(&out);
    assert_eq!(errs, [] as [crate::snippet::TsvLineError; 0]);
    assert_eq!(ok[0], ("sig".into(), "줄1\n줄2\t탭\\역슬래시\r".into()));
    assert_eq!(ok[1], ("ab".into(), "plain".into()));
}

#[test]
fn tsv_parse_errors_and_skips() {
    let input = "\u{feff}# 주석\r\n\r\nab\t내용\r\nnotab\nx\t짧은 약어\na.b\t점\nok\t\nunk\t\\q그대로\n";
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

// ---- 매칭 --------------------------------------------------------------------

#[test]
fn match_basic_and_boundaries() {
    let i = idx(&[("addr", "서울시"), ("주소", "부산시")]);
    let m = find_match("내 addr..", "..", &i, false).unwrap();
    assert_eq!(m.abbr, "addr");
    assert_eq!(m.text, "서울시");
    assert_eq!(m.start_char, 2);
    assert_eq!(m.matched_chars, 6);
    // 꼬리 맨 앞: start_is_boundary 를 따른다
    assert!(find_match("addr..", "..", &i, true).is_some());
    assert!(find_match("addr..", "..", &i, false).is_none());
    // 앞이 글자·숫자·_ 이면 경계 아님
    assert!(find_match("xaddr..", "..", &i, true).is_none());
    assert!(find_match("1addr..", "..", &i, true).is_none());
    assert!(find_match("_addr..", "..", &i, true).is_none());
    assert!(find_match("우리주소..", "..", &i, true).is_none());
    // 구두점·줄바꿈·괄호 뒤는 경계
    assert!(find_match("(addr..", "..", &i, false).is_some());
    assert!(find_match("끝.\n주소..", "..", &i, false).is_some());
    assert!(find_match("a,주소..", "..", &i, false).is_some());
    // 트리거가 하나뿐이면 아님
    assert!(find_match("addr.", "..", &i, true).is_none());
    // 대소문자 구분
    assert!(find_match("Addr..", "..", &i, true).is_none());
}

#[test]
fn match_triple_dot_is_not_abbr_plus_trigger() {
    // "addr..." → 약어 "addr." 은 규칙상 없음 → 매칭 없음(말줄임표 입력 보호).
    let i = idx(&[("addr", "x")]);
    assert!(find_match("addr...", "..", &i, true).is_none());
}

#[test]
fn match_prefers_longest_with_boundary() {
    let i = idx(&[("e-mail", "LONG"), ("mail", "SHORT")]);
    assert_eq!(find_match(" e-mail..", "..", &i, false).unwrap().text, "LONG");
    // "e-mail" 앞이 경계가 아니면 "-" 뒤의 "mail" 로 맞는다
    assert_eq!(find_match("xe-mail..", "..", &i, false).unwrap().text, "SHORT");
}

#[test]
fn match_custom_trigger() {
    let i = idx(&[("ab", "X")]);
    assert!(find_match(" ab;;", ";;", &i, false).is_some());
    assert!(find_match(" ab..", ";;", &i, false).is_none());
    let m = find_match(" ab,", ",", &i, false).unwrap();
    assert_eq!(m.matched_chars, 3);
}

#[test]
fn match_empty_index_or_trigger() {
    assert!(find_match(" ab..", "..", &SnippetIndex::default(), true).is_none());
    assert!(find_match(" ab..", "", &idx(&[("ab", "X")]), true).is_none());
}
