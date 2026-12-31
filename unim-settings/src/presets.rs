//! 오타 교정 강도·접근성 프리셋

use std::cell::RefCell;
use super::{RuleSetItem, SettingsWindow, Tr};
use std::rc::Rc;
use slint::{ComponentHandle, SharedString, VecModel};
use unim::config::{
    normalize_korean_layout_name, AutoTypeFixConfig, Config, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT,
    AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX,
    AUTO_TYPEFIX_TIME_WINDOW_MAX,
};
use super::RELAXED_CHORD_WINDOW_MS;
use super::atf_page::push_atf_to_ui;
use super::layouts::{LayoutNames, is_noshift_layout, layout_supports_moachigi, load_profile, moachigi_is_enabled, push_moachigi_to_ui, rule_set_items_for};
use super::general_page::revert_controls;
use super::persist::{SaveOutcome, persist_and_report};

/// 오타 교정 강도 프리셋 (0=보수적, 1=표준, 2=적극적)이 세팅하는 값: (한글 음절 임계값, 영문 최소 길이, 감지창 ms).
/// 적용(`apply_atf_preset`)과 '현재 적용됨' 판정(`active_atf_preset`)이 같은 표를 쓴다.
fn atf_preset_values(preset: i32) -> (u8, u8, u32) {
    match preset {
        0 => (4, 7, 2000), // 보수적: 더 많은 근거를 모은 뒤 교정 → 오탐 최소
        2 => (1, 2, 5000), // 적극적: 짧은 입력·긴 감지창으로 더 자주 교정
        _ => (3, 5, 3500), // 표준(1): 균형
    }
}

/// 오타 교정 강도 프리셋 (0=보수적, 1=표준, 2=적극적).
/// 인지부하가 큰 임계값·단어 길이·감지창만 일괄 세팅하고, 만료/관찰 타임아웃과
/// 불리언 옵션(사전·롤백 등)은 사용자가 고급에서 정한 값을 존중해 건드리지 않는다.
/// 세 프리셋은 단조 증가(보수적→적극적)로 교정 적극성이 커진다. 모든 값은
/// config clamp 허용 범위(kor 1~6, eng 2~8, window 500~5000) 안이다.
pub(super) fn apply_atf_preset(a: &mut AutoTypeFixConfig, preset: i32) {
    let (kor, eng, window) = atf_preset_values(preset);
    a.kor_syllable_threshold = kor;
    a.eng_word_min_length = eng;
    a.forward_time_window_ms = window;
    a.reverse_time_window_ms = window;
}

/// 지금 값이 가리키는 강도 프리셋 번호(0~2). 프리셋이 건드리는 네 값이 모두 같을 때만
/// 일치로 보며, 하나라도 다르면(고급에서 직접 조정함) -1.
pub(super) fn active_atf_preset(a: &AutoTypeFixConfig) -> i32 {
    (0..3)
        .find(|&p| {
            let (kor, eng, window) = atf_preset_values(p);
            a.kor_syllable_threshold == kor
                && a.eng_word_min_length == eng
                && a.forward_time_window_ms == window
                && a.reverse_time_window_ms == window
        })
        .unwrap_or(-1)
}

/// 강도 네 값이 출하 기본값 그대로인가. 기본값은 세 프리셋 어느 것과도 다르므로
/// (kor 2·eng 3·감지창 5000) '직접 조정한 값'이 아니라 '기본값'으로 따로 알려 준다.
pub(super) fn atf_strength_is_default(a: &AutoTypeFixConfig) -> bool {
    let d = AutoTypeFixConfig::default();
    a.kor_syllable_threshold == d.kor_syllable_threshold
        && a.eng_word_min_length == d.eng_word_min_length
        && a.forward_time_window_ms == d.forward_time_window_ms
        && a.reverse_time_window_ms == d.reverse_time_window_ms
}

/// 접근성 프리셋 '한 손 사용'(0)이 만드는 상태와 지금 설정이 같은가.
/// 적용 로직(`on_apply_accessibility_preset`)이 정하는 값을 비교하되 실제 효과 기준이다:
/// 토글 키는 순서와 무관하고, 모아치기는 `Some(0)`(명시 끔)이거나 현재 자판이 모아치기를
/// 지원하지 않아 값이 무시되면 꺼진 것으로 본다(`moachigi_supported` 는 필요할 때만 평가).
pub(super) fn onehand_preset_applied(cfg: &Config, moachigi_supported: impl FnOnce() -> bool) -> bool {
    let mut keys: Vec<&str> = cfg.engine.toggle_keys.iter().map(String::as_str).collect();
    keys.sort_unstable();
    cfg.engine.korean.effective_layout_name() == KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT
        && keys == ["Korean", "RightAlt"]
        && cfg.engine.ignore_key_repeat
        && (!moachigi_enabled_effective(cfg, moachigi_supported))
}

/// 모아치기가 실제로 켜져 있는가: 값이 유효 범위이고 현재 자판이 지원할 때.
fn moachigi_enabled_effective(cfg: &Config, supported: impl FnOnce() -> bool) -> bool {
    moachigi_is_enabled(cfg.engine.korean.chord_window_ms) && supported()
}

/// 접근성 프리셋 '넉넉한 타이밍'(1)이 만드는 상태와 지금 설정이 같은가.
/// 모아치기 조합창 150ms 는 현재 자판이 모아치기를 지원할 때만 프리셋이 건드리므로
/// 지원 여부(`moachigi_supported`, 필요할 때만 평가)가 거짓이면 비교에서 뺀다.
pub(super) fn relaxed_preset_applied(cfg: &Config, moachigi_supported: impl FnOnce() -> bool) -> bool {
    let a = &cfg.engine.auto_typefix;
    cfg.engine.ignore_key_repeat
        && a.forward_time_window_ms == AUTO_TYPEFIX_TIME_WINDOW_MAX
        && a.reverse_time_window_ms == AUTO_TYPEFIX_TIME_WINDOW_MAX
        && a.observation_timeout_secs == AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX
        && (!moachigi_supported() || cfg.engine.korean.chord_window_ms == Some(RELAXED_CHORD_WINDOW_MS))
}

