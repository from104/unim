//! 키패드 자판 — 숫자패드 조합을 입력 컨텍스트에 잇는다.
//!
//! 조합 중인 글을 `word_buffer`·`preedit` 에 비춰 두므로 확정·한자 변환·표시 경로는 본 자판과 같다.

use std::sync::Arc;

use super::HangulInputContext;
use crate::hangul::keypad::{KeypadComposer, PadPress};
use crate::keystroke::profile::keypad_english::LatinTap;
use crate::keystroke::profile::{KeypadProfile, PadPos};

impl HangulInputContext {
    /// 키패드 자판을 켜거나(`Some`) 끈다. 조합 중이면 먼저 확정하고 불러야 한다.
    pub fn set_keypad(&mut self, profile: Option<Arc<KeypadProfile>>, hold: bool) {
        self.pad = profile.map(|p| {
            let mut pad = KeypadComposer::new(p);
            pad.set_hold(hold);
            pad.set_keep_all(self.accumulate_word);
            pad
        });
    }

    /// 켜져 있는 키패드 자판.
    #[must_use]
    pub fn keypad(&self) -> Option<&Arc<KeypadProfile>> {
        self.pad.as_ref().map(KeypadComposer::profile)
    }

    /// 앞 음절을 붙들어 둘 수 있는 앱인지 알린다.
    pub fn set_keypad_hold(&mut self, on: bool) {
        if let Some(pad) = self.pad.as_mut() {
            pad.set_hold(on);
        }
    }

    /// 키패드 글쇠로 조합 중인가(한글 음절 또는 영문 글자).
    #[must_use]
    pub fn pad_composing(&self) -> bool {
        self.latin.is_some() || self.pad.as_ref().is_some_and(KeypadComposer::is_composing)
    }

    /// 키패드 글쇠를 누른다. 본 자판으로 조합 중이던 글은 먼저 확정한다.
    /// `new_run` 이면 앞 누름에 이어진 거듭 누르기로 보지 않는다.
    pub fn pad_press(&mut self, pos: PadPos, new_run: bool) -> PadPress {
        if self.pad.is_none() {
            return PadPress::Ignored;
        }
        if self.is_composing() && !self.pad_composing() {
            self.commit();
        }
        let Some(pad) = self.pad.as_mut() else { return PadPress::Ignored };
        if new_run {
            pad.end_run();
        }
        let r = pad.press(pos);
        self.pad_sync();
        r
    }

    /// 영문 숫자패드 글쇠를 누른다. 같은 글쇠를 이어 누르면 다음 글자로 바뀌고, 다른 글쇠면 앞 글자를
    /// 확정하고 새 글자를 시작한다. `upper` 는 새 글자를 대문자로 시작할지(Caps Lock)다.
    pub fn latin_press(&mut self, pos: PadPos, digit: char, upper: bool, new_run: bool) {
        match self.latin.as_mut() {
            Some(tap) if tap.pos == pos && !new_run => tap.advance(),
            _ => {
                if self.is_composing() {
                    self.commit();
                }
                self.latin = Some(LatinTap::new(pos, digit, upper));
            }
        }
        self.latin_sync();
    }

    /// 치는 중인 영문 글자의 대소문자를 바꾼다. 바꿀 글자가 없으면 `false`.
    pub fn latin_swap_case(&mut self) -> bool {
        let done = self.latin.as_mut().is_some_and(LatinTap::swap_case);
        self.latin_sync();
        done
    }

    /// 치는 중인 영문 숫자패드 글자가 빈칸인가.
    #[must_use]
    pub fn latin_is_space(&self) -> bool {
        self.latin.as_ref().is_some_and(|tap| tap.ch() == ' ')
    }

    /// 치는 중인 영문 글자를 확정하지 않고 버린다.
    pub fn latin_drop(&mut self) {
        if self.latin.take().is_some() {
            self.preedit.clear();
        }
    }

    fn latin_sync(&mut self) {
        if let Some(tap) = &self.latin {
            self.preedit = tap.ch().to_string();
        }
    }

    fn pad_sync(&mut self) {
        let Some(pad) = self.pad.as_mut() else { return };
        let done = pad.take_committed();
        let (before, last) = pad.parts();
        self.word_buffer = before;
        self.preedit = last;
        if !done.is_empty() {
            self.committed.push_str(&done);
            self.pull_note_text();
        }
    }

    pub(super) fn pad_backspace(&mut self) -> bool {
        // 영문은 거듭 누르기를 한 번씩 되돌리지 않고 글자를 지운다(휴대폰과 같다).
        if self.latin.is_some() {
            self.latin_drop();
            return true;
        }
        let done = self.pad_composing() && self.pad.as_mut().is_some_and(KeypadComposer::backspace);
        if done {
            self.pad_sync();
        }
        done
    }

    /// 조합 중인 키패드 글을 모두 확정한다.
    pub(super) fn pad_commit(&mut self) -> Option<char> {
        let mut text = std::mem::take(&mut self.word_buffer);
        text.push_str(&std::mem::take(&mut self.preedit));
        self.pad_clear();
        self.committed.push_str(&text);
        self.pull_note_text();
        text.chars().last()
    }

    pub(super) fn pad_clear(&mut self) {
        self.latin = None;
        if let Some(pad) = self.pad.as_mut() {
            pad.clear();
        }
    }
}
