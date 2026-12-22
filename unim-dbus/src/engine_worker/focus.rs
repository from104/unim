//! 포커스 이동 — 음성 중단 유예, 앱별 모드, 입력 칸 목적

use std::collections::HashMap;
use std::thread;
use std::time::Duration;
use unim::auto_typefix::KeystrokeBuffer;
use unim::config::Config;
use unim::input_engine::InputEngine;
use unim::unim_log;
use super::atf_undo::{RecentCorrection, UndoState};
use super::clock::mono_ms;
use super::snippet_host::apply_snippet_host;
use super::word_gate::{WordGateVerdict, apply_word_gate, context_word_gate_verdict, extract_app_id, log_word_gate};

/// 포커스 이탈 뒤 같은 컨텍스트로 `FocusIn` 이 돌아오기를 기다리는 유예(ms). 창을 다시 activate 하면
/// 같은 컨텍스트에 FocusOut→FocusIn 한 쌍이 오는데, 그건 클릭·이동이 아니라서 멈추지 않는다.
const VOICE_FOCUS_OUT_GRACE_MS: u64 = 300;

/// 유예 중인 포커스 이탈 — `(순번, 컨텍스트)`. 순번은 타이머 스레드가 자기 후보가 아직 유효한지 본다.
#[derive(Debug, Default)]
struct FocusOutGrace {
    pub(super) seq: u64,
    pub(super) pending: Option<(u64, u32, String)>,
}

impl FocusOutGrace {
    /// 이탈을 후보로 올린다(앞선 후보는 대체). 반환값이 이 후보의 순번.
    pub(super) fn on_focus_out(&mut self, context_id: u32, window_id: &str) -> u64 {
        self.seq += 1;
        self.pending = Some((self.seq, context_id, window_id.to_string()));
        self.seq
    }

    /// `FocusIn` 도착. 같은 컨텍스트·같은 창이면 후보를 지우고 `false`(멈추지 않음), 다른 컨텍스트이거나
    /// 다른 창이면(GNOME 은 확장의 컨텍스트 하나를 창마다 재사용한다) 후보를 지우고 `true`(즉시 멈춤).
    /// 후보가 없으면 `false`.
    ///
    /// 창 id 가 창마다 고유하지 않은 프런트(unim-wayland 는 늘 `"unim-wayland"`, 컨텍스트도 하나)는
    /// "같은 창 복귀"를 가릴 수 없다 — 그 경우 `FocusIn` 은 곧 다른 칸·창으로의 이동으로 보고 멈춘다
    /// (그 프런트는 클릭 힌트가 없어 포커스 변경이 클릭을 대신하는 유일한 신호다).
    fn on_focus_in(&mut self, context_id: u32, window_id: &str) -> bool {
        match self.pending.take() {
            Some((_, ctx, win)) => {
                ctx != context_id || win != window_id || !window_id_identifies_window(window_id)
            }
            None => false,
        }
    }

