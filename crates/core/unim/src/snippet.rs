//! 상용구 (Text Snippet)
//!
//! 등록한 약어 뒤에 트리거 접미 문자열(기본 `..`)을 치면 약어와 접미를 지우고 등록한
//! 내용으로 바꾼다. 이 모듈은 엔진·데몬·TSF·설정 앱·CLI 가 함께 쓰는 부분만 둔다.
//!
//! - 저장: `~/.config/unim/snippets.toml` (UTF-8 TOML, `[[snippet]]` 표에 `abbr`·`text`).
//!   사용자 사전과 같은 폴더. 깨진 파일은 읽기 전용(빈 목록)으로 열고 저장을 거부한다.
//! - 검사 규칙: [`validate_abbr`]·[`validate_text`]·[`validate_trigger`]. 설정 앱과 CLI 가
//!   같은 함수를 쓴다.
//! - 가져오기·내보내기: TSV 한 줄에 `약어\t내용`. 내용의 `\`·탭·줄바꿈은 `\\`·`\t`·`\n`·`\r`
//!   로 이스케이프한다([`export_tsv`]·[`parse_tsv`]).
//! - 매칭: [`find_match`] 는 확정된 글 꼬리에서 `경계 + 약어 + 트리거` 를 찾는 순수 함수다.
//!   엔진 쪽 추적·치환 페이로드는 `input_engine::snippet_track`.
//!
//! 로그에는 약어·내용을 남기지 않는다(글자 수·개수만).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 기본 트리거 접미 문자열.
pub const DEFAULT_TRIGGER: &str = "..";
/// 약어 최소 글자 수.
pub const MIN_ABBR_CHARS: usize = 2;
/// 약어 최대 글자 수. 엔진의 확정 글 꼬리 버퍼 크기가 이 값에 맞춰져 있다.
pub const MAX_ABBR_CHARS: usize = 32;
/// 내용 최대 글자 수.
pub const MAX_TEXT_CHARS: usize = 255;
/// 약어에 쓸 수 있는 기호. 편집기가 짝을 자동으로 넣는 따옴표·괄호, 이스케이프 글자 `\`,
/// 기본 트리거의 `.` 은 뺀다.
pub const ABBR_SYMBOLS: &str = "-_+=/:;,!?@#$%^&*~|";
/// 트리거 최대 글자 수.
pub const MAX_TRIGGER_CHARS: usize = 4;
/// 파일 이름.
pub const FILE_NAME: &str = "snippets.toml";

const FILE_VERSION: u8 = 1;

// =============================================================================
// 검사 규칙
// =============================================================================

/// 검사·편집 오류. 메시지에 약어·내용을 넣지 않는다(호출자가 필요하면 덧붙인다).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetError {
    /// 약어가 [`MIN_ABBR_CHARS`] 보다 짧다.
    AbbrTooShort,
    /// 약어가 [`MAX_ABBR_CHARS`] 보다 길다.
    AbbrTooLong,
    /// 약어에 `.` 이 들어 있다.
    AbbrHasDot,
    /// 약어에 공백·제어 문자가 들어 있다.
    AbbrHasSpace,
    /// 약어에 한글·영문·숫자·[`ABBR_SYMBOLS`] 가 아닌 글자가 들어 있다.
    AbbrBadChar,
    /// 내용이 비었다.
    TextEmpty,
    /// 내용이 [`MAX_TEXT_CHARS`] 보다 길다.
    TextTooLong,
    /// 내용에 줄바꿈이 들어 있다.
    TextHasNewline,
    /// 같은 약어가 이미 있다.
    Duplicate,
    /// 약어가 없다.
    NotFound,
    /// 트리거가 규칙에 맞지 않는다([`validate_trigger`]).
    TriggerInvalid,
}

impl fmt::Display for SnippetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::AbbrTooShort => "약어는 2자 이상이어야 한다",
            Self::AbbrTooLong => "약어는 32자 이하여야 한다",
            Self::AbbrHasDot => "약어에 '.' 을 쓸 수 없다",
            Self::AbbrHasSpace => "약어에 공백·제어 문자를 쓸 수 없다",
            Self::AbbrBadChar => "약어에는 한글·영문·숫자와 기호 - _ + = / : ; , ! ? @ # $ % ^ & * ~ | 만 쓸 수 있다",
            Self::TextEmpty => "내용이 비었다",
            Self::TextTooLong => "내용은 255자 이하여야 한다",
            Self::TextHasNewline => "내용에 줄바꿈을 쓸 수 없다",
            Self::Duplicate => "같은 약어가 이미 있다",
            Self::NotFound => "약어가 없다",
            Self::TriggerInvalid => "트리거는 ASCII 기호 1~4자여야 한다",
        };
        f.write_str(s)
    }
}

