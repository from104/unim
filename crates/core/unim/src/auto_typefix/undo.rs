//! 교정 되돌리기. 데몬과 TSF 가 같은 규칙을 쓴다.
//!
//! - Ctrl+Z: 화면이 교정 직후 그대로일 때 친 글로 되돌린다.
//! - Backspace: 교정이 일어난 자리까지 지워 온 뒤 한 번 더 누르면 친 글로 되돌린다. `jfshe` 가 `안녀` 로 바뀐 뒤 이어
//!   친 `ㅇ`(`안녕`)을 지우면 `안녀`, 한 번 더 지우면 `jfshe` 다.
//!
//! 확정된 음절은 앱이 통째로 지우므로 글쇠 수와 Backspace 수가 다르다. 그래서 글쇠를 세지 않고 교정이 시작된 자리부터의
//! 글을 들고 있다가, 다음 Backspace 가 교정된 글까지 지우게 되면 지우는 대신 되돌린다.

use std::fmt;
use std::time::{Duration, Instant};

use crate::config::{EnglishLayout, InputCategory, KoreanLayout};
use crate::keycode::{KeyCode, ModifierState};
use crate::typefix_blacklist::Direction;

/// 교정 뒤 이만큼까지의 Backspace 로 되돌릴 수 있다. 말뭉치에서 고친 낱말에 이어 두 낱말을 더 친 뒤 돌아오는 데
/// 드는 수의 94% 를 덮는다(한 낱말이면 전부). 더 멀리서 지워 오는 것은 글을 다시 쓰는 때가 많다.
pub const BACKSPACE_UNDO_LIMIT: usize = 15;
/// 이보다 오래 쉬었으면 그사이 커서가 옮겨졌을 수 있다.
const IDLE_LIMIT: Duration = Duration::from_secs(10);
/// 이보다 빨리 이어진 Backspace 는 누르고 있는 것이다. 죽 지우는 중에는 되돌리지 않는다.
const HELD_WITHIN: Duration = Duration::from_millis(80);
/// 이보다 긴 낱말은 여기까지만 적는다.
const MAX_LEARNED: usize = 40;

/// 되돌린 낱말을 「자동 교정 안 되는 단어」로 배울 때 쓰는 값.
#[derive(Clone)]
pub struct UndoneWord {
    pub ascii: String,
    pub direction: Direction,
    pub korean_layout: KoreanLayout,
    pub english_layout: EnglishLayout,
}

/// 되돌린 뒤 이어 치는 낱말. 끝날 때까지 보고 낱말 전체로 배운다.
///
/// 교정이 난 앞부분(`dks`)만 적으면 되돌린 낱말뿐 아니라 그렇게 시작하는 낱말(`안녕`·`안에`)도 함께 막힌다.
pub struct LearningWord {
    undone: UndoneWord,
    ascii: String,
    last_key: Instant,
    /// 누르고 있던 Backspace 가 우연히 되돌렸다. 사용자가 되돌린 것이 아니다.
    by_accident: bool,
}

impl LearningWord {
    #[must_use]
    pub fn new(undone: UndoneWord) -> Self {
        Self { ascii: undone.ascii.clone(), undone, last_key: Instant::now(), by_accident: false }
    }

    /// 글쇠를 받았다. `false` 면 낱말이 끝났다.
    #[must_use]
    pub fn note_key(&mut self, key: KeyCode, modifier: ModifierState) -> bool {
        if key.is_modifier() {
            return true;
        }
        if modifier.control || modifier.alt || modifier.super_key || self.is_stale(IDLE_LIMIT) {
            return false;
        }
        let quick = self.last_key.elapsed() < HELD_WITHIN;
        self.last_key = Instant::now();
        if key == KeyCode::Backspace {
            // 반복 여부를 모르는 프런트(GTK·XIM)는 누르고 있을 때 처음 온 반복을 새로 누른 것으로 본다.
            self.by_accident |= quick && self.ascii == self.undone.ascii;
            if self.by_accident {
                return false;
            }
            // 한글로 되돌린 글은 음절째 지워져 글쇠 수를 모른다.
            return self.undone.direction == Direction::Forward && self.ascii.pop().is_some();
        }
        if !key.is_character_key() || key == KeyCode::Space || self.ascii.len() > MAX_LEARNED {
            return false;
        }
        let typed = key.to_char_for_layout(&self.undone.english_layout, modifier.shift);
        self.ascii.extend(typed);
        typed.is_some()
    }

