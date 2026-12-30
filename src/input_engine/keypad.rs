//! 키패드 자판 — 숫자패드 글쇠를 천지인·나랏글 같은 키패드 자판으로 풀이한다.
//!
//! 조합 규칙은 [`crate::hangul::keypad`] 에, 자판 명세는 `docs/dev/architecture/LAYOUT_PROFILE_V6.md`
//! 에 있다. 여기서는 숫자패드 글쇠의 구실만 정한다.
//!
//! | 글쇠 | 한글 모드 | 영문 모드(`english.keypad`) | 팝업이 열렸을 때 |
//! | --- | --- | --- | --- |
//! | 숫자·`*`·`.` | 자판 글쇠 12개 | 휴대폰 영문 배열, `0` 공백, `*` 대소문자 | 후보 번호, `0` 다음 쪽, `*` 한자키, `.` 마침표 |
//! | `+` | 조합 중이면 확정, 아니면 공백 | 같음 | 공백 |
//! | `-` | 지우기 | 지우기 | 지우기 |
//! | `/` | 한/영 전환 | 한/영 전환 | 닫기 |
//! | Enter | Enter | Enter | Enter |
//!
//! 한글과 영문은 따로 켠다. 하나만 켜도 `/` 는 두 모드 모두에서 한/영 전환이다 — 넘어간 모드에서 숫자패드로
//! 돌아올 수 있어야 한다.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::engine::InputEngine;
use super::types::InputResult;
use crate::config::{Config, InputCategory, KeypadArrangement};
use crate::hangul::keypad::PadPress;
use crate::keycode::{KeyCode, ModifierState};
use crate::keystroke::profile::keypad::{PadAction, PadKey};
use crate::keystroke::profile::keypad_english;
use crate::keystroke::profile::{KeypadProfile, PadPos, ProfileRegistry};
use crate::unim_log;

/// 키패드 자판의 엔진 쪽 상태.
#[derive(Debug, Clone)]
pub(super) struct KeypadState {
    arrangement: KeypadArrangement,
    /// 영문 모드에서 숫자패드로 영문을 치는가.
    english: bool,
    /// 이만큼 쉬었다 누르면 새 글자로 본다. 0 = 끔.
    repeat_timeout: Duration,
    /// 앞 음절을 붙들어 둘 수 있는 앱인가(호스트가 정한다).
    hold: bool,
    last_press: Option<Instant>,
    /// 호스트가 앱에 Backspace 를 한 번 보내야 한다.
    pending_backspace: bool,
}

impl Default for KeypadState {
    fn default() -> Self {
        Self {
            arrangement: KeypadArrangement::default(),
            english: false,
            repeat_timeout: Duration::ZERO,
            hold: true,
            last_press: None,
            pending_backspace: false,
        }
    }
}

/// 숫자패드 글쇠가 이번 상태에서 하는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeypadOp {
    /// 본 자판의 이 글쇠와 같다.
    Key(KeyCode),
    /// 자판 글쇠.
    Pos(PadPos),
    /// 영문 배열 글쇠와 거기 적힌 숫자.
    Latin(PadPos, char),
    /// 조합 중인 글을 확정한다.
    Commit,
    /// 한/영 전환.
    Toggle,
}

/// 설정이 가리키는 키패드 자판을 읽는다. 끔이거나 읽지 못하면 `None`.
pub(super) fn load_keypad(registry: &ProfileRegistry, name: &str) -> Option<Arc<KeypadProfile>> {
    if name.is_empty() {
        return None;
    }
    let found = registry.find_keypad(name);
    if found.is_none() {
        eprintln!("[UNIM] 키패드 자판 '{name}'을(를) 찾지 못함 → 끔");
    }
    found.map(Arc::new)
}

impl InputEngine {
    /// 설정의 배치·자동 확정 값을 캐시한다. 자판 자체는 한글 컨텍스트가 갖는다.
    pub(super) fn apply_keypad_config(&mut self, config: &Config) {
        let k = &config.engine.korean;
        self.keypad.arrangement = k.keypad_arrangement;
        self.keypad.english = config.engine.english_keypad();
        self.keypad.repeat_timeout = Duration::from_millis(k.keypad_repeat_timeout_ms.into());
        self.keypad.last_press = None;
        self.korean_context.set_keypad_hold(self.keypad.hold);
    }

    /// 앞 음절까지 한 번에 조합해 보여 줄 수 있는 앱인지 알린다(기본 참).
    ///
    /// 거짓이면 받침이 될 수 있는 자음을 받침으로 먼저 보고, 다음 글쇠로 돌아오지 않는다.
    pub fn set_keypad_hold(&mut self, on: bool) {
        self.keypad.hold = on;
        self.korean_context.set_keypad_hold(on);
    }