impl std::error::Error for SnippetError {}

/// 약어에 쓸 수 있는 글자인가: 한글(음절·호환 자모), 영문, 숫자, [`ABBR_SYMBOLS`].
fn is_abbr_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '가'..='힣' | 'ㄱ'..='ㅣ') || ABBR_SYMBOLS.contains(c)
}

/// 약어 검사. 앞뒤 공백은 호출자가 다듬는다(여기서는 공백 자체를 거부).
///
/// # Errors
///
/// 실패하면 `SnippetError` 를 돌려준다.
pub fn validate_abbr(abbr: &str) -> Result<(), SnippetError> {
    let n = abbr.chars().count();
    if abbr.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SnippetError::AbbrHasSpace);
    }
    if abbr.contains('.') {
        return Err(SnippetError::AbbrHasDot);
    }
    if !abbr.chars().all(is_abbr_char) {
        return Err(SnippetError::AbbrBadChar);
    }
    if n < MIN_ABBR_CHARS {
        return Err(SnippetError::AbbrTooShort);
    }
    if n > MAX_ABBR_CHARS {
        return Err(SnippetError::AbbrTooLong);
    }
    Ok(())
}

/// 줄을 바꾸는 문자인가(유니코드 줄·문단 구분자 포함).
fn is_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// 내용 검사: 1~[`MAX_TEXT_CHARS`]자, 줄바꿈 없음. 탭은 허용한다.
///
/// # Errors
///
/// 실패하면 `SnippetError` 를 돌려준다.
pub fn validate_text(text: &str) -> Result<(), SnippetError> {
    if text.is_empty() {
        return Err(SnippetError::TextEmpty);
    }
    if text.chars().any(is_line_break) {
        return Err(SnippetError::TextHasNewline);
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(SnippetError::TextTooLong);
    }
    Ok(())
}

/// 트리거 검사: 1~[`MAX_TRIGGER_CHARS`]자, ASCII 기호만.
///
/// 글자·숫자를 막는 이유: 한글 자모나 영문자는 조합 중 preedit 에 남아 확정 글로 오지
/// 않고, 낱말 안에서 우연히 맞을 수 있다.
///
/// # Errors
///
/// 실패하면 `SnippetError` 를 돌려준다.
pub fn validate_trigger(trigger: &str) -> Result<(), SnippetError> {
    let n = trigger.chars().count();
    if n == 0 || n > MAX_TRIGGER_CHARS {
        return Err(SnippetError::TriggerInvalid);
    }
    if !trigger.chars().all(|c| c.is_ascii_punctuation()) {
        return Err(SnippetError::TriggerInvalid);
    }
    Ok(())
}

/// 약어 앞에 올 수 있는 경계 문자인가: 공백·줄바꿈·구두점(글자·숫자·`_` 가 아닌 것).
#[must_use]
pub fn is_boundary_char(c: char) -> bool {
    !(c.is_alphanumeric() || c == '_')
}

// =============================================================================
// 저장 형식
// =============================================================================

/// 상용구 한 개.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub abbr: String,
    pub text: String,
    /// 등록 Unix 시각(초). 정렬용. 없으면 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub created_at: u64,
    /// 마지막 수정 Unix 시각(초). 없으면 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub updated_at: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde skip_serializing_if 는 &T 를 넘긴다")]
fn is_zero(v: &u64) -> bool {
    *v == 0
}

