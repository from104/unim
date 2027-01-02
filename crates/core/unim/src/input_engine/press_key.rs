//! Press 계열 키 처리 hot path.
//!
//! `press_key_code`/`press_key`/`process_korean_key`/`process_english_key`/
//! `parse_trigger_key`/`match_auto_english_trigger` + preedit/상태 helper들을 한 파일에 묶어
//! 인라인 가능성을 보존한다.

use super::engine::InputEngine;
use crate::input_engine::chord_buffer::ChordFlushResult;
use crate::input_engine::chord_compose::{ChordEntry, ChordEntryKind, ChordResult};
use crate::input_engine::chord_compose::compose_chord;
use super::keypad::KeypadOp;
use super::types::{AtfHotkey, AutoEnglishTrigger, InputResult};
use crate::config::{Config, InputCategory};
use crate::hangul::jamo::{Cho, JamoEnum, Jong, Jung};
use crate::keycode::{KeyCode, ModifierState};
use crate::unim_log;

/// 모아치기 병합 기준 음절: (초성, 중성, 종성, 입력 순서 자모).
pub(crate) type ChordBase = (Option<Cho>, Option<Jung>, Option<Jong>, Vec<JamoEnum>);

/// chord 결과를 앞 음절에 합칠 수 있으면 합친 (초성, 중성, 종성) 을 돌려준다.
///
/// 세벌식 풀어쓰기의 "빈 자리 채우기"를 chord 에도 적용한다 — 앞 음절에 아직 없는
/// 뒤쪽 영역만 chord 가 채울 때 한 음절로 본다.
/// - 앞 음절 = 초성만: chord 에 초성이 없고 중성이 있으면 (앞 초성, chord 중성, chord 종성)
/// - 앞 음절 = 초성+중성(종성 없음): chord 가 종성만이면 (앞 초성, 앞 중성, chord 종성)
/// - 그 밖(앞 음절에 종성이 있음, 초성이 없음, chord 에 초성이 있음)은 합치지 않는다.
#[allow(clippy::similar_names, reason = "jung·jong 은 한글 중성·종성의 표준 용어라 바꾸지 않는다")]
fn chord_merge(
    base: &ChordBase,
    cho: Option<Cho>,
    jung: Option<Jung>,
    jong: Option<Jong>,
) -> Option<(Option<Cho>, Option<Jung>, Option<Jong>)> {
    let (b_cho, b_jung, b_jong, _) = base;
    if b_cho.is_none() || b_jong.is_some() || cho.is_some() {
        return None;
    }
    match b_jung {
        None if jung.is_some() => Some((*b_cho, jung, jong)),
        Some(_) if jung.is_none() && jong.is_some() => Some((*b_cho, *b_jung, jong)),
        _ => None,
    }
}

/// 자모를 호환 자모 글자로 (Case C fallback 용).
fn compat_char(j: JamoEnum) -> Option<char> {
    use crate::hangul::jamo::Jamo;
    match j {
        JamoEnum::Cho(c) => Some(Jamo::get_unicode_compat(&c)),
        JamoEnum::Jung(c) => Some(Jamo::get_unicode_compat(&c)),
        JamoEnum::Jong(c) => Some(Jamo::get_unicode_compat(&c)),
        JamoEnum::Special(_) => None,
    }
}

/// 중성 없이 종성이 있는 chord 결과는 그 자체로 음절이 되지 못한다(주입하면 preedit 이
/// 비어 자모가 사라진다).
fn chord_syllable_valid(r: &ChordResult) -> bool {
    !(r.jong.is_some() && r.jung.is_none())
}

/// ATF 토글 핫키 오토리핏 디바운스 창.
///
/// 동일 키코드가 이 시간 이내에 다시 매칭되면(키 홀드에 의한 자동반복) 토글을
/// 생략하고 소비만 한다. 홀드가 지속되는 한 매 반복마다 시각이 갱신돼 rolling
/// window 로 차단이 유지된다. 일반적인 키보드 자동반복 주기(약 30~40ms)보다
/// 넉넉히 크되, 의도적 재토글을 방해하지 않을 만큼 짧게 잡는다.
const ATF_HOTKEY_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

/// 음성 입력 중 이 키(+수정자)가 "멈춤" 키인지 — 순수 분류(설정·토글키 예외는 호출 쪽).
pub(super) fn voice_interrupt_key(keycode: KeyCode, modifier: ModifierState) -> bool {
    if keycode.is_modifier()
        || matches!(keycode, KeyCode::Korean | KeyCode::Hanja | KeyCode::Unknown)
    {
        return false;
    }
    // Ctrl/Alt/Super 조합 단축키는 키 종류와 무관하게 멈춤(Esc·F 키 포함).
    if modifier.control || modifier.alt || modifier.super_key {
        return true;
    }
    !matches!(
        keycode,
        KeyCode::Escape
            | KeyCode::CapsLock
            | KeyCode::NumLock
            | KeyCode::Insert
            | KeyCode::F1
            | KeyCode::F2
            | KeyCode::F3
            | KeyCode::F4
            | KeyCode::F5
            | KeyCode::F6
            | KeyCode::F7
            | KeyCode::F8
            | KeyCode::F9
            | KeyCode::F10
            | KeyCode::F11
            | KeyCode::F12
    )
}

impl InputEngine {
    /// 키 코드를 처리합니다.
    ///
    /// # Arguments
    ///
    /// * `hardware_code` - 하드웨어 키코드 (evdev)
    /// * `modifier` - 수정자 키 상태
    /// * `config` - 현재 설정
    ///
    /// # Returns
    ///
    /// 입력 처리 결과
    pub fn press_key_code(
        &mut self,
        hardware_code: u16,
        modifier: ModifierState,
        config: &Config,
    ) -> InputResult {
        let keycode = KeyCode::from_evdev_keycode(hardware_code);
        self.press_key(keycode, modifier, config)
    }

    /// `KeyCode를` 처리합니다.
    ///
    /// 본 처리는 `press_key_inner` 가 하고, 이 래퍼는 그 결과로 최근 확정 음절 버퍼
    /// (한자 단어 대상①)를 갱신하는 단일 `초크포인트다(HANJA_WORD_SPEC` §2.2.1 —
    /// `recent_track_after_key`). `InputResult` 는 inner 결과 그대로.
    ///
    /// # Arguments
    ///
    /// * `keycode` - 변환된 키코드
    /// * `modifier` - 수정자 키 상태
    /// * `config` - 현재 설정
    ///
    /// # Returns
    ///
    /// 입력 처리 결과
    pub fn press_key(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
        config: &Config,
    ) -> InputResult {
        self.key_frame.toggle_blocked = false;
        self.key_frame.popup_reprocessed = false;
        // 끌어오기 교체 수는 그 키 프레임에서만 유효하다. 호스트가 앞 프레임에서 가져가지
        // 않은 값이 남아 엉뚱한 글자를 지우지 않게 한다.
        self.pending_pull_retract = 0;
        self.clear_keypad_signal();
        // R10 — 판정을 미룬 한자키가 있는데 다른 키가 왔다: 조용히 취소하고 이 키는 정상 처리.
        if self.sw.pending_defer.is_some() && !keycode.is_modifier() {
            self.sw_cancel_defer("key");
        }
        self.key_frame.boundary = false;
        let before_len = self.commit_buffer.len();
        // 한자키 분기가 같은 키 안의 chord 확정 델타를 중간 흡수하는 기준점.
        self.recent_mark = before_len;
        let was_popup = self.candidate_mode.hanja || self.candidate_mode.special_char || self.is_emoji_popup_active();
        let cat_before = self.input_category;
        let had_word_text = self.korean_context.has_word_text();
        // pull 경로의 대상③ 소진 표시는 "다음 키 처리"에서 내린다 — 이번 키의 한자 idle
        // 분기만 값을 본다(HANJA_WORD_SPEC §2.4b.3).
        self.sw.exhausted_key = std::mem::take(&mut self.surrounding_state.word_exhausted);
        // 상용구: 직전 확장 되돌리기 키면 여기서 소비한다(조합·팝업이 없을 때만).
        if let Some(r) = self.snippet_try_undo(keycode, modifier, was_popup) {
            self.sw.exhausted_key = false;
            return r;
        }
        // 키패드 자판이 가져가는 숫자패드 글쇠. 본 자판 글쇠와 같은 일이면 그 글쇠로 바꿔, 아래
        // 추적(최근 확정·커서 주변·상용구)도 같은 글쇠로 본다.
        let pad_op = self.keypad_op(keycode, modifier);
        let raw_key = keycode;
        let keycode = match pad_op {
            Some(KeypadOp::Key(k)) => k,
            _ => keycode,
        };
        let r = match pad_op {
            None | Some(KeypadOp::Key(_)) => self.press_key_inner(keycode, modifier, config),
            Some(op) => self.press_keypad(op, keycode, modifier),
        };
        self.sw.exhausted_key = false;
        self.track_word_text_after_key(before_len);
        // 모음 끌어오기가 확정된 앞 글자를 고쳤다: 최근 확정 버퍼에서 그만큼 떼고(한자 단어
        // 변환의 지울 수가 어긋나지 않게) 커서 주변 글은 낡음으로 본다.
        let retract = self.korean_context.take_pull_retract();
        if retract > 0 {
            self.pending_pull_retract += retract;
            for _ in 0..retract {
                self.recent_pop();
            }
            self.snippet_note_retract(retract);
            self.surrounding_state.stale = true;
        }
        self.recent_track_after_key(keycode, modifier, r, before_len, was_popup, cat_before);
        self.surrounding_track_after_key(keycode, modifier, r, before_len, was_popup);
        self.snippet_track_after_key(keycode, modifier, r, before_len, was_popup);
        if keycode != KeyCode::Backspace || r.consumed {
            return r;
        }
        // 팝업을 닫으며 되돌린 글은 아직 앱에 가지 않았다. 확정하고 앱에 지우게 하지 않고 여기서 지운다.
        // Ctrl+Backspace 같은 단축키는 확정만 하고 앱에 맡긴다.
        let from_pad = raw_key == KeyCode::KpSubtract;
        let plain = !(modifier.control || modifier.alt || modifier.super_key);
        if from_pad || (was_popup && plain) {
            if let Some(erased) = self.erase_restored_text(before_len) {
                if !had_word_text && self.commit_buffer.len() <= before_len {
                    self.korean_context.note_word_boundary();
                }
                return erased;
            }
            if from_pad {
                return self.keypad_backspace_signal();
            }
        }
        r
    }

    /// 홀로 쌍초성 풀어쓰기가 보는 "이 낱말에 앞 글자 있음" 표시(`text_since_boundary`)를 키 프레임
    /// 끝에서 한 번에 갱신한다. 경로마다 따로 알리지 않고 이 규칙 하나로 모은다.
    ///
    /// - 경계: 이번 프레임이 실제로 Space·Enter·Tab·Esc 처리 분기(`frame_boundary`)에 닿았으면 표시를
    ///   내린다(한글·영문 모드, 소비·통과 무관). 키 코드를 겉에서 보지 않으므로 고정키 잔류 수정자
    ///   마스킹 뒤의 키, 음성 중지 Esc·단축키·전환키로 소비된 키, 팝업 조작 키는 경계가 아니다.
    ///   팝업이 닫히고 키가 재처리되면 그 재처리가 분기에 닿으므로 경계가 된다.
    /// - 그 밖에 이번 프레임에 `commit_buffer` 가 자랐으면(한자·특수문자·이모지 확정, 조합 flush,
    ///   기호·영문·chord 비자모 확정 포함) 표시를 올린다.
    /// - 비밀번호·PIN 칸에서는 추적하지 않고 표시를 내려 둔다.
    fn track_word_text_after_key(&mut self, before_len: usize) {
        if self.content_purpose.should_block_hangul() || self.key_frame.boundary {
            self.korean_context.note_word_boundary();
        } else if self.commit_buffer.len() > before_len {
            self.korean_context.note_text_committed();
        }
    }