    /// 마지막 글쇠 뒤로 `limit` 보다 오래 지났는가.
    #[must_use]
    pub fn is_stale(&self, limit: Duration) -> bool {
        self.last_key.elapsed() > limit
    }

    /// 배울 낱말.
    #[must_use]
    pub fn finish(self) -> Option<UndoneWord> {
        if self.by_accident {
            None
        } else if self.ascii.len() > self.undone.ascii.len() {
            Some(UndoneWord { ascii: self.ascii, ..self.undone })
        } else {
            Some(self.undone)
        }
    }
}

/// Backspace 를 어떻게 할까.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackspaceStep {
    /// 지우는 대신 되돌린다.
    Undo,
    /// 평소대로 지운다.
    Erase,
    /// 평소대로 지우고, 이 교정은 더 되돌리지 않는다.
    Stop,
}

/// 마지막 교정과 그 뒤에 친 글.
pub struct FixUndo {
    /// 교정 전 글과 교정 직후의 글(조합 중이던 글 포함). 낱말 끝의 빈칸은 뺀다.
    typed: String,
    fixed: String,
    /// 낱말 끝의 빈칸에서 고쳤는가
    ended: bool,
    /// 교정이 시작된 자리부터 문서에 확정된 글
    on_page: String,
    backspaces: usize,
    last_key: Instant,
    last_backspace: Option<Instant>,
    pub word: UndoneWord,
    pub mode_before: InputCategory,
}

/// 친 글은 길이만 보인다.
impl fmt::Debug for FixUndo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixUndo")
            .field("typed_chars", &self.typed.chars().count())
            .field("on_page_chars", &self.on_page.chars().count())
            .field("backspaces", &self.backspaces)
            .finish_non_exhaustive()
    }
}

impl FixUndo {
    /// `typed` 는 교정 전 글, `committed` 와 `live` 는 교정이 확정한 글과 조합으로 남긴 글이다. `ended` 면 `committed`
    /// 끝에 빈칸이 있다.
    #[must_use]
    pub fn new(
        typed: String,
        committed: &str,
        live: &str,
        ended: bool,
        word: UndoneWord,
        mode_before: InputCategory,
    ) -> Self {
        let fixed = format!("{committed}{live}");
        Self {
            typed,
            fixed: if ended { fixed.trim_end_matches(' ').to_string() } else { fixed },
            ended,
            on_page: committed.to_string(),
            backspaces: 0,
            last_key: Instant::now(),
            last_backspace: None,
            word,
            mode_before,
        }
    }

    /// 되돌릴 때 문서에서 지울 글.
    #[must_use]
    pub fn on_page(&self) -> &str {
        &self.on_page
    }

    /// 되돌려 넣을 글. Ctrl+Z 는 낱말 끝의 빈칸까지 되살리고, Backspace 는 이미 지운 뒤다.
    #[must_use]
    pub fn restored(&self, by_backspace: bool) -> String {
        let tail = if self.ended && !by_backspace { " " } else { "" };
        format!("{}{tail}", self.typed)
    }

    /// 화면이 교정 직후 그대로인가. `live` 는 지금 조합 중인 글이다.
    #[must_use]
    pub fn is_untouched(&self, live: &str) -> bool {
        let tail = if self.ended { " " } else { "" };
        !self.is_idle() && format!("{}{live}", self.on_page) == format!("{}{tail}", self.fixed)
    }

