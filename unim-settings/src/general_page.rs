//! 엔진 설정 초기값과 자동 저장

use std::cell::RefCell;
use super::{AppRuleItem, RuleSetItem, SettingsWindow, Tr};
use std::rc::Rc;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use unim::config::{
    AppRule, CommitUnit, Config, EngineConfig, HanjaOutputFormat, InputCategory,
    ModeSharingMode, UnpackLoneDouble, normalize_korean_layout_name,
};
use super::string_model;
#[cfg(windows)]
use super::voice_models_ui;
use super::atf_page::{pull_atf_from_ui, push_atf_controls_to_ui, push_atf_to_ui};
use super::key_check::split_keys;
use super::keypad_page::{pull_keypad_from_ui, push_keypad_to_ui};
use super::layouts::{LayoutNames, is_noshift_layout, load_profile, moachigi_is_enabled, push_moachigi_to_ui, rule_set_items_for};
use super::notify_page::{pull_notify_from_ui, push_notify_to_ui};
use super::persist::{SaveOutcome, keep_typed_text, persist_and_report};
use super::voice_page::{load_voice_opts, push_voice_backend_to_ui, push_voice_engine_to_ui, push_voice_microphone_to_ui, push_voice_model_to_ui, revert_voice_to_ui, save_voice_opts, voice_backend_from_index, voice_engine_from_index, voice_key_interrupt_from_index, voice_key_interrupt_to_index, voice_microphone_from_index, voice_model_from_ui};

/// config `AppRule` → Slint `AppRuleItem` (category-index: 0=영문, 1=한글).
fn app_rule_to_item(r: &AppRule) -> AppRuleItem {
    AppRuleItem {
        pattern: r.app_pattern.as_str().into(),
        category_index: match r.default_category {
            InputCategory::Korean => 1,
            InputCategory::English => 0,
        },
    }
}

/// 앱별 규칙 목록 화면의 행들.
fn app_rule_items(cfg: &Config) -> Vec<AppRuleItem> {
    cfg.engine.app_rules.iter().map(app_rule_to_item).collect()
}

/// 한글 조합 관련 콤보(확정 단위·홀로 쌍자음·한자 출력 형식)의 항목과 현재값을 채운다.
pub(super) fn init_compose_options(ui: &SettingsWindow, e: &EngineConfig) {
    let tr = ui.global::<Tr>();
    // 한글 확정 단위 (음절/단어/스마트) — CommitUnit::all() 순서 = 콤보 인덱스.
    ui.set_commit_unit_options(string_model(
        CommitUnit::all()
            .iter()
            .map(|u| match u {
                CommitUnit::Syllable => tr.get_commit_unit_syllable(),
                CommitUnit::Word => tr.get_commit_unit_word(),
                CommitUnit::Smart => tr.get_commit_unit_smart(),
            })
            .collect(),
    ));
    ui.set_commit_unit_index(
        i32::try_from(CommitUnit::all()
            .iter()
            .position(|u| *u == e.korean.commit_unit)
            .unwrap_or(0)).unwrap_or(i32::MAX),
    );

    // 홀로 쌍자음 풀어쓰기 (자판 설정을 따름/켬/끔) — UnpackLoneDouble::all() 순서 = 콤보 인덱스.
    {
        let tr = ui.global::<Tr>();
        ui.set_unpack_lone_options(string_model(vec![
            tr.get_unpack_follow_layout(),
            tr.get_unpack_on(),
            tr.get_unpack_off(),
        ]));
    }

    // 한자 출력 형식 (漢字/한글(한자)/한자(한글)) — HanjaOutputFormat::all() 순서 = 콤보 인덱스.
    ui.set_hanja_output_format_options(string_model(
        HanjaOutputFormat::all()
            .iter()
            .map(|f| SharedString::from(f.display_name()))
            .collect(),
    ));
    ui.set_hanja_output_format_index(
        i32::try_from(HanjaOutputFormat::all()
            .iter()
            .position(|f| *f == e.korean.hanja_output_format)
            .unwrap_or(0)).unwrap_or(i32::MAX),
    );

    push_keypad_to_ui(ui, e);
}