    /// 호스트가 엔진을 거치지 않고 처리한 낱말 경계 키(Space·Enter·Tab·Esc)를 알린다
    /// (Windows TSF·IMM32 의 비조합 통과 경로). 홀로 쌍초성 풀어쓰기의 "앞 글자 없음" 판정용.
    pub fn note_word_boundary(&mut self) {
        self.korean_context.note_word_boundary();
    }

    /// 키 프레임 밖(마우스 선택·타이머 flush·교정 재생)에서 엔진이 앱에 글자를 확정했음을 알린다.
    /// 비밀번호·PIN 칸에서는 추적하지 않는다.
    pub fn note_text_committed(&mut self) {
        if !self.content_purpose.should_block_hangul() {
            self.korean_context.note_text_committed();
        }
    }

    /// 음성 입력·화면 키보드 토글 단축키 매칭 — 매칭하면 키를 소비하고(`Some`), 아니면 `None`.
    ///
    /// 신호(`pending_voice_toggle`)는 호스트가 `set_voice_key_repeat(false)` 로 알린 **새 눌림**에만
    /// 세운다. 반복(홀드) 눌림은 소비만 하고 신호는 생략한다 — 엔진은 반복 여부를 모르므로
    /// (프런트가 `state` 비트로 알려 주거나 호스트가 추정한다) 시간창 디바운스를 두지 않는다.
    /// 반복 여부를 알리지 않은 호스트의 기본값은 "새 눌림"이다.
    fn try_service_hotkey(&mut self, keycode: KeyCode, modifier: ModifierState) -> Option<InputResult> {
        let voice = self.is_voice_hotkey(keycode, modifier);
        // 같은 조합을 둘에 정했으면 음성이 먼저다.
        let osk = !voice && self.is_screen_keyboard_hotkey(keycode, modifier);
        if !voice && !osk {
            return None;
        }
        if !self.voice.key_repeat {
            self.pending_voice.toggle |= voice;
            self.pending_voice.osk |= osk;
        }
        Some(InputResult::consumed())
    }

    /// 음성 입력이 듣는 중일 때 맨 Esc 를 소비하고 중지 신호를 세운다. 해당 없으면 `None`.
    ///
    /// 조건(전부): 호스트가 `set_voice_active(true)` · 수정자 전무(Shift 포함) · 조합 중 아님
    /// (한글 조합·chord 버퍼·preedit 캐시) · 팝업(한자·특수문자·이모지) 닫힘 · 비밀번호/PIN 칸
    /// 아님(토글과 같은 차단 — 민감 칸에서 Esc 를 먹고 아무 일도 안 하면 앱이 키를 잃는다).
    /// 자동반복(홀드)도 소비하며 신호를 다시 세운다 — 서비스 `Stop` 은 멱등이고, 호스트의
    /// `voice_active` 가 내려가기 전까지 반복 Esc 가 앱에 새는 것보다 낫다.
    fn try_voice_stop(&mut self, keycode: KeyCode, modifier: ModifierState) -> Option<InputResult> {
        if !self.voice.active
            || keycode != KeyCode::Escape
            || modifier.shift
            || modifier.control
            || modifier.alt
            || modifier.super_key
            || self.popup_state.is_some()
            || self.candidate_mode.hanja
            || self.candidate_mode.special_char
            || self.korean_context.is_composing()
            || self.chord_buffer.has_pending()
            || !self.preedit_cache.is_empty()
            || self.content_purpose().should_block_hangul()
        {
            return None;
        }
        self.pending_voice.stop = true;
        Some(InputResult::consumed())
    }

    /// 음성 입력 중 이 키가 "멈춤" 키인지 — 맞으면 `pending_voice_interrupt` 를 세운다(키는 소비하지 않음).
    ///
    /// 멈춤: 글자·숫자·기호·Space·Backspace/Delete·Enter·Tab·화살표·Home/End·PgUp/PgDn(본문·커서를
    /// 바꾸는 키)과 Ctrl/Alt/Super 와 함께 누른 모든 키(조합 단축키). 무시: 수정자 단독·Esc(별도 규칙:
    /// `try_voice_stop`)·한/영·한자(설정된 `toggle_keys`·`hanja_keys` 포함)·F1~F12·CapsLock·Insert·
    /// 미디어 등 알 수 없는 키·음성 토글 단축키. 눌림 기준이라 키 릴리스는 엔진에 오지 않고, 홀드 반복은
    /// 호스트가 첫 신호에서 `voice_active` 를 내려 한 번만 처리된다.
    pub(super) fn note_voice_interrupt(&mut self, keycode: KeyCode, modifier: ModifierState) {
        if !self.voice.active
            || !self.voice.key_interrupt
            || self.toggle_keys.contains(&keycode)
            || self.hanja_keys.contains(&keycode)
            || self.is_voice_hotkey(keycode, modifier)
            || self.is_screen_keyboard_hotkey(keycode, modifier)
        {
            return;
        }
        if voice_interrupt_key(keycode, modifier) {
            self.pending_voice.interrupt = true;
        }
    }

    /// `press_key` 의 본 처리 (래퍼 없이). 팝업 미지원 키 재처리 재귀가 이것을 부른다.
    pub(super) fn press_key_inner(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
        config: &Config,
    ) -> InputResult {
        // 고정키(Sticky Keys) 래치 잔류 마스킹 — 직전에 수정자 토글키(RightAlt 등)로
        // 전환이 성사됐다면, 이번 키의 잔류 수정자 비트 하나를 지운다(일회성 소비).
        // 이 처리는 어떤 분기보다 먼저 와야 아래의 단축키 가드(control||alt||super)가
        // 래치 잔류를 단축키로 오분류해 첫 자모를 버리는 것을 막는다. 마스크가 없는
        // 평소 경로(None)는 modifier 를 건드리지 않아 바이트 동일 무회귀.
        let mut modifier = modifier;
        if let Some(latch) = self.sticky_toggle_mask.take() {
            latch.clear_from(&mut modifier);
        }

        // 설정된 한/영 전환키 여부. RightAlt 처럼 그 자체가 수정자인 키도 토글키로
        // 지정될 수 있으므로(기본값 ["Korean","RightAlt"]) is_modifier 가드보다
        // 먼저 판정해 둔다.
        let is_toggle_key = self.toggle_keys.contains(&keycode);

        // 수정자 키만 누른 경우 무시 — 단, 토글키(RightAlt 등)는 아래에서 처리.
        if keycode.is_modifier() && !is_toggle_key {
            return InputResult::not_consumed();
        }

        // 음성 입력 토글 단축키 중 **수정자 조합**은 팝업 분기보다 먼저 본다. 팝업은 모르는 키를
        // 닫고 재처리하거나(미지원 키 재귀) 글자 키를 후보 선택·검색에 쓰므로, 앞서지 않으면
        // Ctrl+Shift+Insert 같은 조합이 팝업을 닫거나 입력으로 새 버려 토글이 안 된다. 수정자 없는
        // 표기는 팝업 키(숫자·방향·Enter 등)와 겹칠 수 있어 종전처럼 팝업이 우선한다 — 조합
        // 표기만 앞세우므로 기존 팝업 키는 영향이 없다. 팝업은 그대로 열려 있고 키만 소비된다.
        if (modifier.control || modifier.alt || modifier.super_key)
            && let Some(r) = self.try_service_hotkey(keycode, modifier) {
                return r;
            }

        // 음성 입력 중 본문·커서를 바꾸는 키 = 음성 중단(키는 그대로 아래 경로로 처리된다).
        self.note_voice_interrupt(keycode, modifier);

        // 음성 입력 중 맨 Esc = 음성 중지(Win+H 와 같은 UX). 조합 중(preedit·chord)이거나 팝업이
        // 열려 있으면 `try_voice_stop` 이 None 을 돌려줘 Esc 는 종전대로(조합 커밋·팝업 닫기) 간다.
        if let Some(r) = self.try_voice_stop(keycode, modifier) {
            return r;
        }

        // 팝업(한자/특수문자/이모지) 활성 상태에서 키 인터셉트.
        // PR #1: Emoji 팝업도 이 분기로 들어오도록 popup_state 진입.
        // (팝업 중에는 토글키도 다른 키와 동일하게 팝업이 우선 처리한다 —
        //  기존 한/영 키 동작과 동일.)
        if self.candidate_mode.hanja || self.candidate_mode.special_char || self.is_emoji_popup_active() {
            // 한자 팝업 중 한자키 재타 = 대상① target 접미 축소(HANJA_WORD_SPEC Q7(a)).
            // 축소할 수 없으면(길이 1·대상②·단축키 조합) 현행 경로(미지원 키 재처리).
            if self.candidate_mode.hanja
                && self.hanja_keys.contains(&keycode)
                && !(modifier.control || modifier.alt || modifier.super_key)
            {
                // 대상③ 은 다음 후보로 순환(소진 시 이모지), 그 외는 접미 축소.
                if let Some(r) = self.cycle_surrounding_word(false) {
                    return r;
                }
                if let Some(r) = self.shrink_hanja_target() {
                    return r;
                }
            }
            return self.process_popup_key(keycode, modifier, config);
        }

        // 이모지 팝업 진입은 한자 키 dual-purpose 가 단일 진입점이다 (preedit/조합 idle
        // 상태에서 한자 키가 start_emoji_popup() 호출). 별도 단축키 트리거는 제거됨.

        // 한/영 전환 처리 (설정 기반) — RightAlt 같은 수정자 토글키도 처리하려면
        // 아래 Ctrl/Alt/Super 단축키 가드보다 먼저 검사해야 한다. (RightAlt 는 자기
        // 자신이 Alt 비트를 세우므로, 토글 분기가 단축키 가드 뒤에 있던 종전 코드에선
        // 항상 단축키로 분류돼 토글이 죽어 있었다 — VK_HANGUL 만 동작.)
        // 단, 토글키가 자신이 부여하는 수정자(RightAlt→Alt) 외의 단축키 수정자
        // (Ctrl/Super, 또는 토글키가 수정자가 아닌데 Alt)와 함께 눌리면 단축키로 보고
        // 토글하지 않는다(예: Ctrl+한/영, Ctrl+RightAlt 는 그대로 통과).
        if is_toggle_key
            && let Some(r) = self.try_toggle_key(keycode, modifier) {
                return r;
            }

        // AutoTypeFix 토글 단축키 (설정 기반 — 기본 `Shift+F8` 가 전체 토글).
        //
        // 매칭은 수정자 **정확 일치**(`AtfHotkey`)다: 표기에 등장한 수정자는 눌려
        // 있어야 하고, 등장하지 않은 수정자는 눌리면 안 된다. 그래서 종전의
        // `shortcut_combo` 일괄 배제 가드가 필요 없다 — 설정에 없는 조합(사용자가
        // `F10` 만 등록했을 때의 Shift+F10 컨텍스트 메뉴, Ctrl+F10 등)은 매칭 자체가
        // 실패해 소비되지 않고 그대로 앱에 통과하므로, 앱 단축키 보호를 정확-일치가
        // 구조적으로 대신한다. 수정자 없는 기존 표기(`F10`)는 네 수정자가 전부 false 로
        // 파싱되어 종전 가드 시절과 동작이 동일하다(하위 호환).
        //
        // 이 분기는 한자 분기(아래)보다 앞서므로 `Shift+F9`=ATF, 맨 `F9`=한자/이모지 로
        // 자연히 갈린다. 매칭 시 config·상태는 건드리지 않고 pending_atf_toggle 에 대상
        // 플래그만 적재(InputResult ABI 보존) — 호스트가 take_atf_toggle() 로 드레인해
        // 반전·persist·통지한다. 팝업 활성 중에는 위 팝업 분기가 선행 처리하므로 여기
        // 도달하지 않는다.
        if let Some(kind) = self.atf_hotkey_kind(keycode, modifier) {
            self.arm_atf_toggle(keycode, kind);
            // 호스트는 조합이 끝나야 자판을 바꾼다. 곧바로 듣도록 치던 글을 확정한다.
            if kind == super::types::AtfToggleKind::Keypad {
                self.finalize_chord_buffer();
                if self.korean_context.is_composing() {
                    self.flush_preedit();
                    return InputResult::committed();
                }
            }
            return InputResult::consumed();
        }

        // 음성 입력 토글 단축키: 수정자 없는 표기(맨 키)는 여기서 처리한다. 수정자 조합은
        // 팝업 분기 앞에서 이미 처리돼 도달하지 않는다(`try_service_hotkey`).
        if let Some(r) = self.try_service_hotkey(keycode, modifier) {
            return r;
        }

        // Control/Alt가 눌린 경우 (단축키) 무시
        if modifier.control || modifier.alt || modifier.super_key {
            return self.pass_shortcut(keycode, modifier);
        }

        // 비밀번호/PIN 필드에서는 한글 모드를 영어로 강제 전환
        if self.content_purpose.should_block_hangul()
            && self.input_category == InputCategory::Korean
        {
            unim_log!("ENGINE", "비밀번호 필드 감지: 영문 모드로 강제 전환");
            self.set_input_category(InputCategory::English);
        }

        // 영문 모드의 조합은 숫자패드로 치는 중인 글자뿐이다(`KeypadOp::Latin`).
        if self.input_category == InputCategory::English && self.korean_context.is_composing() {
            return self.english_pad_key(keycode, modifier, config);
        }

        // Hanja 키는 언어 모드 무관 dispatch — preedit/조합 상태에 따라 분기.
        //   * 조합 중 (Korean only): 한자 변환 — 대상①(최근 확정 음절+preedit 최장 사전
        //     접미) 또는 종전(마지막 음절) (HANJA_WORD_SPEC §2.2·§2.3)
        //   * idle + 앱 선택 영역이 사전 정확 일치 한글: 대상② 한자 팝업 (§2.4)
        //   * 그 외 idle (선택 없음·불일치 선택): 이모지 팝업 트리거 (항상 ON, Q8(a))
        //
        // English 모드에서도 idle Hanja → 이모지가 동작해야 함. 종전엔 분기가
        // process_korean_key 안에 있어 영문 모드에서 Hanja 키가 not_consumed 로
        // 떨어져 첫 키 입력이 무시됐다.
        if self.hanja_keys.contains(&keycode) {
            return self.process_hanja_key();
        }

        // 입력 카테고리에 따른 처리
        match self.input_category {
            InputCategory::Korean => self.process_korean_key(keycode, modifier),
            InputCategory::English => self.process_english_key(keycode, modifier),
        }
    }