fn default_version() -> u8 {
    FILE_VERSION
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SnippetFile {
    #[serde(default = "default_version")]
    version: u8,
    #[serde(default, rename = "snippet")]
    snippets: Vec<Snippet>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn get_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// 정렬 기준(설정 앱·CLI 목록).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Abbr,
    Text,
    Created,
    Updated,
}

/// 상용구 목록 + 파일 입출력 + 핫리로드.
#[derive(Clone, Debug, Default)]
pub struct SnippetStore {
    snippets: Vec<Snippet>,
    last_modified: Option<SystemTime>,
    last_checked: Option<SystemTime>,
    /// 파일이 있으나 읽을 수 없어 빈 목록으로 동작 중 — 저장 거부.
    unreadable: bool,
}

impl SnippetStore {
    /// 기본 경로: `~/.config/unim/snippets.toml`
    #[must_use]
    pub fn default_path() -> Option<PathBuf> {
        crate::paths::config_dir().map(|p| p.join("unim").join(FILE_NAME))
    }

    #[must_use]
    pub fn is_unreadable(&self) -> bool {
        self.unreadable
    }

    /// 깨진 파일을 `<path>.broken-YYYYMMDD-HHMMSS` 로 옮긴다.
    ///
    /// # Errors
    ///
    /// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
    pub fn quarantine(path: &Path) -> std::io::Result<PathBuf> {
        crate::atomic_io::quarantine(path)
    }

    #[must_use]
    pub fn load_from_path(path: &Path) -> Self {
        use crate::atomic_io::{read_toml, FileRead};
        let mut store = match read_toml::<SnippetFile>(path, "snippets", true) {
            FileRead::Missing => Self::default(),
            FileRead::Parsed(f) if f.version <= FILE_VERSION => Self::from_file(f),
            FileRead::Parsed(_) => {
                crate::unim_log!("ENGINE", "snippets 지원하지 않는 버전 — 읽기 전용(빈 목록)으로 동작");
                Self {
                    unreadable: true,
                    ..Self::default()
                }
            }
            FileRead::Unreadable => Self {
                unreadable: true,
                ..Self::default()
            },
        };
        store.last_modified = get_mtime(path);
        store.last_checked = Some(SystemTime::now());
        store
    }

    #[must_use]
    pub fn load_from_default_path() -> Self {
        match Self::default_path() {
            Some(p) => Self::load_from_path(&p),
            None => Self::default(),
        }
    }

    /// 파일 항목은 규칙에 맞지 않거나 약어가 겹쳐도 그대로 보관한다 — 저장할 때 지우면
    /// 손으로 고친 항목이 사라진다. 매칭([`Self::index`])에서만 뺀다. 개수만 로그에 남긴다.
    fn from_file(f: SnippetFile) -> Self {
        let store = Self {
            snippets: f.snippets,
            ..Self::default()
        };
        let n = store.rejected_count();
        if n > 0 {
            crate::unim_log!("ENGINE", "snippets 규칙에 맞지 않거나 겹치는 항목 {n}개는 쓰지 않음");
        }
        store
    }

    /// 매칭에 쓰지 않는 항목(규칙 위반 또는 앞 항목과 약어가 겹침) 여부를 항목 순서대로.
    #[must_use]
    pub fn rejected_flags(&self) -> Vec<bool> {
        let mut seen = std::collections::HashSet::new();
        self.snippets
            .iter()
            .map(|s| {
                !(validate_abbr(&s.abbr).is_ok()
                    && validate_text(&s.text).is_ok()
                    && seen.insert(s.abbr.as_str()))
            })
            .collect()
    }

    /// 매칭에 쓰지 않는 항목 수. 설정 앱·CLI 가 경고에 쓴다.
    #[must_use]
    pub fn rejected_count(&self) -> usize {
        self.rejected_flags().into_iter().filter(|r| *r).count()
    }

    /// 원자적 저장. 읽을 수 없는 파일에서 온 인스턴스이거나 디스크의 현재 파일이 파싱되지
    /// 않으면 거부한다(`atomic_io::is_unreadable_err`).
    ///
    /// # Errors
    ///
    /// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
    pub fn save_to_path(&mut self, path: &Path) -> std::io::Result<()> {
        use crate::atomic_io::{read_toml, FileRead};

        if self.unreadable {
            return Err(crate::atomic_io::unreadable_error(path));
        }
        match read_toml::<SnippetFile>(path, "snippets", false) {
            FileRead::Unreadable => return Err(crate::atomic_io::unreadable_error(path)),
            FileRead::Parsed(f) if f.version > FILE_VERSION => {
                return Err(crate::atomic_io::unreadable_error(path))
            }
            _ => {}
        }
        let file = SnippetFile {
            version: FILE_VERSION,
            snippets: self.snippets.clone(),
        };
        let content = toml::to_string(&file)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::atomic_io::atomic_write(path, content)?;
        self.last_modified = get_mtime(path);
        Ok(())
    }

    /// 기본 경로(설정 폴더의 `snippets.toml`)에 저장한다.
    ///
    /// # Errors
    ///
    /// 기본 경로를 찾지 못하거나 쓰기에 실패하면 `io::Error` 를 돌려준다.
    pub fn save_to_default_path(&mut self) -> std::io::Result<()> {
        let Some(path) = Self::default_path() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "snippets 경로를 찾을 수 없음",
            ));
        };
        self.save_to_path(&path)
    }

    /// 파일이 바뀌었으면 다시 읽는다(2초 간격 제한). 다시 읽었으면 true.
    pub fn reload_if_changed_at(&mut self, path: &Path) -> bool {
        let now = SystemTime::now();
        if let Some(last) = self.last_checked
            && now.duration_since(last).is_ok_and(|d| d.as_secs() < 2) {
                return false;
            }
        self.last_checked = Some(now);
        let current = get_mtime(path);
        if current == self.last_modified {
            return false;
        }
        *self = Self::load_from_path(path);
        true
    }

    pub fn reload_if_changed(&mut self) -> bool {
        match Self::default_path() {
            Some(p) => self.reload_if_changed_at(&p),
            None => false,
        }
    }

    // ---- 조회·편집 -----------------------------------------------------------

    #[must_use]
    pub fn len(&self) -> usize {
        self.snippets.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.snippets.is_empty()
    }

    /// 저장 순서(등록 순) 그대로.
    #[must_use]
    pub fn snippets(&self) -> &[Snippet] {
        &self.snippets
    }

    #[must_use]
    pub fn get(&self, abbr: &str) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.abbr == abbr)
    }

    /// 새로 등록한다. 같은 약어가 있으면 [`SnippetError::Duplicate`].
    ///
    /// # Errors
    ///
    /// 실패하면 `SnippetError` 를 돌려준다.
    pub fn add(&mut self, abbr: &str, text: &str) -> Result<(), SnippetError> {
        validate_abbr(abbr)?;
        validate_text(text)?;
        if self.get(abbr).is_some() {
            return Err(SnippetError::Duplicate);
        }
        let now = now_unix();
        self.snippets.push(Snippet {
            abbr: abbr.to_string(),
            text: text.to_string(),
            created_at: now,
            updated_at: now,
        });
        Ok(())
    }

    /// 지운 항목들을 규칙 검사 없이 그대로(시각 포함) 되넣는다. 삭제 되돌리기 전용 — 지금 규칙에
    /// 맞지 않는 옛 항목도 잃지 않게 한다.
    ///
    /// # Errors
    ///
    /// 같은 약어가 있으면 [`SnippetError::Duplicate`].
    pub fn restore(&mut self, entries: &[Snippet]) -> Result<(), SnippetError> {
        if entries.iter().any(|e| self.get(&e.abbr).is_some()) {
            return Err(SnippetError::Duplicate);
        }
        self.snippets.extend_from_slice(entries);
        Ok(())
    }

    /// 약어 `abbr` 항목을 고친다. `new_abbr`·`new_text` 중 `None` 은 그대로 둔다.
    /// 약어를 바꿀 때 다른 항목과 겹치면 [`SnippetError::Duplicate`].
    ///
    /// # Errors
    ///
    /// 실패하면 `SnippetError` 를 돌려준다.
    pub fn edit(
        &mut self,
        abbr: &str,
        new_abbr: Option<&str>,
        new_text: Option<&str>,
    ) -> Result<(), SnippetError> {
        if let Some(a) = new_abbr {
            validate_abbr(a)?;
            if a != abbr && self.get(a).is_some() {
                return Err(SnippetError::Duplicate);
            }
        }
        if let Some(t) = new_text {
            validate_text(t)?;
        }
        let s = self
            .snippets
            .iter_mut()
            .find(|s| s.abbr == abbr)
            .ok_or(SnippetError::NotFound)?;
        if let Some(a) = new_abbr {
            s.abbr = a.to_string();
        }
        if let Some(t) = new_text {
            s.text = t.to_string();
        }
        s.updated_at = now_unix();
        Ok(())
    }

    /// 같은 약어 항목을 모두 지운다(손으로 고친 파일의 겹침 정리 포함).
    ///
    /// # Errors
    ///
    /// 실패하면 `SnippetError` 를 돌려준다.
    pub fn remove(&mut self, abbr: &str) -> Result<(), SnippetError> {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.abbr != abbr);
        if self.snippets.len() == before {
            return Err(SnippetError::NotFound);
        }
        Ok(())
    }

    /// 약어·내용에 `query` 가 들어 있는 항목(대소문자 무시). 빈 질의는 전부.
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<&Snippet> {
        let q = query.to_lowercase();
        self.snippets
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.abbr.to_lowercase().contains(&q)
                    || s.text.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// 정렬된 사본. 같은 값은 약어 순으로 묶는다.
    #[must_use]
    pub fn sorted(&self, key: SortKey, descending: bool) -> Vec<&Snippet> {
        let mut v: Vec<&Snippet> = self.snippets.iter().collect();
        v.sort_by(|a, b| {
            let ord = match key {
                SortKey::Abbr => a.abbr.cmp(&b.abbr),
                SortKey::Text => a.text.cmp(&b.text).then_with(|| a.abbr.cmp(&b.abbr)),
                SortKey::Created => a.created_at.cmp(&b.created_at).then_with(|| a.abbr.cmp(&b.abbr)),
                SortKey::Updated => a.updated_at.cmp(&b.updated_at).then_with(|| a.abbr.cmp(&b.abbr)),
            };
            if descending {
                ord.reverse()
            } else {
                ord
            }
        });
        v
    }

    /// TSV 등으로 읽은 항목을 넣는다. 항목마다 검사하고, 같은 약어가 있으면
    /// `overwrite` 일 때만 내용을 바꾼다.
    pub fn import(&mut self, entries: &[(String, String)], overwrite: bool) -> ImportReport {
        let mut rep = ImportReport::default();
        for (abbr, text) in entries {
            if validate_abbr(abbr).is_err() || validate_text(text).is_err() {
                rep.invalid += 1;
                continue;
            }
            match self.get(abbr) {
                Some(existing) if existing.text == *text => rep.unchanged += 1,
                Some(_) if overwrite => {
                    // 검사를 마쳤으므로 실패하지 않는다.
                    let _ = self.edit(abbr, None, Some(text));
                    rep.updated += 1;
                }
                Some(_) => rep.skipped += 1,
                None => {
                    let _ = self.add(abbr, text);
                    rep.added += 1;
                }
            }
        }
        rep
    }

    /// 매칭용 색인. 규칙 위반·겹치는 항목은 뺀다.
    #[must_use]
    pub fn index(&self) -> SnippetIndex {
        let usable: Vec<Snippet> = self
            .snippets
            .iter()
            .zip(self.rejected_flags())
            .filter(|(_, rejected)| !rejected)
            .map(|(s, _)| s.clone())
            .collect();
        SnippetIndex::from_snippets(&usable)
    }
}