    /// 유예가 끝났다. 후보가 아직 `seq` 그대로면 비우고 `true`(멈춤).
    fn on_deadline(&mut self, seq: u64) -> bool {
        if self.pending.as_ref().is_some_and(|(s, _, _)| *s == seq) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}

/// 창 id 로 창을 가릴 수 있는가 — 빈 값, 프런트 상수(`unim-wayland`), 고유성을 모르는 ibus 호환 id 는 아니다.
fn window_id_identifies_window(window_id: &str) -> bool {
    !window_id.is_empty() && window_id != "unim-wayland" && !window_id.starts_with("ibus-")
}

static FOCUS_OUT_GRACE: std::sync::Mutex<FocusOutGrace> =
    std::sync::Mutex::new(FocusOutGrace { seq: 0, pending: None });

fn voice_stop_for_focus_change(why: &str) {
    // `is_active` 가 아니라 실제 세션 단계로 본다 — Esc·토글로 끈 뒤 마지막 구간을 인식하는 동안에도
    // 다른 칸으로 옮기면 그 구간을 버려야 한다(안 그러면 앞 칸에서 한 말이 새 칸에 들어간다).
    // 듣는 중 단계의 `key_interrupt` 판정은 이탈 시점([`voice_interrupt_on_focus_out`])에서 이미 했다.
    if crate::voice_client::focus_move_should_stop(true) {
        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 {} → Voice.Cancel", why);
        crate::voice_client::note_stop_requested();
        crate::voice_client::call_detached_if_running("Cancel");
    }
}

/// `PerApp` 앱별 한/영 기억 상한. XIM·IBus 는 창·컨텍스트마다 새 키를 만들기도 해서, 넣기만
/// 하면 장기 세션에서 끝없이 자란다. 넘치면 비운다(기억을 잃을 뿐 동작은 기본값으로 돌아간다).
const APP_MODES_CAP: usize = 512;

pub(super) fn app_modes_insert(
    app_modes: &mut HashMap<String, unim::config::InputCategory>,
    app_id: &str,
    mode: unim::config::InputCategory,
) {
    if app_modes.len() >= APP_MODES_CAP && !app_modes.contains_key(app_id) {
        app_modes.clear();
    }
    app_modes.insert(app_id.to_string(), mode);
}

/// 듣는 중 포커스가 빠졌을 때의 음성 멈춤 후보 — 입력기는 마우스 클릭을 직접 못 보므로 포커스 변경이
/// "클릭" 신호의 대용이다. 곧바로 멈추지 않고 [`VOICE_FOCUS_OUT_GRACE_MS`] 동안 같은 컨텍스트의
/// `FocusIn` 을 기다린다(워커는 막지 않고 타이머 스레드가 판정). 다른 컨텍스트 `FocusIn` 은 즉시 멈춤
/// ([`voice_interrupt_on_focus_in`]). 듣는 중에는 `engine.voice.key_interrupt = stop` 일 때만, 인식
/// 처리 중(끈 뒤의 마무리 포함)에는 설정과 무관하게 본다([`crate::voice_client::focus_move_should_stop`]).
pub(super) fn voice_interrupt_on_focus_out(config: &unim::config::Config, context_id: u32, window_id: &str) {
    let stop_mode = config.engine.voice.key_interrupt == unim::config::VoiceKeyInterrupt::Stop;
    if !crate::voice_client::focus_move_should_stop(stop_mode) {
        return;
    }
    let seq = match FOCUS_OUT_GRACE.lock() {
        Ok(mut g) => g.on_focus_out(context_id, window_id),
        Err(_) => return,
    };
    let spawned = thread::Builder::new().name("unim-voice-focus-grace".into()).spawn(move || {
        thread::sleep(Duration::from_millis(VOICE_FOCUS_OUT_GRACE_MS));
        let fire = FOCUS_OUT_GRACE.lock().is_ok_and(|mut g| g.on_deadline(seq));
        if fire {
            voice_stop_for_focus_change("포커스 이탈");
        }
    });
    if spawned.is_err() {
        // 스레드를 못 만들면 유예 없이 멈춘다.
        if FOCUS_OUT_GRACE.lock().is_ok_and(|mut g| g.on_deadline(seq)) {
            voice_stop_for_focus_change("포커스 이탈");
        }
    }
}

/// `FocusIn` 도착 — 유예 중인 이탈과 같은 컨텍스트면 취소, 다른 컨텍스트면 즉시 멈춤.
pub(super) fn voice_interrupt_on_focus_in(context_id: u32, window_id: &str) {
    let stop = FOCUS_OUT_GRACE.lock().is_ok_and(|mut g| g.on_focus_in(context_id, window_id));
    if stop {
        voice_stop_for_focus_change("다른 칸·창으로 포커스 이동");
    }
}

/// `FocusIn` 처리: `AutoTypeFix` 상태 초기화 + `window_id` 매핑 + `PerApp/app_rules` 기반 모드 적용.
/// 반환값: 해당 컨텍스트의 현재 입력 모드가 한국어인지 여부(UI 동기화용).
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_focus_in(
    contexts: &mut HashMap<u32, InputEngine>,
    app_modes: &mut HashMap<String, unim::config::InputCategory>,
    context_windows: &mut HashMap<u32, String>,
    keystroke_buffers: &mut HashMap<u32, KeystrokeBuffer>,
    undo_states: &mut HashMap<u32, UndoState>,
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    config: &Config,
    context_id: u32,
    window_id: &str,
) -> bool {
    // AutoTypeFix 상태 초기화 — 다른 창으로 포커스가 이동했으므로 버퍼 보존 의미 없음.
    keystroke_buffers.remove(&context_id);
    undo_states.remove(&context_id);
    recent_corrections.remove(&context_id);

    // 한자 단어: surrounding preedit 포함 관측 학습은 앱(포커스) 속성이라 포커스 이동 시 해제.
    // (FocusOut·Reset 은 엔진 재생성이 이미 초기화한다.)
    if let Some(engine) = contexts.get_mut(&context_id) {
        engine.clear_learned_includes_preedit();
        engine.set_now_ms(mono_ms());
        // 대상③: 이전 앱의 신선도·선택 가능 표시를 믿지 않는다(능력 비트는 유지).
        engine.surrounding_word_focus_in();
    }

    // 컨텍스트-창 매핑은 항상 업데이트 (팝업 바이패스 등에서 사용).
    // 이미 파괴된 컨텍스트(늦게 도착한 FocusIn)는 넣지 않는다 — 지울 사람이 없어 남는다.
    if contexts.contains_key(&context_id) {
        context_windows.insert(context_id, window_id.to_string());
    }

    let app_id = extract_app_id(window_id);

    // PerApp 모드: 앱별 저장된 입력 카테고리 복원
    if config.engine.mode_sharing == unim::config::ModeSharingMode::PerApp
        && let Some(engine) = contexts.get_mut(&context_id)
            && let Some(&saved_mode) = app_modes.get(app_id) {
                engine.set_input_category(saved_mode);
            }

    // Global 모드: default_category 를 engine 에 적용 — 다른 context 에서 토글로
    // 갱신된 전역 모드를 FocusIn 시 자동 동기화. press_key 직후 propagate 와 별개로
    // 새로 생성된 context · stale context · timing race 모두 보호.
    if config.engine.mode_sharing == unim::config::ModeSharingMode::Global
        && let Some(engine) = contexts.get_mut(&context_id) {
            engine.set_input_category(config.engine.default_category);
        }

    // 앱별 기본 모드 규칙 적용 (해당 앱을 처음 본 경우에만)
    if !config.engine.app_rules.is_empty()
        && let Some(engine) = contexts.get_mut(&context_id)
            && !app_modes.contains_key(app_id) {
                for rule in &config.engine.app_rules {
                    if window_id.contains(&rule.app_pattern) {
                        engine.set_input_category(rule.default_category);
                        app_modes_insert(app_modes, app_id, rule.default_category);
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] 앱 규칙 적용: pattern='{}', window_id={}, mode={:?}",
                            rule.app_pattern,
                            window_id,
                            rule.default_category
                        );
                        break;
                    }
                }
            }

    // word 모드 게이트 재적용 (앱 전환 시 재판정 — TSF OnSetFocus 등가).
    // preedit 은 FocusIn 시점에 비어 있어 set_word_mode 의 flush 무해.
    // FocusIn 은 저빈도(포커스 변경 시에만)라 매 판정을 로깅해도 스팸 없음 —
    // 터미널 등에서 verdict=TerminalDenied 를 남겨 강등 사유를 즉시 확인 가능.
    let verdict = context_word_gate_verdict(config, context_windows, context_id);
    log_word_gate(
        "focus",
        context_id,
        context_windows,
        config.engine.korean.commit_unit,
        verdict,
    );
    if let Some(engine) = contexts.get_mut(&context_id) {
        apply_word_gate(engine, matches!(verdict, Some(WordGateVerdict::Allowed)));
        // 상용구 켜기·제외 앱 재판정(앱 전환). 윈도 id 가 FocusIn 에서 바뀌는 프런트(XIM)도 따른다.
        apply_snippet_host(engine, config, window_id);
    }

    contexts
        .get(&context_id)
        .is_some_and(|e| e.input_category() == unim::config::InputCategory::Korean)
}