    pub(super) fn keypad_hold(&self) -> bool {
        self.keypad.hold
    }

    /// 켜져 있는 키패드 자판.
    #[must_use]
    pub fn keypad_layout(&self) -> Option<&Arc<KeypadProfile>> {
        self.korean_context.keypad()
    }

    /// 이 글쇠를 키패드 자판이 가져가는가. 프런트의 소비 판정과 자동 오타 교정 제외에 쓴다.
    ///
    /// `NumLock` 이 켜져 있고 다른 수정자가 없는 숫자패드 글쇠만 가져간다. 지금 모드의 숫자패드
    /// 입력이 꺼져 있으면 다른 모드로 가는 `/` 만, 비밀번호 칸에서는 아무것도 가져가지 않는다. Enter 는 넣지 않는다.
    #[must_use]
    pub fn wants_keypad(&self, keycode: KeyCode, modifier: ModifierState) -> bool {
        keycode != KeyCode::KpEnter && self.keypad_op(keycode, modifier).is_some()
    }

    /// 앱에 Backspace 를 한 번 보내야 하면 참을 돌려주고 표시를 내린다.
    ///
    /// 조합이 없을 때 숫자패드 `-` 를 누르면 선다. `InputResult` 는 소비됨이라 원래 글쇠는
    /// 앱에 가지 않는다.
    pub fn take_key_backspace(&mut self) -> bool {
        std::mem::take(&mut self.keypad.pending_backspace)
    }

    /// 이 누름이 한자 글쇠인가: 설정된 한자 키이거나, 키패드 자판의 한자 글쇠(`*`).
    #[must_use]
    pub fn is_hanja_press(&self, keycode: KeyCode, modifier: ModifierState) -> bool {
        let keycode = match self.keypad_op(keycode, modifier) {
            Some(KeypadOp::Key(k)) => k,
            _ => keycode,
        };
        self.is_hanja_key(keycode)
    }

    pub(super) fn keypad_op(&self, keycode: KeyCode, modifier: ModifierState) -> Option<KeypadOp> {
        // 수정자 전환키(RightAlt 등) 뒤 고정 키가 남긴 비트는 `press_key_inner` 처럼 없는 것으로 본다.
        let modifier = self.peek_sticky_masked_modifiers(modifier);
        if !keycode.is_keypad()
            || !modifier.num_lock
            || modifier.shift
            || modifier.control
            || modifier.alt
            || modifier.super_key
            || self.content_purpose.should_block_hangul()
            || !(self.keypad.english || self.korean_context.keypad().is_some())
        {
            return None;
        }
        if self.candidate_mode.hanja || self.candidate_mode.special_char || self.is_emoji_popup_active() {
            return Some(KeypadOp::Key(self.keypad_popup_key(keycode)));
        }
        let english = self.input_category == InputCategory::English;
        let on = if english { self.keypad.english } else { self.korean_context.keypad().is_some() };
        if !on {
            return (keycode == KeyCode::KpDivide).then_some(KeypadOp::Toggle);
        }
        let digit = keycode.keypad_digit();
        let op = match keycode {
            KeyCode::KpEnter => KeypadOp::Key(KeyCode::Enter),
            KeyCode::KpSubtract => KeypadOp::Key(KeyCode::Backspace),
            KeyCode::KpAdd if self.korean_context.is_composing() => KeypadOp::Commit,
            KeyCode::KpAdd => KeypadOp::Key(KeyCode::Space),
            KeyCode::KpDivide => KeypadOp::Toggle,
            KeyCode::KpMultiply => KeypadOp::Pos(PadPos { row: 3, col: 0 }),
            KeyCode::KpDecimal => KeypadOp::Pos(PadPos { row: 3, col: 2 }),
            _ => match digit? {
                0 => KeypadOp::Pos(PadPos { row: 3, col: 1 }),
                n => {
                    let line = (n - 1) / 3;
                    let row = match self.keypad.arrangement {
                        KeypadArrangement::Position => 2 - line,
                        KeypadArrangement::Digit => line,
                    };
                    KeypadOp::Pos(PadPos { row, col: (n - 1) % 3 })
                }
            },
        };
        if english {
            return Some(match op {
                KeypadOp::Pos(pos) => KeypadOp::Latin(pos, digit.map_or('.', |d| char::from(b'0' + d))),
                op => op,
            });
        }
        // 한자 글쇠는 설정된 한자 키를 누른 것과 똑같이 다룬다(커서 앞 글 읽기·최근 확정 추적 포함).
        if let KeypadOp::Pos(pos) = op
            && let Some(hanja) = self.hanja_keys.first()
            && self.is_pad_hanja(pos)
        {
            return Some(KeypadOp::Key(*hanja));
        }
        Some(op)
    }