/// [`SnippetStore::import`] 결과 개수.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub updated: usize,
    /// 같은 약어가 있어 건너뜀(덮어쓰기 꺼짐).
    pub skipped: usize,
    /// 같은 약어·같은 내용.
    pub unchanged: usize,
    /// 규칙에 맞지 않아 버림.
    pub invalid: usize,
}

// =============================================================================
// TSV
// =============================================================================

fn tsv_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
}

fn tsv_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            // 끝에 홀로 남은 역슬래시도 그대로 둔다.
            Some('\\') | None => out.push('\\'),
            // 모르는 이스케이프는 글자 그대로 둔다.
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

/// TSV 로 내보낸다. 한 줄에 `약어\t내용`, 끝에 줄바꿈.
pub fn export_tsv<'a>(snippets: impl IntoIterator<Item = &'a Snippet>) -> String {
    let mut out = String::new();
    for s in snippets {
        tsv_escape(&s.abbr, &mut out);
        out.push('\t');
        tsv_escape(&s.text, &mut out);
        out.push('\n');
    }
    out
}

/// TSV 한 줄의 오류.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TsvLineError {
    /// 1부터 센 줄 번호.
    pub line: usize,
    pub error: TsvError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TsvError {
    /// 탭이 없다.
    MissingTab,
    /// 검사 규칙 위반.
    Invalid(SnippetError),
}

