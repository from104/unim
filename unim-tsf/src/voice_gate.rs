//! 음성 입력(Windows) TSF 쪽 **플랫폼 중립 순수 판정** — Linux 에서도 `cargo test -p unim-tsf` 로 검증한다.
//!
//! - [`commit_gate`]: 받아쓴 글을 문서에 넣기 전 게이트 순서(문맥 없음 → 낡음 → 비밀번호).
//! - [`interrupt_hint`]: 엔진이 먹지 않고 앱으로 보낸 키를 "음성 멈춤" 힌트(keysym·X11 상태)로 푼다.
//!   코어 `voice_interrupt_key`(press_key 분류)와 같은 규칙이다.

use unim::keycode::{KeyCode, ModifierState};

/// 커밋 게이트 판정 결과. 위에서부터 먼저 걸리는 쪽이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitGate {
    /// 통과 — 조합 확정 → 띄어쓰기 → 삽입으로 간다.
    Pass,
    /// 포커스 문서/컨텍스트가 없다.
    NoContext,
    /// 허브가 알던 포커스 문서가 아니다(포커스가 옮겨 갔다).
    Stale,
    /// 비밀번호·PIN 칸.
    Password,
}

impl CommitGate {
    /// `commit_ack.reason` 문자열(`voice_wire::reason::*` 와 같은 값). 통과면 빈 문자열.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            CommitGate::Pass => "",
            CommitGate::NoContext => "no_context",
            CommitGate::Stale => "stale",
            CommitGate::Password => "password",
        }
    }
}

/// 게이트 순서: 문맥 없음 → 낡음 → 비밀번호. (조합 확정은 이 뒤, 비밀번호 칸을 건드리지 않기 위해)
#[must_use]
pub fn commit_gate(has_context: bool, focus_moved: bool, is_password: bool) -> CommitGate {
    if !has_context {
        CommitGate::NoContext
    } else if focus_moved {
        CommitGate::Stale
    } else if is_password {
        CommitGate::Password
    } else {
        CommitGate::Pass
    }
}

/// 듣는 중 Esc 를 엔진이 소비하도록 `OnTestKeyDown` 이 먹어야 하는 키인지.
///
/// 엔진 `try_voice_stop` 과 같은 전제(수정자 전무·조합 아님·팝업 아님)를 호출부가 미리 걸러 준다.
#[must_use]
pub fn voice_stop_key(active: bool, keycode: KeyCode, m: ModifierState) -> bool {
    active && keycode == KeyCode::Escape && !m.shift && !m.control && !m.alt && !m.super_key
}