/// 모드·자동 영문·접근성 콤보와 스위치의 값을 채운다(항목 목록과 글 칸은 빼고).
fn push_mode_controls(ui: &SettingsWindow, e: &EngineConfig) {
    ui.set_category_index(match e.default_category {
        InputCategory::English => 0,
        InputCategory::Korean => 1,
    });
    ui.set_mode_sharing_index(match e.mode_sharing {
        ModeSharingMode::Global => 0,
        ModeSharingMode::PerApp => 1,
    });
    ui.set_auto_english_enabled(e.auto_english.enabled);
    // I7: 한/영 전환 비프 통지 (접근성).
    ui.set_toggle_announce_beep(e.toggle_announce_beep);
    // 조합키 자동반복 억제 (접근성, 지체장애) — Windows·Linux 양 플랫폼 노출.
    ui.set_ignore_key_repeat(e.ignore_key_repeat);
}

/// 저장에 실패한 뒤 스위치·콤보·슬라이더를 `cfg` 값으로 되돌린다. 글 칸은 건드리지 않는다.
pub(super) fn revert_controls(
    ui: &SettingsWindow,
    cfg: &Config,
    kor_canon: &[String],
    eng_canon: &[String],
    rule_model: &VecModel<RuleSetItem>,
) {
    let e = &cfg.engine;
    let kor = e.korean.effective_layout_name();
    if let Some(i) = kor_canon.iter().position(|c| normalize_korean_layout_name(c) == kor) {
        ui.set_korean_layout_index(i32::try_from(i).unwrap_or(i32::MAX));
    }
    if let Some(i) = eng_canon.iter().position(|c| *c == e.english.layout) {
        ui.set_english_layout_index(i32::try_from(i).unwrap_or(i32::MAX));
    }
    init_compose_options(ui, e);
    push_mode_controls(ui, e);
    revert_voice_to_ui(ui, &e.voice);
    push_notify_to_ui(ui, &e.notify);
    push_atf_controls_to_ui(ui, &e.auto_typefix);
    let profile = load_profile(&kor);
    rule_model.set_vec(profile.as_ref().map(|p| rule_set_items_for(cfg, p)).unwrap_or_default());
    ui.set_korean_noshift_selected(is_noshift_layout(cfg));
    push_moachigi_to_ui(ui, cfg, profile.as_ref());
}

/// 모드·전환키·접근성·음성·알림 카드에 현재 설정값을 채운다.
pub(super) fn init_engine_values(ui: &SettingsWindow, e: &EngineConfig) {
    let tr = ui.global::<Tr>();
    // 시작 입력 모드: 0=영문, 1=한글 (DLL 다이얼로그와 동일 순서).
    ui.set_category_options(string_model(vec![
        tr.get_cat_english(),
        tr.get_cat_korean(),
    ]));

    // 모드 공유: 0=전역, 1=앱별.
    ui.set_mode_sharing_options(string_model(vec![
        tr.get_share_global(),
        tr.get_share_perapp(),
    ]));
    push_mode_controls(ui, e);

    ui.set_toggle_keys(e.toggle_keys.join(", ").into());
    ui.set_hanja_keys(e.hanja_keys.join(", ").into());
    ui.set_screen_keyboard_keys(e.screen_keyboard_keys.join(", ").into());
    ui.set_keypad_keys(e.keypad_keys.join(", ").into());
    // 단어 모드 앱 화이트리스트 (Smart 게이트 정확일치 대상, Windows 전용).
    ui.set_word_mode_apps(e.korean.word_mode_apps.join(", ").into());
    ui.set_auto_english_keys(e.auto_english.trigger_keys.join(", ").into());
    // 음성 입력 카드(voice-supported) — Linux·Windows. Windows 는 음성 파일(unim-voice.exe)이 없으면 조작을 막는다.
    ui.set_voice_supported(cfg!(any(target_os = "linux", windows)));
    // 앱별 강제 모드 안내 문구(Windows=실행 파일 이름)도 이 플래그로 가른다. 마법사 밖에서도
    // 켜 둔다 — 마법사 카드들은 wiz-current-kind 로 따로 걸려 있어 일반 설정 화면엔 영향 없다.
    ui.set_wiz_platform_windows(cfg!(windows));
    #[cfg(windows)]
    ui.set_voice_module_missing(!voice_models_ui::voice_package_installed());
    ui.set_voice_toggle_keys(e.voice.toggle_keys.join(", ").into());
    push_voice_backend_to_ui(ui, e.voice.backend);
    // 손으로 고친 설정 파일이 엔진·모델을 어긋나게 적었으면 모델의 엔진을 보인다(서비스도 그렇게 돈다).
    push_voice_engine_to_ui(ui, unim::voice_models::engine_for_model(e.voice.engine, &e.voice.model));
    push_voice_model_to_ui(ui, &e.voice.model);
    load_voice_opts(ui, &e.voice);
    ui.set_voice_bar_visible(e.voice.bar_visible);
    ui.set_voice_beep(e.voice.beep);
    ui.set_voice_key_interrupt_index(voice_key_interrupt_to_index(e.voice.key_interrupt));
    push_voice_microphone_to_ui(ui, &e.voice.microphone);
    // 상황 알림(토스트) — engine.notify.
    push_notify_to_ui(ui, &e.notify);
    // 앱별 강제 모드 콤보 옵션(0=영문, 1=한글).
    ui.set_app_rule_category_options(string_model(vec![
        tr.get_mode_english(),
        tr.get_mode_korean(),
    ]));

    push_atf_to_ui(ui, &e.auto_typefix);
}

