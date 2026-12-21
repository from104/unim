//! 내장 한글 지문 + 사용자 정의 텍스트 슬롯.
//!
//! `data/corpus_ko.txt`의 포맷:
//! ```text
//! ### short
//! 짧은 문장 1
//! 짧은 문장 2
//! ### medium
//! ...
//! ```
//! 같은 라벨 안의 모든 줄은 `\n`으로 합쳐져 한 덩어리로 노출된다.
//!
//! 사용자 정의 지문은 `$XDG_CONFIG_HOME/unim-typing-practice/corpora/*.txt` 에
//! 저장된 일반 텍스트. 파일 stem(확장자 제외) 이 곧 표시 이름. 2000 byte 상한.

use std::fs;
use std::path::{Path, PathBuf};

const BUILTIN: &str = include_str!("../data/corpus_ko.txt");

/// 사용자 정의 지문 크기 상한 (byte).
pub const USER_CORPUS_MAX_BYTES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorpusKind {
    Short,
    Medium,
    Long,
}

impl CorpusKind {
    pub fn all() -> [CorpusKind; 3] {
        [Self::Short, Self::Medium, Self::Long]
    }
    pub fn label(&self) -> &'static str {
        match self {
            CorpusKind::Short => "short",
            CorpusKind::Medium => "medium",
            CorpusKind::Long => "long",
        }
    }
    pub fn i18n_key(&self) -> &'static str {
        match self {
            CorpusKind::Short => "corpus_short",
            CorpusKind::Medium => "corpus_medium",
            CorpusKind::Long => "corpus_long",
        }
    }
}

pub fn load(kind: CorpusKind) -> String {
    parse_section(BUILTIN, kind.label())
}

/// 사용자 corpus 1개의 메타 정보.
#[derive(Debug, Clone)]
pub struct UserCorpus {
    /// 파일 stem (확장자 제외) — 드롭다운 표시 이름.
    pub name: String,
    /// 절대 경로.
    pub path: PathBuf,
}

/// 통합 corpus 식별자 — 빌트인 3종 + 사용자 정의 N종.
#[derive(Debug, Clone)]
pub enum CorpusEntry {
    Builtin(CorpusKind),
    User(UserCorpus),
}

impl CorpusEntry {
    /// 드롭다운 표시용 라벨 (이미 번역 적용된 String).
    pub fn display_label(&self) -> String {
        match self {
            CorpusEntry::Builtin(k) => rust_i18n::t!(k.i18n_key()).to_string(),
            CorpusEntry::User(u) => u.name.clone(),
        }
    }
    /// 실제 본문 텍스트.
    pub fn text(&self) -> String {
        match self {
            CorpusEntry::Builtin(k) => load(*k),
            // 이전 버전·외부에서 넣은 파일도 칠 수 있는 글자로 정리해 연다.
            CorpusEntry::User(u) => {
                let raw = read_user_text(&u.path);
                crate::text_norm::sanitize_for_typing(&raw).0
            }
        }
    }
}

/// 사용자 지문 파일을 읽는 상한. 가져오기 상한(2000 byte)보다 넉넉하게 잡아 외부에서 넣은 파일도
/// 열되, 너무 큰 파일은 목록을 그릴 때마다 읽지 않는다.
const USER_CORPUS_READ_MAX: u64 = 64 * 1024;

/// 일반 파일이고 읽기 상한 이내일 때만 읽는다(FIFO·장치 파일 링크로 멈추지 않게).
fn read_user_text(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() <= USER_CORPUS_READ_MAX => fs::read_to_string(path).unwrap_or_default(),
        _ => String::new(),
    }
}

/// 사용자 corpus 디렉토리 — `$XDG_CONFIG_HOME/unim-typing-practice/corpora/`
/// (`XDG_CONFIG_HOME` 미설정 시 `$HOME/.config/...`, Windows 는 `%APPDATA%\unim-typing-practice\corpora`).
pub fn user_corpus_dir() -> PathBuf {
    crate::platform::config_base_dir()
        .join("unim-typing-practice")
        .join("corpora")
}

/// 저장된 사용자 corpus 목록 — 이름 사전식 정렬.
pub fn list_user_corpora() -> Vec<UserCorpus> {
    list_user_corpora_in(&user_corpus_dir())
}

