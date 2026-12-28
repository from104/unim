//! 키패드 자판 — 숫자패드 조합을 입력 컨텍스트에 잇는다.
//!
//! 조합 중인 글을 `word_buffer`·`preedit` 에 비춰 두므로 확정·한자 변환·표시 경로는 본 자판과 같다.

use std::sync::Arc;

use super::HangulInputContext;
use crate::hangul::keypad::{KeypadComposer, PadPress};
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

    /// 키패드 글쇠로 조합 중인가.
    #[must_use]
    pub fn pad_composing(&self) -> bool {
        self.pad.as_ref().is_some_and(KeypadComposer::is_composing)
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
        if let Some(pad) = self.pad.as_mut() {
            pad.clear();
        }
    }
}