/// 앱으로 간 키가 "멈춤" 키면 엔진 `surrounding_hint(KEY, keyval, state)` 인자를 돌려준다.
///
/// 멈춤: 글자·숫자·기호·Space·Backspace/Delete·Enter·Tab·화살표·Home/End·PgUp/PgDn 과 Ctrl/Alt/Super 조합.
/// 무시: 수정자 단독·한/영·한자·Unknown, 조합 없는 Esc·CapsLock·Insert·F1~F12.
#[must_use]
pub fn interrupt_hint(keycode: KeyCode, m: ModifierState) -> Option<(u32, u32)> {
    if keycode.is_modifier()
        || matches!(keycode, KeyCode::Korean | KeyCode::Hanja | KeyCode::Unknown)
    {
        return None;
    }
    let combo = m.control || m.alt || m.super_key;
    if !combo
        && matches!(
            keycode,
            KeyCode::Escape
                | KeyCode::CapsLock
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
    {
        return None;
    }
    let keyval = match keycode {
        KeyCode::Backspace => 0xff08,
        KeyCode::Tab => 0xff09,
        KeyCode::Enter => 0xff0d,
        KeyCode::Home => 0xff50,
        KeyCode::Left => 0xff51,
        KeyCode::Up => 0xff52,
        KeyCode::Right => 0xff53,
        KeyCode::Down => 0xff54,
        KeyCode::PageUp => 0xff55,
        KeyCode::PageDown => 0xff56,
        KeyCode::End => 0xff57,
        KeyCode::Delete => 0xffff,
        KeyCode::Space => 0x20,
        // 글자·숫자·기호 등 — 엔진은 "인쇄 가능"만 보므로 대표값이면 된다.
        _ => 0x61,
    };
    let mut state = 0u32;
    if m.shift {
        state |= 1 << 0;
    }
    if m.control {
        state |= 1 << 2;
    }
    if m.alt {
        state |= 1 << 3;
    }
    if m.super_key {
        state |= 1 << 6;
    }
    Some((keyval, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods() -> ModifierState {
        ModifierState::new()
    }

    #[test]
    fn gate_order_is_context_then_stale_then_password() {
        assert_eq!(commit_gate(false, true, true), CommitGate::NoContext);
        assert_eq!(commit_gate(true, true, true), CommitGate::Stale);
        assert_eq!(commit_gate(true, false, true), CommitGate::Password);
        assert_eq!(commit_gate(true, false, false), CommitGate::Pass);
        assert_eq!(CommitGate::Pass.reason(), "");
        assert_eq!(CommitGate::NoContext.reason(), "no_context");
        assert_eq!(CommitGate::Stale.reason(), "stale");
        assert_eq!(CommitGate::Password.reason(), "password");
    }

    #[test]
    fn esc_stop_needs_active_and_no_modifier() {
        assert!(voice_stop_key(true, KeyCode::Escape, mods()));
        assert!(!voice_stop_key(false, KeyCode::Escape, mods()));
        assert!(!voice_stop_key(true, KeyCode::A, mods()));
        let mut m = mods();
        m.shift = true;
        assert!(!voice_stop_key(true, KeyCode::Escape, m));
    }

    #[test]
    fn interrupt_keys_match_core_classification() {
        // 본문·커서 키는 멈춤.
        assert_eq!(
            interrupt_hint(KeyCode::Backspace, mods()),
            Some((0xff08, 0))
        );
        assert_eq!(interrupt_hint(KeyCode::Left, mods()), Some((0xff51, 0)));
        assert_eq!(interrupt_hint(KeyCode::Space, mods()), Some((0x20, 0)));
        assert!(interrupt_hint(KeyCode::A, mods()).is_some());
        // 수정자 단독·한/영·한자·Esc·F 키는 무시.
        assert_eq!(interrupt_hint(KeyCode::LeftShift, mods()), None);
        assert_eq!(interrupt_hint(KeyCode::Korean, mods()), None);
        assert_eq!(interrupt_hint(KeyCode::Hanja, mods()), None);
        assert_eq!(interrupt_hint(KeyCode::Escape, mods()), None);
        assert_eq!(interrupt_hint(KeyCode::F5, mods()), None);
        assert_eq!(interrupt_hint(KeyCode::CapsLock, mods()), None);
        // Ctrl 조합은 Esc·F 키도 멈춤, 상태 비트가 실린다.
        let mut m = mods();
        m.control = true;
        assert_eq!(interrupt_hint(KeyCode::F5, m), Some((0x61, 1 << 2)));
        assert!(interrupt_hint(KeyCode::Escape, m).is_some());
        // 수정자 키 자체는 조합이어도 무시.
        assert_eq!(interrupt_hint(KeyCode::LeftControl, m), None);
    }

    #[test]
    fn hint_is_accepted_by_core_engine() {
        // 코어 엔진이 이 힌트로 실제 interrupt 를 세우는지(분류 일치 확인).
        let config = unim::config::Config::default();
        let mut engine = unim::input_engine::InputEngine::new(&config);
        engine.set_voice_hotkeys(&config);
        engine.clear_voice_hotkeys();
        for (kc, expect) in [
            (KeyCode::Backspace, true),
            (KeyCode::A, true),
            (KeyCode::Escape, false),
            (KeyCode::F5, false),
        ] {
            engine.set_voice_active(true);
            if let Some((k, s)) = interrupt_hint(kc, mods()) {
                engine.surrounding_hint(unim::input_engine::SURROUNDING_HINT_KEY, k, s);
            }
            assert_eq!(engine.take_voice_interrupt(), expect, "{kc:?}");
        }
    }
}