/// 입력 필드 목적 반영 (`SetContentType` / `SetContentTypeWithReply` 공용).
///
/// 반환값: 비밀번호/PIN 진입으로 열려 있던 팝업을 **재커밋 없이** 닫았으면 true
/// (`HANJA_WORD_SPEC` §2.8). 워커에는 시그널 발행 수단이 없으므로 호출부가 응답으로
/// 돌려주고 `service.rs` 가 `HidePopup` 을 발행한다.
pub(super) fn apply_content_type(
    contexts: &mut HashMap<u32, InputEngine>,
    keystroke_buffers: &mut HashMap<u32, KeystrokeBuffer>,
    undo_states: &mut HashMap<u32, UndoState>,
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    context_id: u32,
    purpose: u32,
) -> bool {
    let Some(engine) = contexts.get_mut(&context_id) else {
        return false;
    };
    let content_purpose = unim::config::ContentPurpose::from_u32(purpose);
    engine.set_content_purpose(content_purpose);
    let mut popup_closed = false;
    // 비밀번호/PIN 진입: 직전 타이핑이 남긴 per-context ATF 상태를 즉시
    // 폐기한다(FocusIn 초기화 선례). 관찰 게이트와 함께 이중 방어 —
    // 비번 진입 직전의 버퍼·되돌리기 원문·최근 교정이 잔류하지 않게 한다.
    if content_purpose.should_block_hangul() {
        keystroke_buffers.remove(&context_id);
        undo_states.remove(&context_id);
        recent_corrections.remove(&context_id);
        // 엔진 차단 분기가 팝업(한자·특수문자·이모지)을 취소했으면 HidePopup 을
        // 적재한다 — 여기서 드레인해 응답으로 돌려준다(다음 ProcessKeyEvent 로 새지 않게).
        popup_closed = engine.take_popup_action().is_some();
    }
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] SetContentType: context_id={}, purpose={:?}, popup_closed={}",
        context_id,
        content_purpose,
        popup_closed
    );
    popup_closed
}