    /// 한국어 키 입력을 처리합니다.
    pub(super) fn process_korean_key(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
    ) -> InputResult {
        unim_log!(
            "ENGINE",
            "process_korean_key: shift={}, caps={}",
            modifier.shift,
            modifier.caps_lock
        );

        // Hanja 키 dispatch 는 press_key() 상위에서 언어 모드 무관하게 처리됨
        // (영문 모드 첫 키 회귀 방지). 여기까진 도달하지 않는다.

        // 자동 영문 전환 (opt-in): 지정 트리거 키 입력 시 조합 커밋 + 영문 모드로 영구 전환.
        // 제어 키(Escape/Tab/Enter 등)는 passthrough, 문자 키(`/`/`:` 등)는 해당 문자 commit.
        // 이 경로는 **비조합** 트리거 전용이다 — Ctrl/Alt/Super 조합 트리거(`key:Ctrl+B`)는
        // press_key() 상위의 단축키 가드에서 이미 처리돼 여기 도달하지 않는다(정확-일치로
        // 조합 트리거는 modifier 전부 false 인 이 지점의 매처와 절대 일치하지 않음).
        if let Some(trigger) = self.match_auto_english_trigger(keycode, modifier) {
            return self.korean_auto_english(keycode, modifier, trigger);
        }

        // Backspace 처리
        if keycode == KeyCode::Backspace {
            return self.korean_backspace();
        }

        // Enter 처리 - 조합 커밋 후 키 통과
        if keycode == KeyCode::Enter {
            self.key_frame.boundary = true;
            self.finalize_chord_buffer();
            if self.korean_context.is_composing() {
                self.flush_preedit();
                unim_log!("ENGINE", "Enter -> 조합 커밋 후 키 통과");
                return InputResult::committed_passthrough();
            }
            return InputResult::not_consumed();
        }

        // Tab 처리 - 조합 커밋 후 키 통과
        if keycode == KeyCode::Tab {
            self.key_frame.boundary = true;
            self.finalize_chord_buffer();
            if self.korean_context.is_composing() {
                self.flush_preedit();
                unim_log!("ENGINE", "Tab -> 조합 커밋 후 키 통과");
                return InputResult::committed_passthrough();
            }
            return InputResult::not_consumed();
        }

        // Escape 처리 - 조합 커밋 후 키 통과
        if keycode == KeyCode::Escape {
            self.key_frame.boundary = true;
            // chord 버퍼 폐기 (Escape는 입력 취소 의미)
            self.clear_chord_state();
            if self.korean_context.is_composing() {
                self.flush_preedit();
                unim_log!("ENGINE", "Escape -> 조합 커밋 후 키 통과");
                return InputResult::committed_passthrough();
            }
            return InputResult::not_consumed();
        }

        // Space 처리
        if keycode == KeyCode::Space {
            return self.korean_space();
        }

        // 문자 키 처리
        // 한국어 모드에서는 CapsLock을 무시하고 Shift만 적용 (쌍자음 입력용)
        // JSON 키맵 기반으로 레이아웃에 따른 문자 변환
        if let Some((c, place)) = self.korean_key_char(keycode, modifier.shift) {
            return self.korean_char_key(c, place, modifier);
        }

        // 조합 중에 문자가 아닌 키(화살표, F키 등) 입력 시 chord flush 후 커밋 후 키 통과
        self.finalize_chord_buffer();
        if self.korean_context.is_composing() {
            self.flush_preedit();
            unim_log!("ENGINE", "비문자키 -> 조합 커밋 후 키 통과");
            return InputResult::committed_passthrough();
        }

        InputResult::not_consumed()
    }

    /// 한글 모드에서 `keyboard_map`·`key_meta_map` 을 찾을 글자와, 자모가 없는 자리일 때 낼 글자.
    ///
    /// 보통은 영문 자판이 내는 글자로 찾는다. 단, 두 글쇠가 같은 글자를 내는 사용자 자판이면 그 글자로는 자리를 알 수 없어
    /// 한글 맵이 QWERTY 글자로 만들어져 있다(`create_keymaps_with`). 이때는 QWERTY 글자로 찾는다.
    ///
    /// 자모가 없는 자리(두벌식의 숫자·기호)는 영문 자판과 상관없이 QWERTY 자리의 글자를 낸다. 한글 자판은 QWERTY
    /// 자리를 기준으로 짜여 있어, 영문 자판의 글자를 내면 Dvorak 의 `.` 자리에서 `v` 가 나온다. 글자열로 바꾸는 쪽은
    /// `ResolvedKoreanKeymap::symbols` 로 같은 규칙을 따른다.
    fn korean_key_char(&self, keycode: KeyCode, shift: bool) -> Option<(char, char)> {
        let typed = self.english_keymap.get_char(keycode, shift)?;
        let place = if shift { keycode.to_shifted_char() } else { keycode.to_char() }?;
        Some((if self.english_keymap.has_shared_chars() { place } else { typed }, place))
    }

    /// 한/영 전환키 처리. 단축키 조합이면 `None` 을 돌려 아래 경로로 넘긴다.
    fn try_toggle_key(&mut self, keycode: KeyCode, modifier: ModifierState) -> Option<InputResult> {
        let self_is_modifier = keycode.is_modifier();
        let shortcut_combo = modifier.control
            || modifier.super_key
            || (modifier.alt && !self_is_modifier);
        if !shortcut_combo {
            // 비밀번호 필드에서는 한/영 전환 차단
            if self.content_purpose.should_block_hangul()
                && self.input_category == InputCategory::English
            {
                unim_log!(
                    "ENGINE",
                    "한/영 전환 차단: content_purpose={:?}",
                    self.content_purpose
                );
                self.key_frame.toggle_blocked = true;
                return Some(InputResult::consumed());
            }
            // 조합 중이면 먼저 커밋
            let was_composing = self.korean_context.is_composing();
            self.toggle_input_category();
            // 고정키 충돌 방어: 토글키가 그 자체로 수정자(RightAlt 등)라면, 고정키
            // 래치가 다음 키에 그 수정자 비트를 잔류시킬 수 있다. 다음 키 1건에서
            // 해당 비트를 지우도록 마스크를 예약한다(비-수정자 토글키 Korean/Hangul
            // 은 래치가 없어 예약 안 함 → 평소 경로 무회귀).
            self.sticky_toggle_mask =
                super::engine::LatchModifier::of_keycode(keycode);
            // 조합 중이었으면 commit이 발생했으므로 committed() 반환
            if was_composing {
                return Some(InputResult::committed());
            }
            return Some(InputResult::consumed());
        }
        None
    }

    /// 매칭된 ATF 토글을 적재한다. 자동반복이면 토글만 생략한다.
    fn arm_atf_toggle(&mut self, keycode: KeyCode, kind: super::types::AtfToggleKind) {
        // 오토리핏 디바운스: 동일 키 홀드로 press_key 가 연속 호출될 때 토글이
        // 반복 반전되는 것을 막는다. 소비는 항상 유지(홀드 중 키가 앱으로 새면
        // 안 됨)하되, ATF_HOTKEY_DEBOUNCE 이내 동일 키코드 재매칭이면 토글만
        // 생략하고 시각을 갱신해 홀드 내내 rolling window 로 차단한다.
        let now = std::time::Instant::now();
        let is_repeat = matches!(
            self.last_atf_hotkey,
            Some((last_key, last_at))
                if last_key == keycode && now.duration_since(last_at) < ATF_HOTKEY_DEBOUNCE
        );
        self.last_atf_hotkey = Some((keycode, now));
        // 첫 자동 반복은 보통 0.5초 뒤에 와서 위 시간 창을 벗어난다. 호스트가 알린 반복도 함께 본다.
        if !is_repeat && !self.voice.key_repeat {
            self.pending_atf_toggle = Some(kind);
        }
    }

    /// Ctrl/Alt/Super 조합 키: 조합 중인 글을 확정하고 키는 앱으로 넘긴다.
    fn pass_shortcut(&mut self, keycode: KeyCode, modifier: ModifierState) -> InputResult {
        // 자동 영문 전환 — modifier 조합 트리거 (opt-in, 예: `key:Ctrl+B`).
        // 이 가드 블록은 Ctrl/Alt/Super 조합을 process_korean_key(:235)의
        // 비조합 매처보다 먼저 조기 return 하므로, 조합 트리거는 여기서 평가해야
        // press flow 에 도달한다. 매처의 정확-일치(ctrl/alt/super 평 bool) 덕에
        // legacy·비조합 트리거(전부 false)는 조합 modifier 와 구조적으로 불일치 →
        // 종전 '조합 시 불발' 이 그대로 보존된다.
        //
        // 발동 시 계약: 키는 **절대 소비하지 않는다**(tmux prefix Ctrl+B 등이
        // 앱으로 반드시 전달돼야 함). char 커밋도 하지 않는다 — 조합 중이면
        // 직전 preedit 만 flush(committed_passthrough), idle 이면 not_consumed.
        if self.match_auto_english_trigger(keycode, modifier).is_some() {
            // 대기 중인 모아치기 chord 도 같이 확정한다(남겨 두면 idle 타이머가 나중에 흘린다).
            self.finalize_chord_buffer();
            let was_composing = self.korean_context.is_composing();
            if was_composing {
                self.flush_preedit();
            }
            self.set_input_category(InputCategory::English);
            unim_log!(
                "ENGINE",
                "auto-english(combo): '{:?}' -> 영문 전환 + passthrough (composing={})",
                keycode,
                was_composing
            );
            return if was_composing {
                InputResult::committed_passthrough()
            } else {
                InputResult::not_consumed()
            };
        }
        // 조합 중이면 먼저 커밋하고 **키는 앱으로 통과**시킨다. 소비해 버리면
        // Ctrl+C·Ctrl+V·Ctrl+A·Ctrl+Insert 같은 단축키가 조합 중 한 번 증발한다
        // (글자만 확정되고 단축키는 앱에 닿지 않음). 확정이 키보다 먼저 가야 하는
        // 순서는 Enter·Home 등과 같은 `committed_passthrough` 경로가 프런트별로
        // 이미 보장한다(GNOME 확장은 미소비+커밋 키를 한 회차 미루고, XIM 은 확정 응답을
        // 받은 뒤 키를 전달한다). UNIM 자신의 단축키(음성·한자·토글·ATF)는 이 앞에서 소비된다.
        self.finalize_chord_buffer();
        if self.korean_context.is_composing() {
            self.flush_preedit();
            return InputResult::committed_passthrough();
        }
        InputResult::not_consumed()
    }