/// 컨트롤이 바뀌는 즉시 화면 값을 설정에 옮겨 저장한다.
pub(super) fn wire_auto_save(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    kor_canon: &LayoutNames,
    eng_canon: &LayoutNames,
    rule_model: &Rc<VecModel<RuleSetItem>>,
) {
    // ── 자동 저장 (config.json) — 컨트롤 변경 즉시 호출 ──
    let ui_weak = ui.as_weak();
    let config = config.clone();
    let kor_canon = kor_canon.clone();
    let eng_canon = eng_canon.clone();
    let rule_model = rule_model.clone();
    ui.on_auto_save(move || {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        let mut cfg = config.borrow_mut();
        let mut prev = cfg.clone();
        let e = &mut cfg.engine;

        let ki = usize::try_from(ui.get_korean_layout_index()).unwrap_or(0).min(kor_canon.borrow().len() - 1);
        // 자판 전환은 switch_layout 경유 — 이전 자판의 active_rule_sets 를
        // layout_rule_sets 캐시에 보존하고 새 자판의 캐시를 복원한다.
        let new_kor = &kor_canon.borrow()[ki].clone();
        let kor_changed = e.korean.effective_layout_name()
            != unim::config::normalize_korean_layout_name(new_kor);
        let new_profile = if kor_changed { load_profile(new_kor) } else { None };
        if kor_changed {
            let valid: Option<Vec<String>> = new_profile
                .as_ref()
                .map(|p| p.rule_sets.keys().cloned().collect());
            e.korean.switch_layout(new_kor, valid.as_deref());
        }
        let ei = usize::try_from(ui.get_english_layout_index()).unwrap_or(0).min(eng_canon.borrow().len() - 1);
        e.english.layout.clone_from(&eng_canon.borrow()[ei]);

        // 한글 확정 단위 (음절/단어/스마트) — 콤보 인덱스 = CommitUnit::all() 순서.
        let cu_all = CommitUnit::all();
        let cu_idx = usize::try_from(ui.get_commit_unit_index()).unwrap_or(0).min(cu_all.len() - 1);
        e.korean.commit_unit = cu_all[cu_idx];

        // 홀로 쌍자음 풀어쓰기 — 콤보 인덱스 = UnpackLoneDouble::all() 순서.
        let ul_all = UnpackLoneDouble::all();
        let ul_idx = usize::try_from(ui.get_unpack_lone_index()).unwrap_or(0).min(ul_all.len() - 1);
        e.korean.unpack_lone_double = ul_all[ul_idx];
        pull_keypad_from_ui(&ui, e);

        // 한자 출력 형식 (漢字/한글(한자)/한자(한글)) — 콤보 인덱스 = HanjaOutputFormat::all() 순서.
        let hof_all = HanjaOutputFormat::all();
        let hof_idx = usize::try_from(ui.get_hanja_output_format_index()).unwrap_or(0).min(hof_all.len() - 1);
        e.korean.hanja_output_format = hof_all[hof_idx];

        e.default_category = if ui.get_category_index() == 1 {
            InputCategory::Korean
        } else {
            InputCategory::English
        };
        e.mode_sharing = if ui.get_mode_sharing_index() == 1 {
            ModeSharingMode::PerApp
        } else {
            ModeSharingMode::Global
        };

        e.toggle_keys = split_keys(&ui.get_toggle_keys());
        e.hanja_keys = split_keys(&ui.get_hanja_keys());
        // 단어 모드 앱 목록 (빈 목록도 유효 = Smart 게이트가 어떤 앱도 단어 모드 안 켬).
        e.korean.word_mode_apps = split_keys(&ui.get_word_mode_apps());
        e.auto_english.enabled = ui.get_auto_english_enabled();
        e.auto_english.trigger_keys = split_keys(&ui.get_auto_english_keys());
        // I7: 한/영 전환 비프 통지 (접근성).
        e.toggle_announce_beep = ui.get_toggle_announce_beep();
        // 조합키 자동반복 억제 (접근성, 지체장애).
        e.ignore_key_repeat = ui.get_ignore_key_repeat();
        e.screen_keyboard_keys = split_keys(&ui.get_screen_keyboard_keys());
        e.keypad_keys = split_keys(&ui.get_keypad_keys());
        // 음성 입력 토글 단축키 — 빈 목록 허용(비우면 사용 안 함).
        e.voice.toggle_keys = split_keys(&ui.get_voice_toggle_keys());
        e.voice.backend = voice_backend_from_index(ui.get_voice_backend_index());
        e.voice.engine = voice_engine_from_index(ui.get_voice_engine_index());
        e.voice.model = voice_model_from_ui(&ui);
        save_voice_opts(&ui, &mut e.voice);
        e.voice.bar_visible = ui.get_voice_bar_visible();
        e.voice.beep = ui.get_voice_beep();
        e.voice.key_interrupt = voice_key_interrupt_from_index(ui.get_voice_key_interrupt_index());
        e.voice.microphone =
            voice_microphone_from_index(ui.get_voice_microphone_index(), &e.voice.microphone);
        // 상황 알림(토스트).
        pull_notify_from_ui(&ui, &mut e.notify);

        pull_atf_from_ui(&ui, &mut e.auto_typefix);

        // 자판이 바뀌었으면 규칙 세트 그룹 + 접근성 배지 + 모아치기 카드를
        // 새 프로필 기준으로 재구성 (moachigi-supported 는 자판마다 다름).
        if kor_changed {
            if let Some(profile) = new_profile.as_ref() {
                rule_model.set_vec(rule_set_items_for(&cfg, profile));
            }
            ui.set_korean_noshift_selected(is_noshift_layout(&cfg));
            push_moachigi_to_ui(&ui, &cfg, new_profile.as_ref());
        }

        // 무효 표기 검증 — 엔진 파서(단일 진실 공급원)가 버리는 표기는 데몬에서
        // 조용히 사라진다(키가 죽음). CLI·D-Bus 와 같은 "저장은 하되 경고" 정책으로
        // 저장은 그대로 하고 상태줄로 알린다. `a` 대여가 끝난 뒤라 `&cfg` 재대여 성립.
        if persist_and_report(&ui, &cfg, "auto_save", tr.get_applied()) == SaveOutcome::Failed {
            keep_typed_text(&mut prev.engine, &cfg.engine);
            *cfg = prev;
            revert_controls(&ui, &cfg, &kor_canon.borrow(), &eng_canon.borrow(), &rule_model);
        }
    });
}