#[cfg(test)]
mod focus_grace_tests {
    use super::FocusOutGrace;

    #[test]
    fn same_context_focus_in_cancels_candidate() {
        let mut g = FocusOutGrace::default();
        let s = g.on_focus_out(7, "w");
        assert!(!g.on_focus_in(7, "w"), "같은 칸 재진입은 멈추지 않는다");
        assert!(!g.on_deadline(s), "후보가 지워져 기한이 와도 멈추지 않는다");
    }

    #[test]
    fn other_context_focus_in_stops_immediately() {
        let mut g = FocusOutGrace::default();
        let s = g.on_focus_out(7, "w");
        assert!(g.on_focus_in(8, "w"));
        assert!(!g.on_deadline(s), "이미 멈췄으니 기한에서 또 멈추지 않는다");
    }

    #[test]
    fn same_context_other_window_stops_immediately() {
        let mut g = FocusOutGrace::default();
        g.on_focus_out(7, "a");
        assert!(g.on_focus_in(7, "b"), "GNOME 은 컨텍스트 하나를 창마다 쓴다 — 다른 창 = 이동");
    }

    #[test]
    fn deadline_without_focus_in_stops_once() {
        let mut g = FocusOutGrace::default();
        let s = g.on_focus_out(7, "w");
        assert!(g.on_deadline(s));
        assert!(!g.on_deadline(s));
    }

    #[test]
    fn stale_deadline_is_ignored_after_newer_candidate() {
        let mut g = FocusOutGrace::default();
        let old = g.on_focus_out(7, "w");
        let new = g.on_focus_out(9, "w");
        assert!(!g.on_deadline(old));
        assert!(g.on_deadline(new));
    }

    #[test]
    fn non_identifying_window_id_refocus_stops() {
        // unim-wayland: 컨텍스트 하나·창 id 상수 → Deactivate→Activate 가 같은 값으로 와도 이동이다.
        let mut g = FocusOutGrace::default();
        g.on_focus_out(1, "unim-wayland");
        assert!(g.on_focus_in(1, "unim-wayland"));
        let mut g = FocusOutGrace::default();
        g.on_focus_out(1, "");
        assert!(g.on_focus_in(1, ""));
    }

    #[test]
    fn focus_in_without_candidate_is_noop() {
        assert!(!FocusOutGrace::default().on_focus_in(1, "w"));
    }
}