    /// 한자 키: 조합 중이면 한자 변환, 아니면 선택·커서 단어 판정 뒤 이모지 팝업.
    pub(super) fn process_hanja_key(&mut self) -> InputResult {
        // chord 버퍼에 대기 중인 자모가 있으면 먼저 flush — Space/Enter와 동일 패턴.
        // chord 진행 중 한자 키 입력 시 현재 chord 를 음절로 확정한 뒤 한자 변환 진입.
        // (preview inject 된 경우 finalize_chord_buffer 가 중복 처리 회피)
        self.finalize_chord_buffer();
        // chord finalize 가 방금 확정한 음절("민")을 target 풀에 흡수 — 안 하면 풀이
        // "대한"+"국" 이 되어 "한국"·확정 접두 1 로 '민' 을 오삭제한다(§2.2.1).
        self.recent_absorb_commit_delta();
        let idle =
            self.preedit_cache.is_empty() && !self.korean_context.is_composing();
        if idle {
            // 비밀번호·PIN 칸: 한자·이모지 팝업을 열지 않고 키를 앱에 넘긴다
            // (팝업 계열은 비밀번호 칸에서 모두 닫는다는 규칙과 같게, HANJA_WORD_SPEC §2.8).
            if self.content_purpose.should_block_hangul() {
                return InputResult::not_consumed();
            }
            if self.sw.exhausted_key {
                // pull 경로에서 대상③ 후보가 소진된 뒤의 폴백 키 — 이모지.
                unim_log!(
                    "ENGINE",
                    "대상③: reason=exhausted client={} → 이모지",
                    self.client_tag
                );
            } else {
                // 대상②(선택)·대상③(커서 주변 단어) 판정은 resolve_idle 이 한다.
                // 대상이 없거나 불일치면 종전 idle 동작(이모지)으로 폴백(Q8(a)).
                let r = self.start_hanja_conversion();
                if self.candidate_mode.hanja {
                    return r;
                }
                if self.sw.pending_defer.is_some() {
                    // 판정 보류(R7·R8) — 이모지도 열지 않는다. 재판정이 열거나 취소한다.
                    return InputResult::consumed();
                }
            }
            self.start_emoji_popup();
            return InputResult::consumed();
        }
        self.start_hanja_conversion()
    }

    /// 한국어 모드의 자동 영문 전환: 조합을 확정하고 영문으로 바꾼 뒤 트리거 문자를 낸다.
    fn korean_auto_english(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
        trigger: AutoEnglishTrigger,
    ) -> InputResult {
        // 트리거가 경계 키(기본 `key:Escape`)면 이 키가 곧 낱말 경계다.
        if matches!(keycode, KeyCode::Space | KeyCode::Enter | KeyCode::Tab | KeyCode::Escape) {
            self.key_frame.boundary = true;
        }
        self.finalize_chord_buffer();
        let was_composing = self.korean_context.is_composing();
        if was_composing {
            self.flush_preedit();
        }
        self.set_input_category(InputCategory::English);
        let produced = match trigger {
            // Functional: 종전대로 QWERTY 영문 char 산출 (대부분 None — passthrough).
            AutoEnglishTrigger::Functional { .. } => {
                if modifier.shift {
                    keycode.to_shifted_char()
                } else {
                    keycode.to_char()
                }
            }
            // Character: 트리거 등록 char 그대로 commit (비-QWERTY 한국어 안전).
            // 매칭 단계에서 이미 `produces_char_in_korean(...) == Some(ch)` 가 보장됐다.
            AutoEnglishTrigger::Character(ch) => Some(ch),
        };
        if let Some(c) = produced {
            self.commit_buffer.push(c);
            unim_log!(
                "ENGINE",
                "auto-english: '{:?}' -> 영문 전환 + commit",
                keycode
            );
            return InputResult::committed();
        }
        unim_log!(
            "ENGINE",
            "auto-english: '{:?}' -> 영문 전환 + passthrough (composing={})",
            keycode,
            was_composing
        );
        if was_composing {
            InputResult::committed_passthrough()
        } else {
            InputResult::not_consumed()
        }
    }

    /// 한국어 모드 Backspace: 조합 중이면 자모 하나를 지운다.
    fn korean_backspace(&mut self) -> InputResult {
        // chord 버퍼에 대기 중인 자모가 있으면 먼저 finalize (preview 이미 반영 여부 자동 처리)
        self.finalize_chord_buffer();
        if self.korean_context.is_composing() {
            self.korean_context.backspace();
            // 끌어오기 되돌리기(하꾜 ⌫ → 학교)는 음절 모드에서 앞 음절을 다시 확정한다.
            self.take_context_committed();
            self.update_preedit_cache();
            unim_log!("ENGINE", "Backspace -> preedit={}자", self.preedit_cache.chars().count());
            if !self.commit_buffer.is_empty() {
                return InputResult::committed();
            }
            return InputResult::preedit_updated();
        }
        InputResult::not_consumed()
    }

    /// 한국어 모드 Space: 조합을 확정하고 공백을 낸다.
    fn korean_space(&mut self) -> InputResult {
        self.key_frame.boundary = true;
        self.finalize_chord_buffer();
        if self.korean_context.is_composing() {
            // 연타 쌍초성 하나만 조합 중이면(자판 명세·사용자 설정이 켠 경우) 낱자음 둘로 풀어 확정.
            if self.korean_context.unpack_lone_double() {
                let committed = self.korean_context.get_committed();
                self.commit_buffer.push_str(committed);
                self.korean_context.clear();
                self.preedit_cache.clear();
            } else {
                self.flush_preedit();
            }
        }
        self.commit_buffer.push(' ');
        InputResult::committed()
    }

    /// 한국어 모드에서 글자를 내는 키 하나를 처리한다. 인자는 [`Self::korean_key_char`] 가 준 두 글자다.
    fn korean_char_key(&mut self, c: char, place: char, modifier: ModifierState) -> InputResult {
        unim_log!("ENGINE", "문자 키");

        // 키패드 자판으로 조합하던 글은 본 자판 글자와 이어 붙이지 않고 확정한다.
        if self.korean_context.pad_composing() {
            self.flush_preedit();
        }

        // 룰 B (schema v2 `key_meta.context_alt`) — 한글 모드 + 팝업 비활성에서만.
        // 조건이 맞으면 `to` 자모로 정상 jamo 흐름에 진입하고, 불충족이면 fallback 리터럴 commit.
        // `to` 가 단일 자모가 아니면(해석 불가) 자판 키맵의 자모를 그대로 쓴다.
        let mut alt_jamo: Option<JamoEnum> = None;
        if matches!(self.input_category, InputCategory::Korean)
            && self.popup_state.is_none()
            && !self.candidate_mode.hanja
            && !self.candidate_mode.special_char
            && let Some(alt) = self.key_meta_map.get(&c).and_then(|m| m.context_alt.clone()) {
                if !self.context_condition_met(&alt.when) {
                    unim_log!("ENGINE", "key_meta.context_alt 불충족 → fallback commit");
                    self.flush_preedit();
                    self.commit_buffer.push_str(&alt.fallback);
                    return InputResult::committed();
                }
                let normal = self.keyboard_map.as_ref().and_then(|m| m.get(&c).copied());
                alt_jamo = super::resolve_context_alt_jamo(
                    &alt.to,
                    self.korean_context.get_composer_type(),
                    normal,
                );
            }

        // 갈마들이 (schema v5 `key_meta.galma`) — 조합 차례에 따라 모음·받침을 고른다.
        // 모아치기와는 명세에서 함께 쓸 수 없고, `context_alt` 와 한 글쇠에 같이 적을 수도 없다.
        if let Some(g) = self.key_meta_map.get(&c).and_then(|m| m.galma.as_ref()).filter(|g| !g.is_empty()) {
            let normal = self.keyboard_map.as_ref().and_then(|m| m.get(&c).copied());
            alt_jamo = self.korean_context.resolve_galma(g, normal);
        }
        // 키보드 맵에서 자모 찾기 (맵이 없으면 `context_alt` 자모도 쓰지 않는다)
        let mapped = self
            .keyboard_map
            .as_ref()
            .and_then(|m| alt_jamo.or_else(|| m.get(&c).copied()));
        match mapped {
            Some(jamo) => self.korean_jamo_key(c, jamo, modifier),
            None => self.korean_symbol_key(place),
        }
    }

    /// `key_meta.context_alt` 의 조건이 지금 조합 상태와 맞는가.
    fn context_condition_met(&mut self, when: &crate::keystroke::profile::ContextCondition) -> bool {
        use crate::keystroke::profile::ContextCondition as C;
        match when {
            C::Empty => !self.korean_context.is_composing(),
            C::Composing => self.korean_context.is_composing(),
            C::ChoseongOnly => self.korean_context.is_only_cho_filled(),
            C::JungseongOnly => self.korean_context.is_only_jung_filled(),
            C::ChoJungFilled => self.korean_context.is_cho_jung_filled(),
            C::JongseongFilled => self.korean_context.is_jong_filled(),
            C::LastIsCho => self.korean_context.last_jamo_is_cho(),
            C::LastIsJung => self.korean_context.last_jamo_is_jung(),
            C::LastIsJong => self.korean_context.last_jamo_is_jong(),
        }
    }

    /// 자판에 자모로 매핑된 키를 처리한다.
    fn korean_jamo_key(&mut self, c: char, jamo: JamoEnum, modifier: ModifierState) -> InputResult {
        unim_log!("ENGINE", "자모 매핑");

        // Special 자모는 비-한국어 문자이므로 별도 처리.
        // chord 버퍼가 활성 중이면 먼저 finalize 한다.
        if let JamoEnum::Special(special_char) = jamo {
            unim_log!("ENGINE", "Special 자모 처리");
            self.finalize_chord_buffer();
            self.flush_preedit();
            self.commit_buffer.push(special_char);
            return InputResult::committed();
        }

        // 일반 자모 — chord 경로 분기
        let mut jamo_meta = self
            .key_meta_map
            .get(&c)
            .map(super::super::keystroke::profile::schema::KeyMeta::to_jamo_meta)
            .unwrap_or_default();
        // 입력 이력: Shift 로 친 키(두벌식 윗줄 쌍자음 등)는 모음 끌어오기 대상이 아니다.
        if modifier.shift {
            jamo_meta.origin = crate::hangul::composer::JamoOrigin::Shifted;
        }

        if self.chord_buffer.is_active() {
            // chord 모드: 버퍼에 push → flush 여부 결정
            unim_log!("ENGINE", "chord push");
            // push 직전 preview 상태 capture (chord_buffer 내부에서 만료/MAX flush 시 리셋되므로)
            let preview = self.chord_preview_kind();
            let flushed = self.chord_buffer.push_jamo(jamo, jamo_meta);
            return self.after_chord_push(flushed, preview);
        }

        // chord OFF (window_ms=0) → 즉시 처리 (기존 동작 100% 동일)
        self.korean_context
            .process_jamo_with_meta(jamo, jamo_meta);
        let committed = self.korean_context.get_committed();
        unim_log!(
            "ENGINE",
            "context.committed={}자, context.preedit={}자",
            committed.chars().count(),
            self.korean_context.get_preedit().chars().count()
        );
        if !committed.is_empty() {
            self.commit_buffer.push_str(committed);
            self.korean_context.clear_committed();
            unim_log!(
                "ENGINE",
                "commit_buffer에 추가 후: {}자",
                self.commit_buffer.chars().count()
            );
        }
        self.update_preedit_cache();
        unim_log!(
            "ENGINE",
            "preedit_cache 업데이트 후: {}자",
            self.preedit_cache.chars().count()
        );
        if !self.commit_buffer.is_empty() {
            unim_log!("ENGINE", "-> InputResult::committed()");
            return InputResult::committed();
        }
        unim_log!("ENGINE", "-> InputResult::preedit_updated()");
        InputResult::preedit_updated()
    }