/// TSV 를 읽는다. 빈 줄과 `#` 으로 시작하는 줄은 건너뛴다. 첫 탭 앞이 약어, 뒤가 내용이다
/// (내용 안 탭은 `\t` 로 적혀 있어야 하지만, 이스케이프하지 않은 탭도 내용에 넣는다).
/// 줄 끝 `\r` 은 지운다(Windows 메모장).
#[must_use]
pub fn parse_tsv(input: &str) -> (Vec<(String, String)>, Vec<TsvLineError>) {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut ok = Vec::new();
    let mut errs = Vec::new();
    for (i, raw) in input.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((a, t)) = line.split_once('\t') else {
            errs.push(TsvLineError {
                line: i + 1,
                error: TsvError::MissingTab,
            });
            continue;
        };
        let abbr = tsv_unescape(a.trim());
        let text = tsv_unescape(t);
        if let Err(e) = validate_abbr(&abbr).and_then(|()| validate_text(&text)) {
            errs.push(TsvLineError {
                line: i + 1,
                error: TsvError::Invalid(e),
            });
            continue;
        }
        ok.push((abbr, text));
    }
    (ok, errs)
}

// =============================================================================
// 매칭
// =============================================================================

/// 엔진이 쓰는 읽기 전용 색인.
#[derive(Clone, Debug, Default)]
pub struct SnippetIndex {
    map: HashMap<String, String>,
    max_abbr_chars: usize,
}