    fn is_pad_hanja(&self, pos: PadPos) -> bool {
        self.korean_context.keypad().is_some_and(|p| matches!(p.key(pos), Some(PadKey::Action(PadAction::Hanja))))
    }

    /// 후보 팝업에서 숫자패드 글쇠가 하는 일.
    fn keypad_popup_key(&self, keycode: KeyCode) -> KeyCode {
        match keycode {
            KeyCode::Kp1 => KeyCode::Num1,
            KeyCode::Kp2 => KeyCode::Num2,
            KeyCode::Kp3 => KeyCode::Num3,
            KeyCode::Kp4 => KeyCode::Num4,
            KeyCode::Kp5 => KeyCode::Num5,
            KeyCode::Kp6 => KeyCode::Num6,
            KeyCode::Kp7 => KeyCode::Num7,
            KeyCode::Kp8 => KeyCode::Num8,
            KeyCode::Kp9 => KeyCode::Num9,
            KeyCode::Kp0 => KeyCode::PageDown,
            KeyCode::KpEnter => KeyCode::Enter,
            KeyCode::KpAdd => KeyCode::Space,
            KeyCode::KpSubtract => KeyCode::Backspace,
            KeyCode::KpDecimal => KeyCode::Period,
            KeyCode::KpMultiply => self.hanja_keys.first().copied().unwrap_or(KeyCode::PageUp),
            _ => KeyCode::Escape,
        }
    }

    /// 본 자판 글쇠로 옮길 수 없는 일(자판 글쇠·확정·한영 전환)을 처리한다.
    pub(super) fn press_keypad(
        &mut self,
        op: KeypadOp,
        keycode: KeyCode,
        modifier: ModifierState,
    ) -> InputResult {
        self.sticky_toggle_mask = None;
        match op {
            KeypadOp::Toggle => {
                let was_composing = self.korean_context.is_composing();
                self.toggle_input_category();
                return if was_composing { InputResult::committed() } else { InputResult::consumed() };
            }
            KeypadOp::Commit => {
                self.finalize_chord_buffer();
                self.flush_preedit();
                return InputResult::committed();
            }
            KeypadOp::Key(_) | KeypadOp::Pos(_) | KeypadOp::Latin(..) => {}
        }
        let (KeypadOp::Pos(pos) | KeypadOp::Latin(pos, _)) = op else { return InputResult::not_consumed() };
        self.note_voice_interrupt(keycode, modifier);
        self.finalize_chord_buffer();
        if op == KeypadOp::Pos(pos) && self.is_pad_hanja(pos) {
            return self.process_hanja_key();
        }

        let now = Instant::now();
        let new_run = !self.keypad.repeat_timeout.is_zero()
            && self
                .keypad
                .last_press
                .is_some_and(|t| now.duration_since(t) >= self.keypad.repeat_timeout);
        self.keypad.last_press = Some(now);
        let r = match op {
            KeypadOp::Latin(keypad_english::CASE_KEY, _) => {
                if self.korean_context.latin_swap_case() { PadPress::Changed } else { PadPress::Ignored }
            }
            KeypadOp::Latin(_, digit) => {
                self.korean_context.latin_press(pos, digit, modifier.caps_lock, new_run);
                PadPress::Changed
            }
            _ => self.korean_context.pad_press(pos, new_run),
        };
        self.take_context_committed();
        self.update_preedit_cache();
        unim_log!("ENGINE", "키패드 글쇠 -> preedit={}자", self.preedit_cache.chars().count());
        if !self.commit_buffer.is_empty() {
            return InputResult::committed();
        }
        match r {
            PadPress::Changed => InputResult::preedit_updated(),
            PadPress::Ignored => InputResult::consumed(),
        }
    }

    /// 앱으로 넘어갈 Backspace 를 신호로 바꾼다(원래 글쇠는 `-` 라 그대로 넘길 수 없다).
    ///
    /// 이 누름이 글을 확정했으면(후보 팝업을 닫으며 원래 글을 되돌린 경우) 지울 글자는 아직 앱에
    /// 가지 않은 그 글의 끝이다. 신호는 확정문과 함께 보낼 수 없으므로 여기서 떼어 낸다.
    pub(super) fn keypad_backspace_signal(&mut self, before_len: usize) -> InputResult {
        if self.commit_buffer.len() > before_len {
            self.commit_buffer.pop();
            return if self.commit_buffer.is_empty() {
                InputResult::preedit_updated()
            } else {
                InputResult::committed()
            };
        }
        self.keypad.pending_backspace = true;
        InputResult::consumed()
    }

    pub(super) fn clear_keypad_signal(&mut self) {
        self.keypad.pending_backspace = false;
    }
}