    /// 자모가 아닌 문자(기호 등)를 처리한다.
    fn korean_symbol_key(&mut self, c: char) -> InputResult {
        if self.chord_buffer.is_active() {
            // chord 모드: 비자모도 윈도우에 합류. Case C 가 되므로 preview 는 폐기되고 빈 preedit 이며,
            // 실제 commit 은 만료/finalize 시점에 apply_chord_entries 로 처리한다.
            unim_log!("ENGINE", "chord push_non_jamo");
            let preview = self.chord_preview_kind();
            let flushed = self.chord_buffer.push_non_jamo(c);
            return self.after_chord_push(flushed, preview);
        }
        // chord OFF: 기존 동작 유지 (즉시 commit)
        self.finalize_chord_buffer();
        self.flush_preedit();
        self.commit_buffer.push(c);
        InputResult::committed()
    }

    /// 지금 화면에 올라간 chord preview — `Some(atomic)`, 없으면 `None`.
    fn chord_preview_kind(&self) -> Option<bool> {
        self.chord_buffer
            .was_preview_injected()
            .then(|| self.chord_buffer.was_preview_atomic())
    }

    /// chord 버퍼에 키를 넣은 뒤: 만료·MAX 로 나온 이전 chord 를 적용하고 preview 를 다시 그린다.
    ///
    /// `preview` 는 push 직전의 [`Self::chord_preview_kind`].
    fn after_chord_push(
        &mut self,
        flushed: Option<ChordFlushResult>,
        preview: Option<bool>,
    ) -> InputResult {
        // 윈도우 내 누적(None)이면 현재 buffer 부분 결합 결과를 preedit 에 반영하기만 한다.
        let mut redraw = true;
        if let Some(entries) = flushed {
            unim_log!(
                "ENGINE",
                "chord 만료 flush {} 항목 (preview={:?})",
                entries.len(),
                preview
            );
            let new_chord_started = self.chord_buffer.has_pending();
            match preview {
                // 만료(expired) flush + 새 chord 1개 키. 직전 preview 의 컴포저 상태는 그대로 두고,
                // update_chord_preview 의 단일 키 경로가 결합(자모)·확정(비자모)하도록 위임한다
                // (사용자가 원하는 "가" 형성).
                Some(_) if new_chord_started => {}
                // MAX flush: buffer 가 비었고 entries 는 이전 + 현재 키 전체.
                // preview 흔적을 정확히 되돌린 뒤 전체 재적용.
                Some(atomic) => {
                    self.undo_chord_preview(atomic);
                    self.apply_chord_entries(&entries);
                }
                None => self.apply_chord_entries(&entries),
            }
            redraw = new_chord_started;
        }
        if redraw {
            self.update_chord_preview();
        }
        if self.commit_buffer.is_empty() {
            InputResult::preedit_updated()
        } else {
            InputResult::committed()
        }
    }

    /// 숫자패드로 영문 글자를 치는 중에 온 다른 키: 지우기는 그 글자를 지우고, 나머지는 글자를 먼저
    /// 확정한 뒤 평소대로 처리한다.
    fn english_pad_key(&mut self, keycode: KeyCode, modifier: ModifierState, config: &Config) -> InputResult {
        if keycode == KeyCode::Backspace {
            return self.korean_backspace();
        }
        self.flush_preedit();
        // 앞뒤 글은 방금 확정한 글자를 모른다. 한자 키가 낡은 글로 낱말을 찾지 않게 한다.
        self.note_surrounding_commit();
        // 조합 중이던 Esc 는 한글과 같이 앱으로 간다. 확정한 뒤 다시 보며 음성을 멈추지 않게 한다.
        let voice = std::mem::take(&mut self.voice.active);
        let r = self.press_key_inner(keycode, modifier, config);
        self.voice.active = voice;
        InputResult { preedit_changed: true, commit_changed: true, ..r }
    }

    /// 고른 영문 자판에서 이 글쇠가 내는 글자. 엔진에 아무것도 남기지 않는다.
    ///
    /// 비밀번호 칸처럼 친 글을 기억하면 안 되는 곳에서 호스트가 글자만 바꿀 때도 쓴다.
    #[must_use]
    pub fn english_key_char(&self, keycode: KeyCode, modifier: ModifierState) -> Option<char> {
        // CapsLock 은 알파벳을 내는 글쇠에만 적용한다. 글쇠 자리가 아니라 나오는 글자로 가려야
        // Dvorak·Colemak 에서도 맞다.
        let is_alpha = self
            .english_keymap
            .get_char(keycode, false)
            .is_some_and(|c| c.is_ascii_alphabetic());
        let shifted = modifier.shift ^ (is_alpha && modifier.caps_lock);
        self.english_keymap.get_char(keycode, shifted)
    }

    /// 영어 키 입력을 처리합니다.
    pub(super) fn process_english_key(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
    ) -> InputResult {
        // Space는 영문 키맵에 매핑돼 있지 않으므로 여기서 먼저 커밋한다.
        // 한국어 모드는 process_korean_key에서 동일하게 처리한다.
        //
        // 이전에는 Space를 not_consumed로 반환했는데, 영문 알파벳은 consumed=true/
        // commit='x' 경로를 타고 Space만 consumed=false가 돼서 GTK IM 모듈의 상태
        // 전환이 꼬여 gedit 등에서 공백이 간헐적으로 drop되는 회귀가 있었다.
        // GNOME 경로는 이미 Korean 모드에서 Space를 commit=' '로 받고 있었으므로,
        // 영문 모드에서도 같은 전략으로 통일한다.
        if keycode == KeyCode::Space {
            self.key_frame.boundary = true;
            self.commit_buffer.push(' ');
            return InputResult::committed();
        }
        // Enter·Tab·Esc 는 영문 키맵에 없어 아래에서 통과(not_consumed)하지만 낱말 경계다.
        if matches!(keycode, KeyCode::Enter | KeyCode::Tab | KeyCode::Escape) {
            self.key_frame.boundary = true;
        }

        let ch = self.english_key_char(keycode, modifier);

        if let Some(c) = ch {
            self.commit_buffer.push(c);
            return InputResult::committed();
        }

        InputResult::not_consumed()
    }

    /// Config 의 자동 영문 전환 트리거 이름을 `AutoEnglishTrigger` 로 파싱합니다.
    ///
    /// 표기 문법(접두사 기반):
    /// - `"key:<keyspec>"` — `Functional`. `<keyspec>` 은 `(mod+)* <Name>` 형태.
    ///   - `<Name>` 은 `KeyCode::from_name` 호환(대소문자 구분: `B`/`Escape`/`F1`),
    ///     `"Shift<Name>"` 융합형 허용 (예: `key:ShiftSemicolon`).
    ///   - modifier 토큰(`+` 구분): `ctrl`/`control`, `alt`, `super`/`win`/`meta`,
    ///     `shift`. ASCII 대소문자 무관, 순서 무관, 중복 멱등. 예: `key:Ctrl+B`,
    ///     `key:Ctrl+Shift+B`, `key:Alt+F1`, `key:Super+Space`, `key:shift+ctrl+B`.
    ///   - modifier(ctrl/alt/super)는 **정확 일치** 의미로 저장된다(등장 = 필수).
    /// - `"char:<문자>"` — `Character`. `<문자>` 의 첫 char 만 사용 (예: `char:/`).
    /// - 무접두사 (legacy) — 종전 규칙대로 `Functional` 로 흡수
    ///   (`Escape` / `Slash` / `ShiftSemicolon` 등 호환). '+' 조합 문법은 `key:`
    ///   접두사 전용이며, 무접두사 `"Ctrl+B"` 는 legacy `KeyCode` 이름이 아니므로 `None`.
    ///
    /// # Returns
    ///
    /// - `Some(AutoEnglishTrigger::Functional { … })`
    /// - `Some(AutoEnglishTrigger::Character(ch))`
    /// - `None` — 알 수 없는 이름 / 미지 modifier 토큰 / 빈 base / 빈 char
    pub(super) fn parse_trigger_key(name: &str) -> Option<AutoEnglishTrigger> {
        if let Some(rest) = name.strip_prefix("char:") {
            let ch = rest.chars().next()?;
            return Some(AutoEnglishTrigger::Character(ch));
        }

        if let Some(rest) = name.strip_prefix("key:") {
            return Self::parse_keyspec(rest);
        }

        // legacy: 접두사 없이 KeyCode 이름 또는 "Shift<Name>" 만 들어온 경우
        // → Functional 로 흡수해 100% 호환성 유지. modifier 전부 false.
        let (code, shift) = Self::parse_functional_name(name)?;
        Some(AutoEnglishTrigger::Functional {
            code,
            shift,
            ctrl: false,
            alt: false,
            super_key: false,
        })
    }

    /// 자동 영문 전환 트리거 표기(`auto_english.trigger_keys`)가 엔진에서 살아남는지 검증한다.
    ///
    /// 문법·수용 범위는 [`Self::parse_trigger_key`] 와 완전히 동일하다(단일 진실 공급원).
    /// 반환형 `AutoEnglishTrigger` 는 crate 내부 표현이라 노출하지 않고 bool 만 돌려준다 —
    /// 호출부(CLI·설정앱)가 필요로 하는 것은 "엔진이 이 표기를 받아들이는가" 뿐이다.
    ///
    /// ATF 핫키·전환키와 문법이 다르다: `key:` / `char:` 접두사 체계, `-` 대체 구분자
    /// 없음, `"Shift<Name>"` 융합형 허용, 단일 base 는 trim 하지 않음
    /// (`"key: Escape"` 는 `false`).
    ///
    /// `false` 면 `InputEngine::new` 의 `filter_map`(= `parse_auto_english_triggers`)이
    /// 그 표기를 버려 트리거가 죽으므로, 호출부(CLI `unim config set auto-english-keys`·
    /// 설정앱)는 저장 전에 이 함수로 검증해 경고를 띄워야 한다.
    #[must_use]
    pub fn is_valid_auto_english_key(spec: &str) -> bool {
        Self::parse_trigger_key(spec).is_some()
    }