impl SnippetIndex {
    #[must_use]
    pub fn from_snippets(snippets: &[Snippet]) -> Self {
        let mut map = HashMap::with_capacity(snippets.len());
        let mut max = 0;
        for s in snippets {
            max = max.max(s.abbr.chars().count());
            map.entry(s.abbr.clone()).or_insert_with(|| s.text.clone());
        }
        Self {
            map,
            max_abbr_chars: max,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn get(&self, abbr: &str) -> Option<&str> {
        self.map.get(abbr).map(String::as_str)
    }

    #[must_use]
    pub fn max_abbr_chars(&self) -> usize {
        self.max_abbr_chars
    }

    /// `prefix` 로 시작하는 약어가 있는가(자동 오타 교정 억제 판정).
    #[must_use]
    pub fn has_prefix(&self, prefix: &str) -> bool {
        !prefix.is_empty() && self.map.keys().any(|k| k.starts_with(prefix))
    }
}

/// [`find_match`] 결과.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetMatch {
    /// 꼬리 안에서 약어가 시작하는 글자 위치.
    pub start_char: usize,
    /// 찾은 약어.
    pub abbr: String,
    /// 바꿀 내용.
    pub text: String,
    /// 지울 글자 수 = 약어 + 트리거.
    pub matched_chars: usize,
}

/// 확정된 글 꼬리 `tail` 이 `경계 + 약어 + trigger` 로 끝나면 그 약어를 찾는다.
///
/// - 약어 앞 글자가 [`is_boundary_char`] 이거나, 약어가 꼬리 맨 앞에서 시작하고
///   `start_is_boundary` 가 true 여야 한다.
/// - 경계 조건을 만족하는 후보가 여럿이면(예: `e-mail` 과 `mail`) 가장 긴 약어를 고른다.
#[must_use]
pub fn find_match(
    tail: &str,
    trigger: &str,
    index: &SnippetIndex,
    start_is_boundary: bool,
) -> Option<SnippetMatch> {
    if index.is_empty() || trigger.is_empty() {
        return None;
    }
    let body = tail.strip_suffix(trigger)?;
    let chars: Vec<char> = body.chars().collect();
    let n = chars.len();
    let longest = index.max_abbr_chars().min(n);
    let trig_chars = trigger.chars().count();
    for len in (MIN_ABBR_CHARS..=longest).rev() {
        let start = n - len;
        let boundary_ok = if start == 0 {
            start_is_boundary
        } else {
            is_boundary_char(chars[start - 1])
        };
        if !boundary_ok {
            continue;
        }
        let cand: String = chars[start..].iter().collect();
        if let Some(text) = index.get(&cand) {
            return Some(SnippetMatch {
                start_char: start,
                abbr: cand,
                text: text.to_string(),
                matched_chars: len + trig_chars,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests;