/// 자판 옵션(규칙 세트) 스위치를 잇는다.
pub(super) fn wire_rule_sets(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    rule_model: &Rc<VecModel<RuleSetItem>>,
) {
    // ── 규칙 세트(자판 옵션) 토글 ──
    let ui_weak = ui.as_weak();
    let config = config.clone();
    let rule_model = rule_model.clone();
    ui.on_rule_set_toggled(move |idx, on| {
        use slint::Model;
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        let Some(mut item) = rule_model.row_data(usize::try_from(idx).unwrap_or(usize::MAX)) else {
            return;
        };
        let mut cfg = config.borrow_mut();
        let prev = cfg.clone();
        {
            // 첫 토글 시 None → Some(현재 표시 중 활성 집합)으로 고정 —
            // 이후 모든 토글이 명시 override 로 저장된다 (GTK 와 동일 의미).
            let seed: Vec<String> = rule_model
                .iter()
                .filter(|it| it.active)
                .map(|it| it.name.to_string())
                .collect();
            let list = cfg.engine.korean.active_rule_sets.get_or_insert(seed);
            let name = item.name.to_string();
            if on {
                if !list.contains(&name) {
                    list.push(name);
                }
            } else {
                list.retain(|x| x != &name);
            }
        }
        // 현재 자판의 캐시도 동기화 — 자판 전환 시 본 상태가 보존된다.
        cfg.engine.korean.cache_active_rule_sets();
        if persist_and_report(&ui, &cfg, "rule_set_toggled", tr.get_applied()) == SaveOutcome::Failed {
            *cfg = prev;
            // 스위치는 눌리는 순간 item.active 바인딩이 끊긴다 — 행을 새로 만들어야 되돌아간다.
            rule_model.set_vec(rule_model.iter().collect::<Vec<_>>());
            return;
        }
        // 끌어오기 대상은 활성 규칙 세트에 달려 있다.
        ui.set_vowel_pull_supported(unim::input_engine::vowel_pull_active_for(&cfg));
        ui.set_unpack_lone_supported(unim::input_engine::unpack_lone_double_available_for(&cfg));
        item.active = on;
        rule_model.set_row_data(usize::try_from(idx).unwrap_or(usize::MAX), item);
    });
}