    /// `key:` 접두사 뒤 keyspec(`(mod+)* <Name>`) 을 `Functional` 로 파싱한다.
    ///
    /// - `'+'` 가 없으면 단일 base 표기(legacy 와 동일 문법) — `parse_functional_name`
    ///   결과에 modifier 전부 false 를 붙여 반환한다. `key:Escape`/`key:ShiftSemicolon`
    ///   등 종전 `key:` 단일 표기의 파싱 결과가 바이트 동일하게 보존된다.
    ///   **trim 하지 않는다**: `key: Escape`(내부 공백) 같은 비정상 표기는 종전처럼
    ///   침묵 무시(`None`)된다 — 공백 관용은 `'+'` 조합 표기(아래) 전용이라, 단일
    ///   base 의 하위호환(비정상=무시)이 1비트도 변하지 않도록 유지한다.
    /// - `'+'` 가 있으면 마지막 토큰을 base(`parse_functional_name`)로, 앞 토큰들을
    ///   modifier 로 해석한다. 토큰별 공백은 trim(`key: Ctrl + B` 허용), modifier
    ///   이름은 ASCII 대소문자 무관·순서 무관·중복 멱등. `shift` 토큰이 있으면
    ///   base 의 shift 규칙을 덮어써 `Some(true)`(필수)로 만든다.
    /// - 미지 modifier 토큰, 빈 base(`key:Ctrl+`), 미지 base 는 `None`(침묵 무시).
    fn parse_keyspec(spec: &str) -> Option<AutoEnglishTrigger> {
        // '+' 없음 → 단일 base. legacy·종전 key: 단일 표기와 완전 동일 파싱.
        // trim 하지 않는다(하위호환): `key: Escape` 등 내부 공백 표기는 종전대로 None.
        if !spec.contains('+') {
            let (code, shift) = Self::parse_functional_name(spec)?;
            return Some(AutoEnglishTrigger::Functional {
                code,
                shift,
                ctrl: false,
                alt: false,
                super_key: false,
            });
        }

        let mut ctrl = false;
        let mut alt = false;
        let mut super_key = false;
        let mut shift_forced = false;

        // '+' 로 분할, 마지막 토큰 = base, 앞 토큰 = modifier.
        let mut tokens: Vec<&str> = spec.split('+').map(str::trim).collect();
        let base = tokens.pop()?; // split 결과는 항상 1개 이상 → pop 안전
        for tok in tokens {
            if tok.eq_ignore_ascii_case("ctrl") || tok.eq_ignore_ascii_case("control") {
                ctrl = true;
            } else if tok.eq_ignore_ascii_case("alt") {
                alt = true;
            } else if tok.eq_ignore_ascii_case("super")
                || tok.eq_ignore_ascii_case("win")
                || tok.eq_ignore_ascii_case("meta")
            {
                super_key = true;
            } else if tok.eq_ignore_ascii_case("shift") {
                shift_forced = true;
            } else {
                // 미지 modifier 토큰 → 현행 침묵 무시 정책.
                return None;
            }
        }

        // base 는 대소문자 구분(KeyCode::from_name) — `key:Ctrl+B` OK, `key:Ctrl+b` None.
        let (code, base_shift) = Self::parse_functional_name(base)?;
        let shift = if shift_forced { Some(true) } else { base_shift };

        Some(AutoEnglishTrigger::Functional {
            code,
            shift,
            ctrl,
            alt,
            super_key,
        })
    }

    /// Config 의 한/영 전환키(`toggle_keys`)·한자키(`hanja_keys`) 이름을 `KeyCode` 로 파싱한다.
    ///
    /// 판정은 `KeyCode::from_name` 정확 일치 하나뿐이다 — 엔진이 이 두 필드에 적용하는
    /// 규칙(`InputEngine::new` / `set_switch_keys` 의 `filter(|k| *k != KeyCode::Unknown)`)과
    /// 비트 단위로 동치다.
    ///
    /// # ATF 핫키(`parse_atf_hotkey`) 와의 차이 — 서로 바꿔 쓰면 안 된다
    ///
    /// - **조합 표기를 지원하지 않는다.** `"Shift+F9"`/`"Ctrl-Left"` 는 통째로 미지 이름
    ///   → `None`.
    /// - **수정자 키 자체가 유효하다.** 출하 기본값 `toggle_keys = ["Korean", "RightAlt"]`
    ///   이므로 `is_modifier()` 배제를 추가하면 기본 설정이 무효로 오탐된다.
    /// - **공백·별칭 불허, 대소문자 구분.** `" F9"`/`"hanja"`/`"Hangul"` 은 전부 `None`.
    ///
    /// `None` 이면 엔진이 그 이름을 조용히 버려 키가 죽으므로, CLI(`unim config set`)·
    /// 설정앱은 저장 전에 이 함수로 검증해 경고를 띄워야 한다(단일 진실 공급원).
    #[must_use]
    pub fn parse_switch_key(name: &str) -> Option<KeyCode> {
        let code = KeyCode::from_name(name);
        (code != KeyCode::Unknown).then_some(code)
    }

    /// Config 의 ATF 토글 단축키 표기를 `AtfHotkey` 로 파싱합니다.
    ///
    /// 표기 문법: `[수정자+]* <KeyName>` — `parse_keyspec`(자동 영문 전환의 `key:`
    /// 조합 문법)과 토큰 규칙을 일부러 일치시켰다.
    /// - modifier 토큰(`+` 구분): `ctrl`/`control`, `alt`, `super`/`win`/`meta`,
    ///   `shift`. ASCII 대소문자 무관, 순서 무관, 중복 멱등.
    ///   예: `Shift+F9`, `F10`, `Ctrl+Shift+F8`, `shift+ctrl+F8`.
    /// - 구분자는 `+` 가 정식이되, `+` 가 전혀 없는 표기에서는 `-` 를 대체
    ///   구분자로 허용한다(`Ctrl-Left` 관용 표기 수용). 혼용(`Ctrl+Shift-F8`)은
    ///   `+` 분할의 base(`Shift-F8`)가 미지 이름이 되어 종전대로 배제된다.
    /// - `<KeyName>` 은 `KeyCode::from_name` 호환(대소문자 구분: `F9`/`Escape`).
    ///   `auto_english` 와 달리 `"Shift<Name>"` 융합형은 **지원하지 않는다** —
    ///   ATF 핫키는 shift 를 `Shift+` 토큰으로만 표현해 문법을 하나로 유지한다.
    /// - modifier 는 네 개 모두 **정확 일치**(등장 = 필수, 미등장 = 금지)로 저장된다.
    ///   따라서 수정자 없는 기존 표기(`F10`)는 모든 수정자가 떼어진 경우에만 매칭 —
    ///   종전 `shortcut_combo` 가드 시절과 동작이 동일하다.
    /// - 수정자 키 자체(`RightAlt`/`LeftShift` 등)를 base 로 지정하면 `None` 이다.
    ///   `press_key` 의 `is_modifier()` 조기 반환 때문에 애초에 도달하지 않는
    ///   dead key 라, 목록 단계에서 배제해 소비 판정까지 일관되게 만든다.
    ///
    /// # 환경 제약
    ///
    /// - **Windows TSF/IMM32**: 조합 표기가 Linux 와 동일하게 동작한다 — test 단계
    ///   (`OnTestKeyDown`/`should_consume`)가 `is_atf_hotkey` 의 수정자 정확-일치로
    ///   조합을 소비해 `press_key` 매칭까지 도달시킨다. 조합의 맨 base 키는 소비되지
    ///   않아 원 기능(한자 등)이 보존된다.
    /// - **GTK3/4**: idle(조합 없음) 상태의 F 키는 IM 모듈을 거치지 않고 앱으로
    ///   직행하는 경로가 있어, 조합 여부와 무관하게 F 키 핫키가 불발할 수 있다.
    ///
    /// # Returns
    ///
    /// - `Some(AtfHotkey)`
    /// - `None` — 미지 modifier 토큰 / 미지·빈 base / 수정자 키 base
    ///
    /// CLI(`unim-cli config set`)·설정앱이 사용자 입력 표기를 저장 전에 검증하는
    /// 단일 진실 공급원이기도 하다. 반환값이 `None` 이면 그 표기는 엔진에서 조용히
    /// 버려지므로(핫키가 죽음) 호출부는 경고를 띄워야 한다.
    pub fn parse_atf_hotkey(spec: &str) -> Option<AtfHotkey> {
        let mut mods = ModifierState::default();

        // 구분자로 분할, 마지막 토큰 = base, 앞 토큰 = modifier.
        // 구분자가 없으면 tokens 는 비고 base 만 남는다 → 수정자 전부 false (legacy 동치).
        //
        // 구분자는 '+' 우선, '+' 가 전혀 없으면 '-' 폴백("Ctrl-Left" 관용 표기).
        // KeyCode 이름에는 '-' 가 없어(from_name 전수 확인) bare 이름("F8")의
        // '-' 분할은 무연산이고, 종전에 성공하던 표기는 전부 '+' 경로 그대로다.
        //
        // `parse_keyspec` 과 달리 단일 base 도 trim 한다. ATF 핫키는 `key:` 같은
        // 접두사 문법을 거치지 않는 raw 설정 문자열이고, 종전 파서
        // (`KeyCode::from_name`) 역시 공백을 허용하지 않아 `" F10"` 은 어차피
        // Unknown → 배제였다. trim 은 그 실패를 성공으로 바꿀 뿐 기존에 성공하던
        // 표기의 결과를 바꾸지 않으므로 하위호환에 영향이 없다.
        let sep = if spec.contains('+') { '+' } else { '-' };
        let mut tokens: Vec<&str> = spec.split(sep).map(str::trim).collect();
        let base = tokens.pop()?; // split 결과는 항상 1개 이상 → pop 안전
        for tok in tokens {
            if tok.eq_ignore_ascii_case("ctrl") || tok.eq_ignore_ascii_case("control") {
                mods.control = true;
            } else if tok.eq_ignore_ascii_case("alt") {
                mods.alt = true;
            } else if tok.eq_ignore_ascii_case("super")
                || tok.eq_ignore_ascii_case("win")
                || tok.eq_ignore_ascii_case("meta")
            {
                mods.super_key = true;
            } else if tok.eq_ignore_ascii_case("shift") {
                mods.shift = true;
            } else {
                // 미지 modifier 토큰 → 현행 침묵 무시 정책.
                return None;
            }
        }

        // base 는 대소문자 구분(KeyCode::from_name) — `Shift+F9` OK, `Shift+f9` None.
        let code = KeyCode::from_name(base);
        if code == KeyCode::Unknown || code.is_modifier() {
            return None;
        }

        Some(AtfHotkey { code, mods })
    }

    /// `key:` keyspec 의 base 토큰과 legacy 무접두사 분기가 공유하는 `KeyCode` 파서.
    ///
    /// `"Shift<Name>"` 는 Shift 필수, 문자 키(알파벳/숫자/기호)는 Shift 없을 때만,
    /// 제어 키(Escape/Tab/Enter/F*/Arrows …)는 Shift 무관으로 매핑한다.
    /// (Ctrl/Alt/Super 조합 해석은 상위 `parse_keyspec` 이 담당하며, 이 함수는
    /// base key 이름만 다룬다.)
    fn parse_functional_name(name: &str) -> Option<(KeyCode, Option<bool>)> {
        if let Some(stripped) = name.strip_prefix("Shift") {
            let code = KeyCode::from_name(stripped);
            if code == KeyCode::Unknown {
                return None;
            }
            return Some((code, Some(true)));
        }

        let code = KeyCode::from_name(name);
        if code == KeyCode::Unknown {
            return None;
        }

        // 문자 키(기호·숫자)는 Shift 없을 때만 매칭 (shift 조합은 `"Shift<Name>"` 로 지정).
        // 그 외 제어 키(Escape/Tab/Enter/F*/Arrows 등)는 Shift 무관.
        let shift_sensitive = matches!(
            code,
            KeyCode::A
                | KeyCode::B
                | KeyCode::C
                | KeyCode::D
                | KeyCode::E
                | KeyCode::F
                | KeyCode::G
                | KeyCode::H
                | KeyCode::I
                | KeyCode::J
                | KeyCode::K
                | KeyCode::L
                | KeyCode::M
                | KeyCode::N
                | KeyCode::O
                | KeyCode::P
                | KeyCode::Q
                | KeyCode::R
                | KeyCode::S
                | KeyCode::T
                | KeyCode::U
                | KeyCode::V
                | KeyCode::W
                | KeyCode::X
                | KeyCode::Y
                | KeyCode::Z
                | KeyCode::Num0
                | KeyCode::Num1
                | KeyCode::Num2
                | KeyCode::Num3
                | KeyCode::Num4
                | KeyCode::Num5
                | KeyCode::Num6
                | KeyCode::Num7
                | KeyCode::Num8
                | KeyCode::Num9
                | KeyCode::Minus
                | KeyCode::Equal
                | KeyCode::BracketLeft
                | KeyCode::BracketRight
                | KeyCode::Backslash
                | KeyCode::Semicolon
                | KeyCode::Quote
                | KeyCode::Backquote
                | KeyCode::Comma
                | KeyCode::Period
                | KeyCode::Slash
                | KeyCode::Space
        );

        Some((code, if shift_sensitive { Some(false) } else { None }))
    }