fn list_user_corpora_in(dir: &Path) -> Vec<UserCorpus> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<UserCorpus> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("txt") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            out.push(UserCorpus {
                name: stem.to_string(),
                path,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 사용자 corpus 저장. 2000 byte 초과면 거부.
///
/// `name` 은 파일 stem 으로 사용되며 안전 문자(영숫자/한글/`-`/`_`/공백) 만 허용.
/// 공백은 `_` 로 치환. 결과 stem 이 비면 거부.
/// 같은 이름이 이미 있으면 덮어쓰지 않고 `이름_2`, `이름_3` … 으로 비켜 저장한다.
pub fn save_user_corpus(name: &str, text: &str) -> Result<UserCorpus, String> {
    save_user_corpus_in(&user_corpus_dir(), name, text)
}

fn save_user_corpus_in(dir: &Path, name: &str, text: &str) -> Result<UserCorpus, String> {
    let bytes = text.len();
    if bytes > USER_CORPUS_MAX_BYTES {
        return Err(format!(
            "size {} bytes exceeds limit {}",
            bytes, USER_CORPUS_MAX_BYTES
        ));
    }
    // 줄바꿈을 \n 으로 통일: Windows(\r\n), Classic Mac(\r) → Unix(\n).
    // 이래야 start_session 의 split('\n') 이 모든 환경에서 의도대로 동작.
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    // NFC 합성 + 칠 수 없는 기호 치환/제거(제거분은 경고) — 입력기가 만드는 NFC 와 맞춘다.
    let (normalized, dropped) = crate::text_norm::sanitize_for_typing(&normalized);
    if dropped > 0 {
        eprintln!("unim-typing-practice: 자판으로 칠 수 없는 글자 {dropped}개를 연습 문장에서 제외했습니다");
    }
    if normalized.trim().is_empty() {
        return Err("empty text".into());
    }
    let safe = sanitize_corpus_name(name)?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir: {e}"))?;
    // 기존 지문을 덮어쓰지 않도록 비어 있는 이름을 고른다.
    let mut final_name = safe.clone();
    let mut n = 2u32;
    while dir.join(format!("{final_name}.txt")).exists() {
        final_name = format!("{safe}_{n}");
        n += 1;
    }
    let path = dir.join(format!("{final_name}.txt"));
    // 원자적 저장 — 쓰기 도중 중단돼도 반쪽 파일이 남지 않는다.
    unim::atomic_io::atomic_write(&path, &normalized).map_err(|e| format!("write: {e}"))?;
    Ok(UserCorpus {
        name: final_name,
        path,
    })
}

/// 사용자 corpus 이름 변경.
///
/// - `new_name` 은 sanitize_corpus_name 검증 통과 필수.
/// - 새 이름이 기존과 동일하면 no-op.
/// - 새 이름의 파일이 이미 존재하면 거부 (중복).
/// - 본문은 그대로 유지 (재정규화 없음).
pub fn rename_user_corpus(old: &UserCorpus, new_name: &str) -> Result<UserCorpus, String> {
    let dir = old
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(user_corpus_dir);
    let safe = sanitize_corpus_name(new_name)?;
    if safe == old.name {
        return Ok(old.clone());
    }
    let new_path = dir.join(format!("{}.txt", safe));
    if name_taken(&dir, &safe) {
        return Err(format!("\"{safe}\" already exists"));
    }
    fs::rename(&old.path, &new_path).map_err(|e| format!("rename: {e}"))?;
    Ok(UserCorpus {
        name: safe,
        path: new_path,
    })
}

/// 이름 변경 입력의 판정 — `rename_user_corpus` 가 저장 때 쓰는 규칙과 같은 기준.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameCheck {
    /// 저장 가능. 값은 실제로 저장될 이름(공백은 `_`, 허용 밖 글자는 빠짐, 64자까지).
    Ok(String),
    /// 지금 이름과 같다(저장해도 바뀌는 것 없음).
    Unchanged,
    /// 입력이 비었거나 공백뿐.
    Empty,
    /// 쓸 수 있는 글자가 하나도 없다.
    Invalid,
    /// 같은 이름의 지문이 이미 있다. 값은 저장될 이름.
    Duplicate(String),
}

impl NameCheck {
    /// 이 입력으로 이름 변경을 저장할 수 있는가.
    pub fn can_save(&self) -> bool {
        matches!(self, NameCheck::Ok(_) | NameCheck::Unchanged)
    }
}

/// 같은 이름의 지문 파일이 이미 있는가. 대소문자를 구분하지 않는 파일 시스템(Windows 등)에서
/// 자기 자신 파일에 걸려 대소문자만 바꾸는 이름 변경이 막히지 않도록, 폴더 목록의 실제 이름으로 비교한다.
fn name_taken(dir: &Path, safe: &str) -> bool {
    list_user_corpora_in(dir).iter().any(|c| c.name == safe)
}

/// 이름 변경 입력을 저장하지 않고 판정한다 (`rename_user_corpus` 와 같은 규칙).
pub fn check_rename(old: &UserCorpus, new_name: &str) -> NameCheck {
    // 공백만 있는 입력은 저장 규칙상 `_` 로 바뀌어 저장되므로(sanitize) 비었다고 막지 않는다.
    if new_name.is_empty() {
        return NameCheck::Empty;
    }
    let Ok(safe) = sanitize_corpus_name(new_name) else {
        return NameCheck::Invalid;
    };
    if safe == old.name {
        return NameCheck::Unchanged;
    }
    let dir = old
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(user_corpus_dir);
    if name_taken(&dir, &safe) {
        return NameCheck::Duplicate(safe);
    }
    NameCheck::Ok(safe)
}

/// 사용자 corpus 삭제. 파일이 없으면 Ok(no-op).
pub fn delete_user_corpus(c: &UserCorpus) -> Result<(), String> {
    match fs::remove_file(&c.path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove: {e}")),
    }
}

/// 파일 stem 으로 안전한 이름 산출 — 영숫자/한글/`_`/`-` 만 허용, 공백 → `_`,
/// 최대 64자. 결과가 빈 문자열이면 Err.
fn sanitize_corpus_name(name: &str) -> Result<String, String> {
    let safe: String = name
        .chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    if safe.is_empty() {
        return Err("invalid name".into());
    }
    Ok(safe)
}

fn parse_section(src: &str, label: &str) -> String {
    let mut out = String::new();
    let mut in_section = false;
    for line in src.lines() {
        if let Some(stripped) = line.strip_prefix("### ") {
            in_section = stripped.trim() == label;
            continue;
        }
        if in_section {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_corpus_is_non_empty() {
        let s = load(CorpusKind::Short);
        assert!(!s.is_empty());
        assert!(s.contains('하') || s.contains('한'));
    }

    #[test]
    fn medium_and_long_are_distinct() {
        assert_ne!(load(CorpusKind::Medium), load(CorpusKind::Long));
    }

    #[test]
    fn unknown_section_yields_empty() {
        assert_eq!(parse_section(BUILTIN, "ghost_section"), "");
    }

    /// 실제 사용자 설정 디렉토리를 건드리지 않는 임시 디렉토리.
    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "unim-tp-corpus-{}-{}-{}",
                tag,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = fs::remove_dir_all(&p);
            TmpDir(p)
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn save_rejects_oversize() {
        let t = TmpDir::new("big");
        let big = "가".repeat(USER_CORPUS_MAX_BYTES); // '가' = 3 byte → 6000 byte.
        assert!(save_user_corpus_in(&t.0, "oversize_test", &big).is_err());
    }

    #[test]
    fn save_normalizes_nfc_and_drops_untypeable() {
        let t = TmpDir::new("nfc");
        // 조합형 자모 + 엠대시 + 이모지.
        let c = save_user_corpus_in(&t.0, "n", "\u{1112}\u{1161}\u{11AB} \u{2014} x😀").unwrap();
        let body = fs::read_to_string(&c.path).unwrap();
        assert_eq!(body, "한 - x");
    }

    #[test]
    fn save_rejects_empty() {
        let t = TmpDir::new("empty");
        assert!(save_user_corpus_in(&t.0, "empty_test", "   \n\t").is_err());
    }

    #[test]
    fn save_normalizes_line_endings() {
        let t = TmpDir::new("crlf");
        let saved = save_user_corpus_in(&t.0, "crlf_test", "a\r\nb\rc\nd").expect("ok");
        let read = fs::read_to_string(&saved.path).expect("read");
        assert_eq!(read, "a\nb\nc\nd", "\\r\\n 과 \\r 가 \\n 으로 정규화되어야");
    }

    #[test]
    fn save_sanitizes_name() {
        let t = TmpDir::new("name");
        assert!(save_user_corpus_in(&t.0, "!!!@@@", "hi").is_err(), "안전 문자 없으면 거부");
    }

    #[test]
    fn save_never_overwrites_existing() {
        let t = TmpDir::new("noover");
        let a = save_user_corpus_in(&t.0, "same", "first").expect("a");
        let b = save_user_corpus_in(&t.0, "same", "second").expect("b");
        assert_eq!(a.name, "same");
        assert_eq!(b.name, "same_2");
        assert_eq!(fs::read_to_string(&a.path).unwrap(), "first");
        assert_eq!(fs::read_to_string(&b.path).unwrap(), "second");
        assert_eq!(list_user_corpora_in(&t.0).len(), 2);
    }

    #[test]
    fn rename_rejects_duplicate() {
        let t = TmpDir::new("dup");
        let _ = save_user_corpus_in(&t.0, "dup_a", "x").expect("a");
        let b = save_user_corpus_in(&t.0, "dup_b", "y").expect("b");
        assert!(rename_user_corpus(&b, "dup_a").is_err(), "기존과 충돌하는 이름은 거부");
    }

    #[test]
    fn rename_changes_path_and_name() {
        let t = TmpDir::new("ren");
        let c = save_user_corpus_in(&t.0, "ren_src", "hello").expect("save");
        let renamed = rename_user_corpus(&c, "ren_dst").expect("rename");
        assert_eq!(renamed.name, "ren_dst");
        assert!(renamed.path.exists());
        assert!(!c.path.exists(), "원본 파일은 사라져야");
    }

    #[test]
    fn check_rename_matches_rename_result() {
        let t = TmpDir::new("chk");
        let a = save_user_corpus_in(&t.0, "chk_a", "x").expect("a");
        let b = save_user_corpus_in(&t.0, "chk_b", "y").expect("b");
        assert_eq!(check_rename(&b, ""), NameCheck::Empty);
        assert_eq!(check_rename(&b, "   "), NameCheck::Ok("___".into()), "공백만이면 저장 규칙대로 _ 로 저장");
        assert_eq!(check_rename(&b, "!!@@"), NameCheck::Invalid);
        assert_eq!(check_rename(&b, "chk_b"), NameCheck::Unchanged);
        assert_eq!(check_rename(&b, "chk a"), NameCheck::Duplicate("chk_a".into()));
        assert_eq!(check_rename(&b, "chk_a"), NameCheck::Duplicate("chk_a".into()));
        assert_eq!(check_rename(&b, "새 이름!"), NameCheck::Ok("새_이름".into()));
        // 판정과 실제 저장 결과가 같다.
        for name in ["", "   ", "!!@@", "chk_b", "chk_b!!!", "chk_a", "새 이름!", &"가".repeat(80)] {
            let can = check_rename(&b, name).can_save();
            assert_eq!(can, rename_user_corpus(&b, name).is_ok(), "{name:?}");
            // 저장에 성공했으면 되돌려 다음 입력과 겹치지 않게 한다.
            let cur = list_user_corpora_in(&t.0).into_iter().find(|c| c.path != a.path).unwrap();
            if cur.name != "chk_b" {
                rename_user_corpus(&cur, "chk_b").unwrap();
            }
        }
        assert_eq!(check_rename(&b, &"가".repeat(80)), NameCheck::Ok("가".repeat(64)));
    }

    #[test]
    fn rename_allows_case_only_change_but_not_other_existing() {
        let t = TmpDir::new("case");
        let a = save_user_corpus_in(&t.0, "Case_a", "x").expect("a");
        // 이름만 대소문자가 다른 새 이름은 다른 지문과 겹치지 않는 한 허용한다.
        assert_eq!(check_rename(&a, "case_a"), NameCheck::Ok("case_a".into()));
        let b = save_user_corpus_in(&t.0, "case_b", "y").expect("b");
        assert_eq!(check_rename(&b, "Case_a"), NameCheck::Duplicate("Case_a".into()));
    }

    #[test]
    fn user_text_skips_directories_and_oversize_files() {
        let t = TmpDir::new("read");
        let ok = save_user_corpus_in(&t.0, "ok", "hello").expect("ok");
        assert_eq!(read_user_text(&ok.path), "hello");
        // 일반 파일이 아닌 것(폴더)은 읽지 않는다.
        let dir_path = t.0.join("dir.txt");
        fs::create_dir_all(&dir_path).unwrap();
        assert_eq!(read_user_text(&dir_path), "");
        // 읽기 상한을 넘는 파일은 읽지 않는다.
        let big = t.0.join("big.txt");
        fs::write(&big, "a".repeat(USER_CORPUS_READ_MAX as usize + 1)).unwrap();
        assert_eq!(read_user_text(&big), "");
        assert_eq!(read_user_text(&t.0.join("missing.txt")), "");
    }

    #[test]
    fn delete_is_idempotent_on_missing() {
        let t = TmpDir::new("del");
        let phantom = UserCorpus {
            name: "missing".into(),
            path: t.0.join("nonexistent_phantom_corpus.txt"),
        };
        assert!(delete_user_corpus(&phantom).is_ok());
    }

    #[test]
    fn parser_handles_simple_file() {
        let src = "### a\nfoo\n### b\nbar\nbaz\n";
        assert_eq!(parse_section(src, "a"), "foo");
        assert_eq!(parse_section(src, "b"), "bar\nbaz");
    }
}