/// 프리셋 '현재 적용됨' 표시 → UI. 저장이 성공한 경로(`persist_and_report`)와 초기 로드에서
/// 호출한다(비교는 여기서만, Slint 는 표시만).
pub(super) fn push_preset_state(ui: &SettingsWindow, cfg: &Config) {
    let a = &cfg.engine.auto_typefix;
    ui.set_atf_active_preset(active_atf_preset(a));
    ui.set_atf_strength_default(atf_strength_is_default(a));
    ui.set_preset_onehand_active(onehand_preset_applied(cfg, || layout_supports_moachigi(cfg)));
    ui.set_preset_relaxed_active(relaxed_preset_applied(cfg, || layout_supports_moachigi(cfg)));
}

/// 접근성 프리셋 단추를 잇는다.
pub(super) fn wire_accessibility_preset(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    kor_canon: &LayoutNames,
    eng_canon: &LayoutNames,
    rule_model: &Rc<VecModel<RuleSetItem>>,
) {
    // ── 접근성 프리셋(0='한 손 사용', 1='넉넉한 타이밍') 일괄 적용 ──
    let ui_weak = ui.as_weak();
    let config = config.clone();
    let kor_canon = kor_canon.clone();
    let eng_canon = eng_canon.clone();
    let rule_model = rule_model.clone();
    ui.on_apply_accessibility_preset(move |preset| {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        let mut cfg = config.borrow_mut();
        let prev = cfg.clone();
        let status: SharedString = if preset == 0 {
            // 한 손 사용: 순아래 자판 + 비수정자 토글 + 모아치기 OFF + 자동반복 억제.
            let new_kor = KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT;
            let changed = cfg.engine.korean.effective_layout_name() != new_kor;
            let new_profile = load_profile(new_kor);
            if changed {
                let valid: Option<Vec<String>> = new_profile
                    .as_ref()
                    .map(|p| p.rule_sets.keys().cloned().collect());
                cfg.engine.korean.switch_layout(new_kor, valid.as_deref());
            }
            // 비수정자 토글(한글키·오른쪽 Alt) — 한 손으로 누를 수 있는 기본값.
            cfg.engine.toggle_keys = vec!["Korean".to_string(), "RightAlt".to_string()];
            cfg.engine.korean.chord_window_ms = None; // 모아치기 OFF
            // M-12(A11Y-02/UX-SHARED-01): 자동반복 억제는 Windows·Linux 양 플랫폼
            // UI-소유 기능이다 — Linux 는 데몬 게이트(`unim-dbus/src/engine_worker.rs`
            // 의 `should_suppress_repeat`)가 이미 집행하므로 여기서 cfg 로 걸러선 안 된다.
            cfg.engine.ignore_key_repeat = true;

            // UI 재동기화.
            if let Some(pos) = kor_canon
                .borrow()
                .iter()
                .position(|c| normalize_korean_layout_name(c) == new_kor)
            {
                ui.set_korean_layout_index(i32::try_from(pos).unwrap_or(i32::MAX));
            }
            if let Some(profile) = new_profile.as_ref() {
                rule_model.set_vec(rule_set_items_for(&cfg, profile));
            }
            ui.set_toggle_keys(cfg.engine.toggle_keys.join(", ").into());
            ui.set_ignore_key_repeat(true);
            ui.set_korean_noshift_selected(is_noshift_layout(&cfg));
            push_moachigi_to_ui(&ui, &cfg, new_profile.as_ref());
            tr.get_preset_onehand()
        } else {
            // 넉넉한 타이밍: 자동반복 억제(양 플랫폼) + 오타 교정 판정 시간 확대 +
            // (지원 자판) 모아치기 조합창을 넉넉하게.
            cfg.engine.ignore_key_repeat = true;
            let a = &mut cfg.engine.auto_typefix;
            a.forward_time_window_ms = AUTO_TYPEFIX_TIME_WINDOW_MAX;
            a.reverse_time_window_ms = AUTO_TYPEFIX_TIME_WINDOW_MAX;
            a.observation_timeout_secs = AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX;

            let prof = load_profile(&cfg.engine.korean.effective_layout_name());
            if prof.as_ref().is_some_and(|p| p.moachigi.is_some()) {
                // 지원 자판이면 조합창을 넉넉히(150ms) — 천천히 눌러도 모아짐.
                cfg.engine.korean.chord_window_ms = Some(RELAXED_CHORD_WINDOW_MS);
            }

            ui.set_ignore_key_repeat(true);
            push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
            push_moachigi_to_ui(&ui, &cfg, prof.as_ref());
            tr.get_preset_relaxed()
        };
        // 프리셋도 config 를 통째로 저장하므로 같은 검증을 태운다 — 죽은 키가
        // 남아 있다는 정보가 프리셋 적용 안내보다 우선한다(상태줄은 "이 저장의 결과").
        if persist_and_report(&ui, &cfg, "accessibility_preset", status) == SaveOutcome::Failed {
            *cfg = prev;
            ui.set_toggle_keys(cfg.engine.toggle_keys.join(", ").into());
            revert_controls(&ui, &cfg, &kor_canon.borrow(), &eng_canon.borrow(), &rule_model);
        }
    });
}