    /// 이 키 입력에 매칭되는 자동 영문 트리거가 있으면 그 트리거를 반환.
    ///
    /// 활성화 + 한글 모드에서만 평가. 두 호출 지점에서 재사용된다: (1) `press_key()`
    /// 상위 단축키 가드 — Ctrl/Alt/Super 조합 트리거용, (2) `process_korean_key()` —
    /// 비조합 트리거용. modifier 정확-일치 덕에 각 트리거는 자기 지점에서만 매칭한다.
    ///
    /// - `Functional { code, shift, ctrl, alt, super_key }` — `code == keycode`
    ///   + Ctrl/Alt/Super 정확 일치 + shift 조건. 조합 트리거는 char 가드를 우회.
    /// - `Character(ch)` — 키맵 거친 산출 char 비교(Ctrl/Alt/Super 조합 시 미매칭).
    ///   한국어 자판이 비-QWERTY
    ///   (예: 세벌식390) 인 경우엔 `KeyboardMap` 의 `Special(ch)` 매핑까지 확인하여
    ///   해당 자판에서 산출되는 실제 문자(`'/'` 등) 와 비교한다.
    pub(super) fn match_auto_english_trigger(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
    ) -> Option<AutoEnglishTrigger> {
        if !self.auto_english_enabled {
            return None;
        }
        if self.input_category != InputCategory::Korean {
            return None;
        }
        // produces_char_in_korean 은 (&mut self) 라 트리거 iter 클로저 안에서 호출 불가 —
        // 결과는 (keycode, shift) 에 결정적이므로 미리 한 번 계산해 둔다.
        let produced_char = self.produces_char_in_korean(keycode, modifier.shift);
        self.auto_english_triggers
            .iter()
            .find(|t| match t {
                AutoEnglishTrigger::Functional {
                    code,
                    shift,
                    ctrl,
                    alt,
                    super_key,
                } => {
                    *code == keycode
                        // Ctrl/Alt/Super 정확 일치. legacy·비조합 트리거는 세 값이 전부
                        // false 이므로, modifier 가 전부 false 인 비조합 press flow 지점
                        // (process_korean_key)에서 종전 비교와 완전 동치다. 조합 트리거
                        // (`key:Ctrl+B`)는 press_key 상위 가드 경로에서만 여기 도달한다.
                        && *ctrl == modifier.control
                        && *alt == modifier.alt
                        && *super_key == modifier.super_key
                        && match shift {
                            None => true,
                            Some(required) => *required == modifier.shift,
                        }
                        // 문자 키 char 가드 — 단, modifier 조합 트리거는 우회한다.
                        // 비조합 문자 키(`/`/`:` 등)는 한국어 모드에서 실제 char 가
                        // 산출될 때만 트리거한다. `produces_char_in_korean` 이 None 이면
                        // 자모 경로(예: 세벌식390 `slash_context_alt` 의 ㅗ) 가 활성이므로
                        // Functional 트리거를 양보하고 자모 흐름을 타게 한다. 제어 키
                        // (Escape/Tab 등)는 `is_character_key()=false` 라 우회한다.
                        // Ctrl/Alt/Super 조합 트리거(`key:Ctrl+B`)는 base 가 한글 자모
                        // (두벌식 B=ㅠ 등)여도 발동해야 하므로 char 가드를 건너뛴다.
                        && (*ctrl
                            || *alt
                            || *super_key
                            || !keycode.is_character_key()
                            || produced_char.is_some())
                }
                // Character 는 비조합 전용. Ctrl/Alt/Super 가 눌린 조합에서는 매칭하지
                // 않아, 가드 경로에서 `char:/` 가 `Ctrl+/` 에 새로 발동하는 오동작을
                // 차단한다. 비조합 press flow 지점에선 세 값이 항상 false 라 무변화.
                AutoEnglishTrigger::Character(ch) => {
                    !modifier.control
                        && !modifier.alt
                        && !modifier.super_key
                        && produced_char == Some(*ch)
                }
            })
            .copied()
    }

    /// 한국어 모드에서 `(keycode, shift)` 가 어떤 char 를 산출할지 계산한다.
    ///
    /// 산출 경로:
    /// 1. `korean_key_char` 로 자모를 찾을 char 와 QWERTY 자리의 char 를 얻는다 (e.g. `'G'`).
    /// 2. `key_meta.context_alt` 가 있으면 현재 preedit 상태로 분기 평가.
    ///    - 조건 충족(jamo 경로 활성) → `None` (자모 산출 예정).
    ///    - 조건 불충족(fallback 경로) → `Some(fallback 첫 char)` (e.g. 세벌식390 `/`).
    /// 3. `KoreanLayout` 의 `keyboard_map` 에서 영문 char 를 lookup. `key_meta.galma` 가 있으면 지금 조합
    ///    상태에서 실제로 낼 자모로 본다.
    ///    - `Some(JamoEnum::Special(ch))` 면 그 자판이 의도한 비-자모 char.
    ///    - `Some(JamoEnum::Cho/Jung/Jong)` 면 한글 자모이므로 char 산출 없음 → `None`.
    ///    - 매핑이 없으면(두벌식의 숫자·기호) QWERTY 자리의 char.
    fn produces_char_in_korean(&mut self, keycode: KeyCode, shift: bool) -> Option<char> {
        let (en_ch, place) = self.korean_key_char(keycode, shift)?;

        // key_meta.context_alt 가 있으면 process_korean_key 의 룰 B 분기와 동일하게 평가.
        // 한글 모드에서 fallback 경로를 타는 키(예: 세벌식390 의 빈 preedit `/`)는
        // 사용자에게 실제로 char 가 commit 되므로 자동 영문 트리거 후보가 되어야 한다.
        if let Some(meta) = self.key_meta_map.get(&en_ch)
            && let Some(alt) = meta.context_alt.as_ref() {
                use crate::keystroke::profile::ContextCondition as C;
                let cond_ok = match alt.when {
                    C::Empty => !self.korean_context.is_composing(),
                    C::Composing => self.korean_context.is_composing(),
                    C::ChoseongOnly => self.korean_context.is_only_cho_filled(),
                    C::JungseongOnly => self.korean_context.is_only_jung_filled(),
                    C::ChoJungFilled => self.korean_context.is_cho_jung_filled(),
                    C::JongseongFilled => self.korean_context.is_jong_filled(),
                    C::LastIsCho => self.korean_context.last_jamo_is_cho(),
                    C::LastIsJung => self.korean_context.last_jamo_is_jung(),
                    C::LastIsJong => self.korean_context.last_jamo_is_jong(),
                };
                return if cond_ok {
                    None
                } else {
                    alt.fallback.chars().next()
                };
            }

        let Some(ref kmap) = self.keyboard_map else {
            return Some(place);
        };
        let normal = kmap.get(&en_ch).copied();
        let jamo = match self.key_meta_map.get(&en_ch).and_then(|m| m.galma.as_ref()).filter(|g| !g.is_empty()) {
            Some(g) => self.korean_context.resolve_galma(g, normal),
            None => normal,
        };
        match jamo {
            Some(JamoEnum::Special(c)) => Some(c),
            Some(_) => None, // 자모로 매핑됨 → char 산출 아님
            None => Some(place),
        }
    }


    /// preedit 캐시를 업데이트합니다.
    ///
    /// 단어 모드(`accumulate_word`)에서는 누적된 단어 전체(`word_buffer` + 현재 음절)를
    /// 표시해야 하므로 `get_preedit_display()` 를 사용한다. syllable 모드는
    /// `word_buffer` 가 항상 비어 있어 display == preedit 이라 동작 무변경.
    pub(super) fn update_preedit_cache(&mut self) {
        self.preedit_cache = self.korean_context.get_preedit_display();
    }

    /// 한글 컨텍스트가 조합 중에 확정한 글을 `commit_buffer` 로 옮깁니다.
    pub(super) fn take_context_committed(&mut self) {
        let committed = self.korean_context.get_committed();
        if !committed.is_empty() {
            self.commit_buffer.push_str(committed);
            self.korean_context.clear_committed();
        }
    }

    /// preedit을 `commit_buffer로` 플러시합니다.
    pub(super) fn flush_preedit(&mut self) {
        if self.korean_context.is_composing() {
            self.korean_context.commit();
            let committed = self.korean_context.get_committed();
            self.commit_buffer.push_str(committed);
            self.korean_context.clear();
            self.preedit_cache.clear();
        }
    }

    /// chord 버퍼의 현재 부분 결합 결과를 preedit 에 미리 inject 한다.
    ///
    /// chord 진행 중에도 화면에는 결합 진행 상황이 즉시 보이도록 하기 위한 핵심 경로다.
    /// `chord_buffer.push_*` 가 `None` (윈도우 내 누적) 을 반환했을 때 호출되며, 만료된
    /// 이전 chord 의 잔여 처리 직후 새 chord 의 첫 키에 대해서도 호출된다.
    ///
    /// ## 단일 키 vs 다중 키 분기 (Atomic Window Principle 의 preview 변형)
    /// - **단일 키 (len == 1)** — sequential 풀어쓰기 경로. `process_jamo_with_meta` 로
    ///   기존 컴포저 상태(직전 preedit) 와 결합 시도. ㄱ 단독 chord 후 ㅏ 단독 chord 가
    ///   들어와도 일반 한글 조합과 동일하게 "가" 로 합쳐진다. `preview_is_atomic = false`.
    /// - **다중 키 (len >= 2)** — atomic 모아쓰기 경로. `compose_chord` + `inject_chord_syllable`.
    ///   `preview_is_atomic = true`.
    ///
    /// ## 다중 키 진입 시 직전 preview 처리
    /// - 직전이 atomic preview 였다면 `inject_chord_syllable` 자체가 큐를 비우고 재구성하므로
    ///   추가 정리 불필요 (mid-chord 갱신).
    /// - 직전이 sequential preview 였다면 `process_jamo_with_meta` 가 컴포저에 자모 1개를
    ///   추가한 상태이므로 `pop_last_jamo` 로 그 자모를 되돌린 뒤 `flush_preedit` 으로
    ///   직전 음절을 commit, 그 후 atomic chord 를 inject.
    /// - 직전 preview 없음(첫 atomic) — `flush_preedit` 으로 무관한 직전 조합을 commit 후 inject.
    ///
    /// ## Case B/C (다중 키 결합 실패 또는 비자모 포함)
    /// 직전 preview 가 atomic 이었다면 `clear_composing` 으로 폐기. sequential 이었다면
    /// `pop_last_jamo` 로 1개 자모만 되돌리고 prior 상태 유지. 만료(idle) 시
    /// `apply_chord_entries` 가 fallback/비자모를 처리한다.
    ///
    /// idle / force flush 시 `preview_injected == true` 이면 호출자는 `apply_chord_entries`
    /// 를 다시 호출하지 않아 동일 음절 중복 commit 을 막는다.
    pub(super) fn update_chord_preview(&mut self) {
        let entries: Vec<crate::input_engine::chord_compose::ChordEntry> =
            self.chord_buffer.peek_entries().to_vec();
        if entries.is_empty() {
            self.update_preedit_cache();
            return;
        }

        let was_preview_active = self.chord_buffer.was_preview_injected();
        let was_atomic = self.chord_buffer.was_preview_atomic();

        if entries.len() == 1 {
            // 단일 키 chord — sequential 결합 경로.
            // 직전 컴포저 상태(이전 chord 결과 또는 sequential 누적)와 그대로 결합.
            // 새 chord 의 첫 키이므로 직전 chord 의 병합 기준은 더 쓰지 않는다.
            self.chord_merge_base = None;
            let entry = &entries[0];
            match entry.kind {
                ChordEntryKind::Jamo(jamo) => {
                    // 이 키가 앞 자모와 결합하면(양방향 역순 결합 등) 큐의 마지막 자모가 결합 자모로
                    // 바뀌어 pop 으로는 되돌릴 수 없다 — 키 전 음절을 기억해 두고 되돌릴 때 복원한다.
                    let pre = self.korean_context.chord_base_parts();
                    self.korean_context.process_jamo_with_meta(jamo, entry.meta);
                    let committed = self.korean_context.get_committed();
                    if committed.is_empty() {
                        self.chord_merge_base = pre;
                    } else {
                        self.commit_buffer.push_str(committed);
                        self.korean_context.clear_committed();
                    }
                    self.chord_buffer.mark_preview_injected(true);
                    self.chord_buffer.mark_preview_atomic(false);
                }
                ChordEntryKind::NonJamo(c) => {
                    // 단일 비자모 — 직전 조합 commit + 자체 commit (preview 없음).
                    self.flush_preedit();
                    self.commit_buffer.push(c);
                    self.chord_buffer.mark_preview_injected(false);
                    self.chord_buffer.mark_preview_atomic(false);
                }
            }
        } else {
            // 다중 키 chord — atomic 모아쓰기 경로.
            let combined_jamo = self.korean_context.get_combined_jamo();
            let result = compose_chord(&entries, combined_jamo);
            let reducible = result.inject_to_preedit && result.non_jamos.is_empty();

            // 1) 직전 preview 를 되돌려 composer 를 이 chord 시작 전 상태로 맞춘다.
            if was_preview_active {
                self.undo_chord_preview(was_atomic);
            }
            // 2) 앞 음절과 병합 / 단독 주입 / (B·C) 만료 때 처리.
            let injected = reducible && self.chord_inject_atomic(&result);
            self.chord_buffer.mark_preview_injected(injected);
            self.chord_buffer.mark_preview_atomic(injected);
        }

        self.update_preedit_cache();
    }