    /// 마지막 글쇠 뒤로 너무 오래 쉬었는가.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.last_key.elapsed() > IDLE_LIMIT
    }

    /// 마지막 글쇠 뒤로 지난 시간.
    #[must_use]
    pub fn since_last_key(&self) -> Duration {
        self.last_key.elapsed()
    }

    /// 글자 키를 받았고 그 키가 `commit` 을 확정했다. `false` 면 더는 되돌릴 수 없다.
    #[must_use]
    pub fn note_key(&mut self, commit: &str) -> bool {
        if self.is_idle() {
            return false;
        }
        self.last_key = Instant::now();
        self.note_text(commit)
    }

    /// 글쇠 없이 `commit` 이 확정됐다(모아치기 마감 등). `false` 면 더는 되돌릴 수 없다.
    #[must_use]
    pub fn note_text(&mut self, commit: &str) -> bool {
        self.on_page.push_str(commit);
        // 허용한 Backspace 로 닿을 수 없는 자리면 친 글을 들고 있을 까닭이 없다.
        self.on_page.chars().count() < self.fixed.chars().count() + BACKSPACE_UNDO_LIMIT
    }

    /// 지금 Backspace 를 누르면 되돌릴 차례인가. `live` 는 조합 중인 글이다.
    #[must_use]
    pub fn is_due(&self, live: &str) -> bool {
        !self.is_idle()
            && self.backspaces < BACKSPACE_UNDO_LIMIT
            && if live.is_empty() {
                self.on_page.chars().count() <= self.fixed.chars().count()
            } else {
                self.fixed.strip_prefix(self.on_page.as_str()) == Some(live)
            }
    }

    /// 지금 Backspace 를 누르면 되돌려지는가. 글쇠를 받을지 미리 정할 때 쓴다.
    #[must_use]
    pub fn backspace_undoes(&self, live: &str) -> bool {
        self.is_due(live) && !self.is_held()
    }

    fn is_held(&self) -> bool {
        self.last_backspace.is_some_and(|at| at.elapsed() < HELD_WITHIN)
    }

    /// Backspace 를 눌렀다. 엔진이나 앱이 처리하기 전에 부른다. `repeated` 는 프런트가 알려 준 자동 반복 여부다.
    #[must_use]
    pub fn press_backspace(&mut self, live: &str, repeated: bool) -> BackspaceStep {
        let held = repeated || self.is_held();
        if self.is_due(live) {
            return if held { BackspaceStep::Stop } else { BackspaceStep::Undo };
        }
        if self.is_idle() || self.backspaces >= BACKSPACE_UNDO_LIMIT {
            return BackspaceStep::Stop;
        }
        let now = Instant::now();
        self.backspaces += 1;
        self.last_backspace = Some(now);
        self.last_key = now;
        if live.is_empty() {
            self.on_page.pop();
        }
        BackspaceStep::Erase
    }

    /// 커서 앞 글 `before` 가 이 교정 뒤의 글로 끝나는가. 조합 글을 주변 글에 넣어 알리는 앱(LibreOffice 등)도 있다.
    #[must_use]
    pub fn matches(&self, before: &str, live: &str) -> bool {
        before.ends_with(&self.on_page)
            || before.strip_suffix(live).is_some_and(|b| b.ends_with(&self.on_page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use BackspaceStep::{Erase, Stop, Undo};

    fn fix(typed: &str, committed: &str, live: &str) -> FixUndo {
        let word = UndoneWord {
            ascii: typed.to_string(),
            direction: Direction::Forward,
            korean_layout: "ko_2bulstd".into(),
            english_layout: "en_qwerty".into(),
        };
        FixUndo::new(typed.into(), committed, live, committed.ends_with(' '), word, InputCategory::English)
    }

    /// 누르고 있는 것으로 보이지 않게 시간을 둔다.
    fn press(undo: &mut FixUndo, live: &str) -> BackspaceStep {
        undo.last_backspace = None;
        undo.press_backspace(live, false)
    }

    #[test]
    fn goes_back_to_where_the_fix_happened() {
        // jfshe = 안녀, 이어서 ㅇ
        let mut undo = fix("jfshe", "안", "녀");
        assert!(undo.note_key(""));
        assert_eq!(press(&mut undo, "녕"), Erase);
        assert_eq!(press(&mut undo, "녀"), Undo);
        assert_eq!((undo.on_page(), undo.restored(true).as_str()), ("안", "jfshe"));

        // 안녕하세 + 요: 확정된 음절은 통째로 지워진다
        let mut undo = fix("jfshe", "안", "녀");
        assert!(undo.note_key("") && undo.note_key("녕") && undo.note_key("하") && undo.note_key("세"));
        for live in ["요", "ㅇ", "", ""] {
            assert_eq!(press(&mut undo, live), Erase, "{live:?}");
        }
        // 다음에 지울 `녕` 은 교정된 `녀` 에서 나온 글자다
        assert_eq!(press(&mut undo, ""), Undo);
        assert_eq!(undo.on_page(), "안녕");
    }

    #[test]
    fn a_fix_at_the_word_end_loses_its_space_first() {
        let mut undo = fix("ㅗ디ㅣㅐ", "hello ", "");
        assert!(undo.is_untouched(""));
        assert_eq!(undo.restored(false), "ㅗ디ㅣㅐ ");
        assert_eq!(press(&mut undo, ""), Erase);
        assert!(!undo.is_untouched(""));
        assert_eq!(press(&mut undo, ""), Undo);
        assert_eq!((undo.on_page(), undo.restored(true).as_str()), ("hello", "ㅗ디ㅣㅐ"));
    }

    #[test]
    fn a_held_backspace_just_erases() {
        let mut undo = fix("ㅗ디", "hel", "");
        assert!(undo.note_key("l") && undo.note_key("o"));
        assert_eq!(undo.press_backspace("", false), Erase);
        assert_eq!(undo.press_backspace("", false), Erase);
        assert_eq!(undo.press_backspace("", false), Stop);
        assert_eq!(fix("ㅗ디", "hel", "").press_backspace("", true), Stop);
    }

    #[test]
    fn stops_at_the_limit() {
        let mut undo = fix("ㅗ디", "hel", "");
        for _ in 1..BACKSPACE_UNDO_LIMIT {
            assert!(undo.note_key("a"));
        }
        assert!(!undo.note_key("a"), "닿을 수 없는 자리");

        // 지웠다 치기를 되풀이해도 모두 합쳐 센다
        let mut undo = fix("ㅗ디", "hel", "");
        for _ in 0..BACKSPACE_UNDO_LIMIT {
            assert!(undo.note_key("a"));
            assert_eq!(press(&mut undo, ""), Erase);
        }
        assert_eq!(press(&mut undo, ""), Stop);
    }

    /// 낱말 전체로 배운다. 고쳐 치면 고친 대로, 다 지우면 되돌린 자리까지만.
    #[test]
    fn a_word_is_learned_whole() {
        use KeyCode::{Backspace, D, K, S, Space, U};
        let undone = UndoneWord {
            ascii: "dks".into(),
            direction: Direction::Forward,
            korean_layout: "ko_2bul".into(),
            english_layout: "qwerty".into(),
        };
        for (keys, learned) in [
            (&[S, U, D, Space][..], "dkssud"),
            (&[S, U, Backspace, K, Space], "dkssk"),
            (&[Backspace, Backspace, Space], "dks"),
            (&[Space], "dks"),
        ] {
            let mut word = LearningWord::new(undone.clone());
            let (last, head) = keys.split_last().unwrap();
            std::thread::sleep(HELD_WITHIN);
            for key in head {
                assert!(word.note_key(*key, ModifierState::default()));
            }
            assert!(!word.note_key(*last, ModifierState::default()));
            assert_eq!(word.finish().expect("배울 낱말").ascii, learned);
        }
    }

    /// 되돌린 바로 뒤에 이어진 반복 Backspace 는 누르고 있던 것이라, 그 낱말을 배우지 않는다.
    #[test]
    fn held_backspace_teaches_nothing() {
        for direction in [Direction::Forward, Direction::Reverse] {
            let mut word = LearningWord::new(UndoneWord {
                ascii: "hello".into(),
                direction,
                korean_layout: KoreanLayout::default(),
                english_layout: EnglishLayout::default(),
            });
            assert!(!word.note_key(KeyCode::Backspace, ModifierState::default()));
            assert!(word.finish().is_none());
        }
    }
}