/// 앱별 강제 모드 규칙의 추가·삭제·편집을 잇는다.
pub(super) fn wire_app_rules(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    app_rule_model: &Rc<VecModel<AppRuleItem>>,
) {
    // ── 앱별 강제 모드 규칙: 추가 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let app_rule_model = app_rule_model.clone();
        ui.on_app_rule_add(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            let prev = cfg.clone();
            cfg.engine.app_rules.push(AppRule {
                app_pattern: String::new(),
                default_category: InputCategory::English,
            });
            // 모델을 config 기준으로 재구성(config 가 항상 진실원). 편집 중 패턴은
            // config 에 이미 반영돼 있으므로 재구성해도 표시가 어긋나지 않는다.
            app_rule_model.set_vec(app_rule_items(&cfg));
            if persist_and_report(&ui, &cfg, "app_rule_add", tr.get_applied()) == SaveOutcome::Failed {
                *cfg = prev;
                app_rule_model.set_vec(app_rule_items(&cfg));
            }
        });
    }
    // ── 앱별 강제 모드 규칙: 삭제 (스크롤 위치는 ScrollView 가 보존) ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let app_rule_model = app_rule_model.clone();
        ui.on_app_rule_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            if idx < 0 {
                return;
            }
            let i = usize::try_from(idx).unwrap_or(usize::MAX);
            let mut cfg = config.borrow_mut();
            if i >= cfg.engine.app_rules.len() {
                return;
            }
            let prev = cfg.clone();
            cfg.engine.app_rules.remove(i);
            // config 기준 재구성 — 삭제로 인덱스가 밀려도 각 행이 올바른 패턴/모드를
            // 표시한다. 스크롤 위치는 ScrollView 가 보존(content-y 미변경).
            app_rule_model.set_vec(app_rule_items(&cfg));
            if persist_and_report(&ui, &cfg, "app_rule_remove", tr.get_applied()) == SaveOutcome::Failed {
                *cfg = prev;
                app_rule_model.set_vec(app_rule_items(&cfg));
            }
        });
    }
    // ── 앱별 강제 모드 규칙: 패턴 편집 (저장만 — 모델 재기록 없이 커서 점프 방지) ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_app_rule_pattern_edited(move |idx, text| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            if idx < 0 {
                return;
            }
            let i = usize::try_from(idx).unwrap_or(usize::MAX);
            let mut cfg = config.borrow_mut();
            if i >= cfg.engine.app_rules.len() {
                return;
            }
            cfg.engine.app_rules[i].app_pattern = text.trim().to_string();
            // 치던 글은 저장에 실패해도 되돌리지 않는다(다음 저장에 함께 들어간다).
            let _ = persist_and_report(&ui, &cfg, "app_rule_pattern", tr.get_applied());
        });
    }
    // ── 앱별 강제 모드 규칙: 모드(영문/한글) 변경 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let app_rule_model = app_rule_model.clone();
        ui.on_app_rule_category_changed(move |idx, cat_idx| {
            use slint::Model;
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            if idx < 0 {
                return;
            }
            let i = usize::try_from(idx).unwrap_or(usize::MAX);
            let mut cfg = config.borrow_mut();
            if i >= cfg.engine.app_rules.len() {
                return;
            }
            let prev = cfg.clone();
            cfg.engine.app_rules[i].default_category = if cat_idx == 1 {
                InputCategory::Korean
            } else {
                InputCategory::English
            };
            // 해당 행만 config 기준으로 갱신(패턴도 config 값 — 편집 중 패턴 되돌림 방지).
            app_rule_model.set_row_data(i, app_rule_to_item(&cfg.engine.app_rules[i]));
            if persist_and_report(&ui, &cfg, "app_rule_category", tr.get_applied()) == SaveOutcome::Failed {
                *cfg = prev;
                app_rule_model.set_vec(app_rule_items(&cfg));
            }
        });
    }
}