    /// 직전 chord preview 를 되돌린다.
    /// - atomic preview: composer 를 비우고, 앞 음절과 병합돼 있었다면 그 음절을 복원.
    /// - sequential preview: 키 전 음절을 기억했으면 복원, 아니면(빈 조합에서 시작했거나 그 키가
    ///   앞 글자를 확정시킨 경우) 마지막으로 더한 자모 1개만 되돌림.
    pub(super) fn undo_chord_preview(&mut self, was_atomic: bool) {
        if was_atomic {
            self.korean_context.clear_composing();
            if let Some((c, j, o, order)) = self.chord_merge_base.take() {
                self.korean_context.inject_chord_syllable(c, j, o, order);
            }
        } else if let Some((c, j, o, order)) = self.chord_merge_base.take() {
            // 단일 키 preview 전 음절 복원 (pop 은 결합 자모를 통째로 지운다).
            self.korean_context.clear_composing();
            self.korean_context.inject_chord_syllable(c, j, o, order);
        } else {
            self.korean_context.pop_last_jamo();
        }
    }

    /// 축약에 성공한(비자모 없는) chord 를 주입한다. composer 는 chord 시작 전 상태여야 한다.
    ///
    /// 앞 음절에 합칠 수 있으면 합쳐서(병합 기준 보관), 그렇지 않고 혼자 음절이 되면 앞 조합을
    /// 확정한 뒤 단독으로 주입한다. 둘 다 아니면(예: 초성+종성뿐) 아무것도 하지 않고 `false`
    /// — 호출자가 만료 때 풀어쓰기로 처리한다.
    pub(super) fn chord_inject_atomic(&mut self, result: &ChordResult) -> bool {
        self.chord_merge_base = None;
        if let Some(base) = self.korean_context.chord_base_parts()
            && let Some((c, j, o)) = chord_merge(&base, result.cho, result.jung, result.jong) {
                let mut order = base.3.clone();
                order.extend(result.input_order_jamos.iter().copied());
                self.korean_context.clear_composing();
                self.korean_context.inject_chord_syllable(c, j, o, order);
                self.chord_merge_base = Some(base);
                return true;
            }
        if !chord_syllable_valid(result) {
            return false;
        }
        self.flush_preedit();
        self.korean_context.inject_chord_syllable(
            result.cho,
            result.jung,
            result.jong,
            result.input_order_jamos.clone(),
        );
        true
    }

    /// chord 버퍼를 강제 비우고, preview 가 이미 inject 된 상태면 중복 처리 회피.
    ///
    /// `apply_chord_entries` 를 직접 호출하면 Case A 의 `flush_preedit + inject_chord_syllable`
    /// 가 preview 와 중복되어 동일 음절이 commit 에 두 번 들어간다. 이 헬퍼는 그 함정을
    /// 모든 호출자(Backspace/Enter/Tab/Space/Hanja/Special/비-문자키 등)에서 차단한다.
    pub(super) fn finalize_chord_buffer(&mut self) {
        let preview_was_injected = self.chord_buffer.was_preview_injected();
        let Some(entries) = self.chord_buffer.force_flush() else {
            return;
        };
        self.chord_merge_base = None;
        if !preview_was_injected {
            self.apply_chord_entries(&entries);
        }
        // preview_injected == true: korean_context 가 이미 chord 음절을 들고 있음.
        // entries 는 폐기 — 호출자는 이후 flush_preedit / process_backspace 등으로 마무리.
    }

    /// chord 버퍼에서 꺼낸 항목 목록을 compositor에 적용한다 (Phase 3 — `chord_compose` 통합).
    ///
    /// ## 분기 원칙 (Atomic Window Principle)
    /// - 1키: 풀어쓰기 경로 — `process_jamo_with_meta` / `NonJamo` 즉시 commit.
    ///   composer 의 inline retry 블록이 시간차 자모 결합 처리.
    /// - 2+키: 모아쓰기 경로 — `compose_chord()` 로 영역별 결합 후 `apply_chord_result()`.
    ///
    /// `commit_buffer` 갱신 포함. `preedit_cache` 갱신은 **호출자가** 필요 시 수행.
    pub(super) fn apply_chord_entries(&mut self, entries: &[ChordEntry]) {
        if entries.is_empty() {
            return;
        }

        if entries.len() == 1 {
            // ── 1키 분기: 풀어쓰기 (기존 직렬 경로, retry 블록 활성)
            let entry = &entries[0];
            match entry.kind {
                ChordEntryKind::Jamo(jamo) => {
                    self.korean_context.process_jamo_with_meta(jamo, entry.meta);
                    let committed = self.korean_context.get_committed();
                    if !committed.is_empty() {
                        self.commit_buffer.push_str(committed);
                        self.korean_context.clear_committed();
                    }
                }
                ChordEntryKind::NonJamo(c) => {
                    self.flush_preedit();
                    self.commit_buffer.push(c);
                }
            }
        } else {
            // ── 2+키 분기: 모아쓰기 (chord_compose 경로)
            let combined_jamo = self.korean_context.get_combined_jamo();
            let result = compose_chord(entries, combined_jamo);
            // Case B (모아쓰기 실패 + 비자모 없음): fallback commit 대신 sequential push
            // → composer inline retry 가 시간차 결합 시도, 결과는 preedit 으로 유지.
            // (사용자 결정: chord_window 만료 = preedit 갱신만, commit 안 함.
            //  단 Case A 는 inject_chord_syllable, Case C 는 비자모 강제 종결 그대로.)
            let reducible = result.inject_to_preedit && result.non_jamos.is_empty();
            if reducible && self.chord_inject_atomic(&result) {
                // 병합 또는 단독 주입 완료.
            } else if result.non_jamos.is_empty() {
                // Case B (축약 실패, 또는 축약은 됐지만 혼자 음절이 못 되는 초성+종성 등):
                let mut sorted = entries.to_vec();
                sorted.sort_by_key(|e| e.input_order);
                for entry in &sorted {
                    if let ChordEntryKind::Jamo(jamo) = entry.kind {
                        self.korean_context.process_jamo_with_meta(jamo, entry.meta);
                        let committed = self.korean_context.get_committed();
                        if !committed.is_empty() {
                            self.commit_buffer.push_str(committed);
                            self.korean_context.clear_committed();
                        }
                    }
                }
            } else {
                self.apply_chord_result(result);
            }
        }

        self.update_preedit_cache();
    }

    /// `chord_compose` 결과를 통일 원칙 표에 따라 엔진 상태에 적용한다.
    ///
    /// | 케이스 | 처리 |
    /// |---|---|
    /// | inject_to_preedit=true, non_jamos 비어있음 | preedit inject (inject_chord_syllable) |
    /// | inject_to_preedit=false, non_jamos 비어있음 | fallback_jamos commit |
    /// | non_jamos 있음 | 자모 부분 처리 후 non_jamos commit |
    fn apply_chord_result(&mut self, result: ChordResult) {
        if result.inject_to_preedit && result.non_jamos.is_empty() {
            // Case A: 전 영역 reduce 성공 + 비자모 없음 → preedit inject
            // 호출 전 기존 preedit 확정 (flush_preedit 는 composing 시에만 동작)
            self.flush_preedit();
            self.korean_context.inject_chord_syllable(
                result.cho,
                result.jung,
                result.jong,
                result.input_order_jamos,
            );
            // inject 후 committed 에 새로 들어간 것은 없음 (preedit 상태로 유지)
        } else if result.non_jamos.is_empty() {
            // Case B: 자모 결합 실패 + 비자모 없음 → 호환자모 commit
            self.flush_preedit();
            for c in &result.fallback_jamos {
                self.commit_buffer.push(*c);
            }
        } else {
            // Case C: 비자모 포함 → 자모 부분 처리 후 비자모 commit
            self.flush_preedit();
            if result.inject_to_preedit && chord_syllable_valid(&result) {
                // 자모 결합 성공 — syllable 을 inject 한 뒤 즉시 flush (commit 로 변환).
                // Case C 는 즉시 commit 되므로 input_order 추적 불필요 (빈 Vec 전달).
                self.korean_context.inject_chord_syllable(
                    result.cho,
                    result.jung,
                    result.jong,
                    Vec::new(),
                );
                self.flush_preedit();
            } else if !result.fallback_jamos.is_empty() {
                // 자모 결합 실패 — 호환자모 commit
                for c in &result.fallback_jamos {
                    self.commit_buffer.push(*c);
                }
            } else {
                // 영역 축약은 됐지만 음절이 못 됨(초성+종성 등) — fallback 이 비어 있으므로
                // 입력 순서대로 호환자모를 낸다(자모 유실 방지).
                for j in &result.input_order_jamos {
                    if let Some(c) = compat_char(*j) {
                        self.commit_buffer.push(c);
                    }
                }
            }
            // 비자모 commit (입력 순서 보존)
            for c in &result.non_jamos {
                self.commit_buffer.push(*c);
            }
        }
    }

    /// 입력 카테고리를 토글합니다.
    pub(super) fn toggle_input_category(&mut self) {
        // chord 버퍼 남은 자모 finalize 후 조합 커밋 (preview 이미 반영 시 중복 commit 회피)
        self.finalize_chord_buffer();
        self.flush_preedit();

        self.input_category = match self.input_category {
            InputCategory::Korean => InputCategory::English,
            InputCategory::English => InputCategory::Korean,
        };

        // 상태 파일 업데이트
        self.update_status_file();
    }

    /// 상태 파일을 업데이트합니다.
    pub(super) fn update_status_file(&self) {
        let status_category = match self.input_category {
            InputCategory::Korean => crate::status::InputCategory::Korean,
            InputCategory::English => crate::status::InputCategory::English,
        };
        // 오류 발생 시 무시 (로깅은 하지 않음 - 성능을 위해)
        let _ = crate::status::set_status(status_category);
    }
}