/// 모아치기·양방향 결합·끌어오기 스위치를 잇는다.
pub(super) fn wire_korean_options(ui: &SettingsWindow, config: &Rc<RefCell<Config>>) {
    // ── 모아치기 사용 스위치 → chord_window_ms Some(60)/None 전환 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_moachigi_toggled(move |on| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            let prev = cfg.clone();
            if on {
                // 슬라이더 표시값(또는 권장 60ms)을 반올림·유효 범위로 clamp 해 활성화.
                let w = unim_num::f32_to_u16(ui.get_moachigi_window().round()).clamp(10, 200);
                cfg.engine.korean.chord_window_ms = Some(w);
            } else {
                cfg.engine.korean.chord_window_ms = None;
            }
            let prof = load_profile(&cfg.engine.korean.effective_layout_name());
            push_moachigi_to_ui(&ui, &cfg, prof.as_ref());
            let msg = if on { tr.get_moachigi_on() } else { tr.get_moachigi_off() };
            if persist_and_report(&ui, &cfg, "moachigi_toggled", msg) == SaveOutcome::Failed {
                *cfg = prev;
                push_moachigi_to_ui(&ui, &cfg, prof.as_ref());
            }
        });
    }

    // ── 모아치기 조합창 슬라이더(released) → chord_window_ms 갱신 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_moachigi_window_released(move |v| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            // 슬라이더는 활성 상태에서만 노출 — 켜져 있을 때만 값을 반영한다.
            if moachigi_is_enabled(cfg.engine.korean.chord_window_ms) {
                let prev = cfg.clone();
                let w = unim_num::f32_to_u16(v.max(0.0).round()).clamp(10, 200);
                cfg.engine.korean.chord_window_ms = Some(w);
                ui.set_moachigi_window(f32::from(w));
                let msg = tr.invoke_moachigi_window_set(i32::from(w));
                if persist_and_report(&ui, &cfg, "moachigi_window", msg) == SaveOutcome::Failed {
                    *cfg = prev;
                    ui.set_moachigi_window(f32::from(cfg.engine.korean.chord_window_ms.unwrap_or(60)));
                }
            }
        });
    }

    // ── 양방향 자모 결합 스위치 → bidirectional_combine Some(v) (chord 와 독립) ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_moachigi_bidirectional_toggled(move |v| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            let prev = cfg.clone();
            // OPT-IN 명시 활성화. None 복귀는 CLI 전용 의미론 유지(GTK settings_dialog.rs:399 와 동일).
            cfg.engine.korean.bidirectional_combine = Some(v);
            if persist_and_report(&ui, &cfg, "korean_bidirectional_combine", tr.get_applied())
                == SaveOutcome::Failed
            {
                *cfg = prev;
                ui.set_moachigi_bidirectional(
                    cfg.engine.korean.bidirectional_combine.unwrap_or(false),
                );
            }
        });
    }

    // ── 끌어오기 늘여쓰기 되돌리기 스위치 → vowel_pull.stretch_cancel ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_vowel_pull_stretch_cancel_toggled(move |v| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            let prev = cfg.clone();
            cfg.engine.korean.vowel_pull.stretch_cancel = v;
            if persist_and_report(&ui, &cfg, "korean_vowel_pull_stretch_cancel", tr.get_applied())
                == SaveOutcome::Failed
            {
                *cfg = prev;
                ui.set_vowel_pull_stretch_cancel(cfg.engine.korean.vowel_pull.stretch_cancel);
            }
        });
    }
}

/// 키맵별 규칙 세트(자판 옵션) 모델을 만들어 창에 건다. 자판이 바뀌면 다시 채운다.
pub(super) fn init_rule_model(ui: &SettingsWindow, cfg: &Config) -> Rc<VecModel<RuleSetItem>> {
    let rule_model: Rc<VecModel<RuleSetItem>> = Rc::new(VecModel::default());
    ui.set_rule_set_items(ModelRc::from(rule_model.clone()));
    if let Some(profile) = load_profile(&cfg.engine.korean.effective_layout_name()) {
        rule_model.set_vec(rule_set_items_for(cfg, &profile));
    }
    rule_model
}

/// 앱별 강제 모드 규칙 모델을 만들어 창에 건다(`config.engine.app_rules` 와 양방향).
pub(super) fn init_app_rule_model(ui: &SettingsWindow, cfg: &Config) -> Rc<VecModel<AppRuleItem>> {
    let app_rule_model: Rc<VecModel<AppRuleItem>> = Rc::new(VecModel::default());
    ui.set_app_rule_items(ModelRc::from(app_rule_model.clone()));
    app_rule_model.set_vec(app_rule_items(cfg));
    app_rule_model
}
