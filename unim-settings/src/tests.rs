use crate::UNDO_WINDOW_MS;
use unim::config::{
    AppRule, AutoTypeFixConfig, Config, InputCategory, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT,
    AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
    AUTO_TYPEFIX_TIME_WINDOW_MAX,
};
use unim::typefix_blacklist::{BlacklistEntry, Direction, EntryStatus};
use super::RELAXED_CHORD_WINDOW_MS;
use super::atf_page::blacklist_status_counts;
use super::key_check::{InvalidKeys, collect_invalid_keys, fully_invalid_required_field, invalid_keys_detail};
use super::layouts::{collect_korean_layouts, english_layouts, layout_rows, load_profile, toggle_category};
use super::persist::{CONFIG_BASELINE, keep_typed_text, merge_ui_owned, set_config_baseline};
use super::presets::{active_atf_preset, apply_atf_preset, atf_strength_is_default, onehand_preset_applied, relaxed_preset_applied};
use super::voice_page::{voice_backend_from_index, voice_engine_from_index, voice_key_interrupt_from_index, voice_key_interrupt_to_index, voice_microphone_from_index, voice_model_choices};

/// 억제 단어 상태별 개수가 상태별로 정확히 센다.
#[test]
fn blacklist_counts_by_status() {
    assert_eq!(blacklist_status_counts(&[]), (0, 0, 0));
    let mk = |st: EntryStatus| BlacklistEntry {
        ascii: "dkssud".into(),
        direction: Direction::Forward,
        korean_layout: "ko_2bul_std".into(),
        english_layout: "en_qwerty".into(),
        status: st,
        observed_at: 0,
        last_seen_at: 0,
        hit_count: 1,
    };
    let v = vec![
        mk(EntryStatus::Confirmed),
        mk(EntryStatus::Confirmed),
        mk(EntryStatus::Tentative),
        mk(EntryStatus::Inactive),
        mk(EntryStatus::Tentative),
        mk(EntryStatus::Tentative),
    ];
    assert_eq!(blacklist_status_counts(&v), (2, 3, 1));
}

/// 트리거: 규칙에 맞는 새 값만 저장하고, 어긋난 채 칸을 떠나면 저장값으로 되돌린다.
#[test]
fn snippet_trigger_commit_rules() {
    use super::snippet_ui::{TriggerCommit, trigger_commit};
    assert_eq!(trigger_commit("..", "..", true), TriggerCommit::Keep);
    assert_eq!(trigger_commit(";;", "..", true), TriggerCommit::Save);
    assert_eq!(trigger_commit(";;", "..", false), TriggerCommit::Save);
    assert_eq!(trigger_commit("", "..", true), TriggerCommit::Revert);
    assert_eq!(trigger_commit("ㄱ", "..", true), TriggerCommit::Revert);
    assert!(matches!(trigger_commit("", "..", false), TriggerCommit::Invalid(_)));
}

/// 되돌리기 가능 시간 상수가 Slint 기본값과 안내 문구의 '5초'와 어긋나지 않는다.
#[test]
fn undo_window_matches_slint_and_texts() {
    let src = concat!(include_str!("../ui/settings.slint"), include_str!("../ui/strings.slint"));
    let secs = UNDO_WINDOW_MS / 1000;
    assert_eq!(UNDO_WINDOW_MS % 1000, 0);
    assert!(
        src.contains(&format!("toast-duration-ms: {UNDO_WINDOW_MS};")),
        "Slint toast-duration-ms 기본값이 UNDO_WINDOW_MS 와 달라 보임"
    );
    assert!(
        src.contains(&format!("삭제 후 {secs}초 안에 되돌릴 수 있습니다")),
        "확인창 안내 문구의 초가 UNDO_WINDOW_MS 와 달라 보임"
    );
}

/// 강도 프리셋을 적용하면 그 프리셋만 '적용됨' 으로 잡힌다(세 프리셋 값이 서로 달라 모호하지 않다).
#[test]
fn atf_preset_roundtrip_and_custom() {
    let mut a = AutoTypeFixConfig::default();
    for p in 0..3 {
        apply_atf_preset(&mut a, p);
        assert_eq!(active_atf_preset(&a), p, "프리셋 {p} 적용 직후 일치해야 함");
    }
    // 고급에서 값 하나만 바꿔도 어느 프리셋도 아니다.
    apply_atf_preset(&mut a, 1);
    a.reverse_time_window_ms += 100;
    assert_eq!(active_atf_preset(&a), -1);
    // 프리셋이 건드리지 않는 값(관찰 타임아웃·불리언)은 판정에 영향이 없다.
    apply_atf_preset(&mut a, 2);
    a.observation_timeout_secs = AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN;
    a.suppress.rollback = !a.suppress.rollback;
    assert_eq!(active_atf_preset(&a), 2);
}

/// 출하 기본값은 어느 강도 프리셋과도 다르다(그래서 '기본값'으로 따로 표시한다).
/// 기본값이 프리셋 표 중 하나와 같아지면 이 시험이 실패해 표시 방식을 다시 정하게 한다.
#[test]
fn atf_default_is_flagged_default_not_a_preset() {
    let d = AutoTypeFixConfig::default();
    assert_eq!(active_atf_preset(&d), -1, "기본값은 프리셋이 아니다");
    assert!(atf_strength_is_default(&d));
    // 프리셋을 적용하면 기본값 표시는 꺼지고, 기본값으로 되돌리면 다시 켜진다.
    let mut a = AutoTypeFixConfig::default();
    apply_atf_preset(&mut a, 1);
    assert!(!atf_strength_is_default(&a));
    a = AutoTypeFixConfig::default();
    assert!(atf_strength_is_default(&a));
}

/// '한 손 사용' — 네 조건 중 하나라도 어긋나면 적용됨이 아니다.
#[test]
fn onehand_preset_detection() {
    let mut cfg = Config::default();
    assert!(!onehand_preset_applied(&cfg, || true), "출하 기본값은 한 손 프리셋이 아님");
    cfg.engine.korean.switch_layout(KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT, None);
    cfg.engine.toggle_keys = vec!["Korean".to_string(), "RightAlt".to_string()];
    cfg.engine.korean.chord_window_ms = None;
    cfg.engine.ignore_key_repeat = true;
    assert!(onehand_preset_applied(&cfg, || true));
    cfg.engine.ignore_key_repeat = false;
    assert!(!onehand_preset_applied(&cfg, || true), "자동반복 억제를 끄면 해제");
    cfg.engine.ignore_key_repeat = true;
    // 모아치기: 지원 자판에서 켜져 있으면 해제, 명시 끔(Some(0))·미지원 자판의 잔류값은 꺼진 것.
    cfg.engine.korean.chord_window_ms = Some(60);
    assert!(!onehand_preset_applied(&cfg, || true), "모아치기를 켜면 해제");
    assert!(onehand_preset_applied(&cfg, || false), "미지원 자판의 잔류값은 무시");
    cfg.engine.korean.chord_window_ms = Some(0);
    assert!(onehand_preset_applied(&cfg, || true), "Some(0) 은 명시 끔");
    cfg.engine.korean.chord_window_ms = None;
    // 토글 키는 순서와 무관, 구성이 다르면 해제.
    cfg.engine.toggle_keys = vec!["RightAlt".to_string(), "Korean".to_string()];
    assert!(onehand_preset_applied(&cfg, || true), "토글 키 순서는 무관");
    cfg.engine.toggle_keys = vec!["Korean".to_string()];
    assert!(!onehand_preset_applied(&cfg, || true), "토글 키가 다르면 해제");
}

/// '넉넉한 타이밍' — 모아치기 150ms 는 지원 자판에서만 비교한다.
#[test]
fn relaxed_preset_detection() {
    let mut cfg = Config::default();
    assert!(!relaxed_preset_applied(&cfg, || false), "출하 기본값은 아님");
    cfg.engine.ignore_key_repeat = true;
    let a = &mut cfg.engine.auto_typefix;
    a.forward_time_window_ms = AUTO_TYPEFIX_TIME_WINDOW_MAX;
    a.reverse_time_window_ms = AUTO_TYPEFIX_TIME_WINDOW_MAX;
    a.observation_timeout_secs = AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX;
    // 모아치기 미지원 자판: 조합창 값은 보지 않는다.
    assert!(relaxed_preset_applied(&cfg, || false));
    // 지원 자판: 150ms 여야 한다.
    assert!(!relaxed_preset_applied(&cfg, || true));
    cfg.engine.korean.chord_window_ms = Some(RELAXED_CHORD_WINDOW_MS);
    assert!(relaxed_preset_applied(&cfg, || true));
    // 감지창 하나만 줄어도 해제.
    cfg.engine.auto_typefix.forward_time_window_ms = AUTO_TYPEFIX_TIME_WINDOW_MAX - 1;
    assert!(!relaxed_preset_applied(&cfg, || false));
}

/// 영문 자판 목록: 내장 다음에 사용자 자판. 한글 자판은 섞이지 않고, 없어진 자판도 지우지 않는다.
#[test]
fn english_layouts_list_user_files() {
    use unim::keystroke::profile::ProfileRegistry;
    let dir = std::env::temp_dir().join(format!("unim-english-list-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let english = unim::keystroke::get_keymap_json("en_dvorak");
    std::fs::write(dir.join("mine.json"), english.replacen("\"dvorak\"", "\"mine\"", 1).replacen("Dvorak", "내 드보락", 1)).unwrap();
    std::fs::write(dir.join("ko.json"), unim::keystroke::get_keymap_json("ko_3bul390").replacen("\"3bul390\"", "\"ko_mine\"", 1)).unwrap();
    let reg = ProfileRegistry::with_user_dir(dir.clone());
    let list = english_layouts("mine", &reg);
    assert_eq!(list.len(), 6);
    assert_eq!(list[0].0, "qwerty");
    assert_eq!((list[5].0.as_str(), list[5].1.as_str()), ("mine", "내 드보락 (mine)"));
    assert_eq!(english_layouts("gone", &reg)[0].0, "gone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 한글 자판 목록: 분류로 묶이고, 많아지면 지금 자판의 분류만 펼친다. 없는 자판도 지우지 않는다.
#[test]
fn korean_layouts_are_grouped_and_fold_when_many() {
    use unim::keystroke::profile::ProfileRegistry;
    let dir = std::env::temp_dir().join(format!("unim-layout-list-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let title = |c| slint::SharedString::from(format!("{c:?}"));
    let headers = |rows: &[crate::LayoutRow]| -> Vec<(String, bool, i32)> {
        rows.iter().filter(|r| r.header).map(|r| (r.text.to_string(), r.open, r.count)).collect()
    };
    let at = |list: &[super::layouts::KoreanLayout], n: &str| list.iter().position(|l| l.name == n);

    let list = collect_korean_layouts("ko_2bulstd", &ProfileRegistry::with_user_dir(dir.clone()));
    assert_eq!(list[0].name, "ko_2bulstd");
    assert!(list.iter().all(|l| !l.name.starts_with("en_")), "영문 자판이 섞이면 안 됨");
    assert!(list.iter().any(|l| l.name == "ko_3bul_anmatae" && l.label.starts_with("안마태")));
    let rows = layout_rows(&list, Some(0), &std::collections::HashMap::default(), title);
    assert_eq!(rows.len(), 4 + 2, "많으면 지금 자판의 분류만 펼친다");
    assert_eq!(
        headers(&rows),
        [("Dubeol".into(), true, 2), ("Sebeol".into(), false, 10), ("Galma".into(), false, 12), ("Moachigi".into(), false, 1)]
    );

    let base = unim::keystroke::get_keymap_json("ko_3bul390");
    for i in 0..10 {
        let json = base.replacen("\"3bul390\"", &format!("\"mine{i}\""), 1);
        std::fs::write(dir.join(format!("mine{i}.json")), json).unwrap();
    }
    let mut reg = ProfileRegistry::with_user_dir(dir.clone());
    reg.scan();
    let list = collect_korean_layouts("gone", &reg);
    assert_eq!((list[0].name.as_str(), list.len()), ("gone", 36), "없어진 자판은 맨 앞에 남긴다");
    assert!(at(&list, "ko_3bul_noshift") < at(&list, "mine0"), "분류 안에서 내장 자판이 먼저");

    let current = at(&list, "mine3");
    let mut toggled = std::collections::HashMap::default();
    let rows = layout_rows(&list, current, &toggled, title);
    assert_eq!(
        headers(&rows),
        [("Dubeol".into(), false, 2), ("Sebeol".into(), true, 20), ("Galma".into(), false, 12), ("Moachigi".into(), false, 1)]
    );
    assert!(rows.iter().filter(|r| !r.header).all(|r| r.index == 0 || r.user == list[usize::try_from(r.index).unwrap()].name.starts_with("mine")));
    // 제목 줄을 누르면 그 분류만 뒤집힌다.
    toggle_category(&list, current, at(&list, "ko_2bulstd").unwrap(), &mut toggled);
    toggle_category(&list, current, at(&list, "ko_3bul390").unwrap(), &mut toggled);
    let rows = layout_rows(&list, current, &toggled, title);
    assert_eq!(headers(&rows).iter().map(|h| h.1).collect::<Vec<_>>(), [true, false, false, false]);
    assert_eq!(rows.len(), 1 + 4 + 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 최우선 가드: 신규 설치(출하 기본값)는 어떤 키 경고도 내지 않아야 한다.
#[test]
fn collect_invalid_keys_empty_for_defaults() {
    let inv = collect_invalid_keys(&Config::default());
    assert_eq!(inv, InvalidKeys::default(), "기본 설정에 경고가 있으면 안 됨");
    assert!(inv.is_empty());
    assert_eq!(inv.group_count(), 0);
}

/// 전 항목 무효 반려 — CLI/DBus `all_keys_invalid` 와 동일 정책 3지점 싱크.
#[test]
fn fully_invalid_required_field_matches_cli_policy() {
    // 기본값은 반려 없음.
    assert_eq!(fully_invalid_required_field(&Config::default()), None);
    // 부분 무효는 warn-not-block 유지(반려 아님).
    let mut cfg = Config::default();
    cfg.engine.toggle_keys = vec!["NoSuchKey".to_string(), "Korean".to_string()];
    assert_eq!(fully_invalid_required_field(&cfg), None);
    // 전 항목 무효 → 필드 인덱스 반환.
    cfg.engine.toggle_keys = vec!["NoSuchKey".to_string(), "Shift+Space".to_string()];
    assert_eq!(fully_invalid_required_field(&cfg), Some(0));
    let mut cfg = Config::default();
    cfg.engine.hanja_keys = vec!["Hangul".to_string()];
    assert_eq!(fully_invalid_required_field(&cfg), Some(1));
    let mut cfg = Config::default();
    cfg.engine.auto_english.trigger_keys = vec!["key:Ctrl+".to_string()];
    assert_eq!(fully_invalid_required_field(&cfg), Some(2));
    // ATF 3종 전 항목 무효는 반려 대상이 아니다(옵트아웃 필드).
    let mut cfg = Config::default();
    cfg.engine.auto_typefix.toggle_enabled_keys = vec!["ScrollLock".to_string()];
    assert_eq!(fully_invalid_required_field(&cfg), None);
}

/// 복수 그룹 축약 문구 조각 — 무효한 그룹만 라벨과 함께 이어 붙인다.
#[test]
fn invalid_keys_detail_joins_groups_with_labels() {
    let inv = InvalidKeys {
        toggle: vec!["X".to_string()],
        hanja: vec!["Y".to_string(), "Z".to_string()],
        ..InvalidKeys::default()
    };
    let detail = invalid_keys_detail(&inv, ["한/영 토글", "한자 변환", "자동 영문", "오타 교정"]);
    assert_eq!(detail, "한/영 토글: X / 한자 변환: Y, Z");
}

/// S3-4 회귀 가드: 안마태 프로필이 moachigi capability 를 유지한다.
#[test]
fn anmatae_profile_has_moachigi() {
    let p = load_profile("ko_3bul_anmatae").expect("안마태 프로필 로드");
    assert!(
        p.moachigi.is_some(),
        "안마태는 moachigi capability 를 가져야 함"
    );
}

/// F7: 저장 병합이 UI-소유 필드는 in-memory 값으로 덮어쓰고, 비-UI 필드는
/// disk 값을 보존한다(`ignore_key_repeat` 는 양 플랫폼 UI-소유).
#[test]
fn voice_backend_index_maps_and_merges() {
    use unim::config::VoiceBackend;
    assert_eq!(voice_backend_from_index(0), VoiceBackend::Auto);
    assert_eq!(voice_backend_from_index(1), VoiceBackend::Gpu);
    assert_eq!(voice_backend_from_index(2), VoiceBackend::Cpu);
    assert_eq!(voice_backend_from_index(-1), VoiceBackend::Auto);
    let mut disk = Config::default();
    let mut ui = Config::default();
    ui.engine.voice.backend = VoiceBackend::Cpu;
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.voice.backend, VoiceBackend::Cpu);
}

#[test]
fn voice_model_index_maps_and_merges() {
    use unim::config::{VoiceEngine, VoiceModel};
    // 0.5.0 순서(자동/Cohere 2.0/Cohere Nano)는 그대로 앞에 온다.
    let all = |_| true;
    let c = voice_model_choices(VoiceEngine::Auto, &[], &VoiceModel::Auto, all);
    assert_eq!(c[..3], [VoiceModel::Auto, VoiceModel::CohereTranscribe2, VoiceModel::CohereTranscribe2Nano]);
    assert_eq!(c.len(), 1 + unim::voice_models::CATALOG.len());
    // 직접 넣은 파일은 엔진이 맞을 때만, 목록에 없는 현재 값은 끝에 붙는다.
    let local = [VoiceModel::local("mine.gguf").unwrap()];
    let c = voice_model_choices(VoiceEngine::TranscribeCpp, &local, &VoiceModel::Auto, all);
    assert_eq!(c.last(), Some(&local[0]));
    let gone = VoiceModel::local("gone.gguf").unwrap();
    let c = voice_model_choices(VoiceEngine::Auto, &[], &gone, all);
    assert_eq!(c.last(), Some(&gone));
    // 설치본에 없는 엔진의 모델은 빠진다(지금 고른 값이면 끝에 남는다)
    let nano = VoiceModel::CohereTranscribe2Nano;
    let sherpa_only = |e| e == VoiceEngine::SherpaOnnx;
    assert!(!voice_model_choices(VoiceEngine::Auto, &[], &VoiceModel::Auto, sherpa_only).contains(&nano));
    assert_eq!(voice_model_choices(VoiceEngine::Auto, &[], &nano, sherpa_only).last(), Some(&nano));
    for (i, e) in unim::voice_models::selectable_engines().iter().enumerate() {
        assert_eq!(voice_engine_from_index(i32::try_from(i).unwrap_or(i32::MAX)), *e);
    }
    assert_eq!(voice_engine_from_index(-1), VoiceEngine::Auto);
    assert_eq!(voice_engine_from_index(99), VoiceEngine::Auto);
    let mut disk = Config::default();
    let mut ui = Config::default();
    ui.engine.voice.model = VoiceModel::CohereTranscribe2Nano;
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.voice.model, VoiceModel::CohereTranscribe2Nano);
}

#[test]
fn voice_key_interrupt_index_maps_and_merges() {
    use unim::config::VoiceKeyInterrupt;
    assert_eq!(voice_key_interrupt_from_index(0), VoiceKeyInterrupt::Stop);
    assert_eq!(voice_key_interrupt_from_index(1), VoiceKeyInterrupt::Continue);
    assert_eq!(voice_key_interrupt_from_index(-1), VoiceKeyInterrupt::Stop);
    assert_eq!(voice_key_interrupt_to_index(VoiceKeyInterrupt::Stop), 0);
    assert_eq!(voice_key_interrupt_to_index(VoiceKeyInterrupt::Continue), 1);
    let mut disk = Config::default();
    let mut ui = Config::default();
    ui.engine.voice.key_interrupt = VoiceKeyInterrupt::Continue;
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.voice.key_interrupt, VoiceKeyInterrupt::Continue);
}

#[test]
fn voice_microphone_index_maps_and_merge_carries_bar_beep_mic() {
    // 조사 전: 번호가 목록 밖이면 fallback 을 그대로 쓴다.
    assert_eq!(voice_microphone_from_index(99, "keep"), "keep");
    assert_eq!(voice_microphone_from_index(-1, "keep"), "keep");
    let mut disk = Config::default();
    let mut ui = Config::default();
    ui.engine.voice.bar_visible = false;
    ui.engine.voice.beep = false;
    ui.engine.voice.microphone = "alsa_input.usb-Mic".to_string();
    merge_ui_owned(&mut disk, &ui);
    assert!(!disk.engine.voice.bar_visible);
    assert!(!disk.engine.voice.beep);
    assert_eq!(disk.engine.voice.microphone, "alsa_input.usb-Mic");
}

/// 창을 열어 둔 사이 단축키로 껐더라도, 창에서 다른 자판을 고르면 켜진다.
#[test]
fn picking_a_keypad_layout_turns_it_back_on() {
    let mut base = Config::default();
    base.engine.set_keypad_layout("ko_pad_cheonjiin");
    set_config_baseline(&base);
    let mut disk = base.clone();
    disk.engine.toggle_keypad();
    let mut ui = base.clone();
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.keypad_layout(), "", "자판을 바꾸지 않았으면 끈 채로 둔다");
    ui.engine.set_keypad_layout("ko_pad_sky");
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.keypad_layout(), "ko_pad_sky");
    disk = base.clone();
    disk.engine.toggle_keypad();
    ui = base.clone();
    ui.engine.set_english_keypad(true);
    merge_ui_owned(&mut disk, &ui);
    assert!(disk.engine.english_keypad());
}

#[test]
fn merge_ui_owned_merges_model_options_per_key() {
    use unim::config::{Punctuation, VoiceModelOptions};
    let strip = |p| VoiceModelOptions { punctuation: p, ..Default::default() };
    // 창을 연 때의 값(기준)
    let mut base = Config::default();
    base.engine.voice.model_options.insert("a".into(), strip(Punctuation::StripEnd));
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = Some(base.clone()));
    // 밖(CLI)에서 b 를 더하고 a 를 바꿨다
    let mut disk = base.clone();
    disk.engine.voice.model_options.insert("b".into(), strip(Punctuation::StripAll));
    disk.engine.voice.model_options.insert("a".into(), strip(Punctuation::StripAll));
    // 창에서는 c 만 더하고 신호음을 바꿨다
    let mut ui = base.clone();
    ui.engine.voice.beep = !ui.engine.voice.beep;
    ui.engine.voice.model_options.insert("c".into(), strip(Punctuation::StripEnd));
    merge_ui_owned(&mut disk, &ui);
    let m = &disk.engine.voice.model_options;
    assert_eq!(m.get("a"), Some(&strip(Punctuation::StripAll)), "밖에서 바꾼 a 가 남는다");
    assert_eq!(m.get("b"), Some(&strip(Punctuation::StripAll)), "밖에서 더한 b 가 남는다");
    assert_eq!(m.get("c"), Some(&strip(Punctuation::StripEnd)), "창에서 더한 c 가 들어간다");
    // 창에서 a 를 기본값으로 되돌리면(항목 삭제) 지워진다
    let mut ui2 = base.clone();
    ui2.engine.voice.model_options.remove("a");
    merge_ui_owned(&mut disk, &ui2);
    assert!(!disk.engine.voice.model_options.contains_key("a"));
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = None);
}

#[test]
fn merge_ui_owned_merges_keywords_per_word() {
    let kw = |w: &[&str]| w.iter().map(ToString::to_string).collect::<Vec<_>>();
    let mut base = Config::default();
    base.engine.voice.keywords = kw(&["홍길동", "센터"]);
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = Some(base.clone()));
    // 밖(CLI)에서 UNIM 을 더했고, 창에서는 센터를 빼고 키보드를 더했다
    let mut disk = base.clone();
    disk.engine.voice.keywords.push("UNIM".into());
    let mut ui = base.clone();
    ui.engine.voice.keywords = kw(&["홍길동", "키보드", "unim"]);
    // 밖에서 바꾼 음성 모델·모델 옵션도 남는다
    disk.engine.voice.beep = false;
    disk.engine.voice.model_options.entry("m".into()).or_default().keywords = Some(false);
    ui.engine.voice.model_options.entry("m".into()).or_default().punctuation = unim::config::Punctuation::StripAll;
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.voice.keywords, kw(&["홍길동", "UNIM", "키보드"]));
    let m = &disk.engine.voice.model_options["m"];
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = Some(ui.clone()));
    ui.engine.voice.keywords.pop(); // 창의 unim 을 지우면 밖에서 넣은 UNIM 도 지운다
    let mut later = disk.clone();
    merge_ui_owned(&mut later, &ui);
    assert_eq!(later.engine.voice.keywords, kw(&["홍길동", "키보드"]));
    assert!(!disk.engine.voice.beep && m.keywords == Some(false) && m.punctuation == unim::config::Punctuation::StripAll);
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = None);
}

#[test]
fn merge_ui_owned_overwrites_ui_and_preserves_non_ui() {
    let mut disk = Config::default();
    // UI-소유 필드 — disk 값은 in-memory 값으로 덮어써져야 함.
    disk.engine.toggle_keys = vec!["OldToggle".to_string()];
    disk.engine.app_rules = vec![AppRule {
        app_pattern: "old".to_string(),
        default_category: InputCategory::English,
    }];
    // ignore_key_repeat 도 UI-소유(양 플랫폼) — disk 값(true)이 ui 값(false)으로 덮어써져야 함.
    disk.engine.ignore_key_repeat = true;
    // 비-UI 필드(merge_ui_owned 가 복사하지 않음) — disk 값이 보존돼야 함.
    disk.engine.english.preferred_direct = true;

    let mut ui = Config::default();
    ui.engine.toggle_keys = vec!["NewToggle".to_string()];
    ui.engine.app_rules = vec![AppRule {
        app_pattern: "new".to_string(),
        default_category: InputCategory::Korean,
    }];
    ui.engine.ignore_key_repeat = false;
    ui.engine.english.preferred_direct = false;

    merge_ui_owned(&mut disk, &ui);

    // UI-소유 필드는 덮어써짐.
    assert_eq!(disk.engine.toggle_keys, vec!["NewToggle".to_string()]);
    assert_eq!(disk.engine.app_rules.len(), 1);
    assert_eq!(disk.engine.app_rules[0].app_pattern, "new");
    assert_eq!(
        disk.engine.app_rules[0].default_category,
        InputCategory::Korean
    );

    // ignore_key_repeat 는 양 플랫폼 UI-소유이므로 ui 값(false)이 반영됨.
    assert!(
        !disk.engine.ignore_key_repeat,
        "ignore_key_repeat 는 UI-소유이므로 ui 값(false)이 반영돼야 함"
    );

    // 비-UI 필드(preferred_direct)는 merge 대상이 아니므로 disk 값(true)이 보존됨.
    assert!(
        disk.engine.english.preferred_direct,
        "preferred_direct(비-UI)는 disk 값이 보존돼야 함"
    );
}

/// 창이 열린 동안 밖에서 바뀐 값은 첫 저장뿐 아니라 그다음 저장에서도 살아남아야 한다.
#[test]
fn external_change_survives_second_save() {
    let mut ui = Config::default();
    set_config_baseline(&ui);
    let mut disk = Config::default();
    disk.engine.toggle_keys = vec!["ExternalCli".to_string()];

    ui.engine.hanja_keys = vec!["First".to_string()];
    merge_ui_owned(&mut disk, &ui);
    set_config_baseline(&ui); // persist_config 와 같은 갱신

    ui.engine.hanja_keys = vec!["Second".to_string()];
    merge_ui_owned(&mut disk, &ui);
    assert_eq!(disk.engine.hanja_keys, vec!["Second".to_string()]);
    assert_eq!(disk.engine.toggle_keys, vec!["ExternalCli".to_string()]);

    CONFIG_BASELINE.with(|b| *b.borrow_mut() = None);
}

/// 저장에 실패해 되돌릴 때 스위치는 저장된 값으로, 치던 단축키 글은 그대로 남는다.
#[test]
fn failed_save_reverts_switches_but_keeps_typed_text() {
    let mut saved = Config::default().engine;
    let mut tried = saved.clone();
    tried.toggle_announce_beep = !saved.toggle_announce_beep;
    tried.auto_typefix.enabled = !saved.auto_typefix.enabled;
    tried.toggle_keys = vec!["F1".to_string()];
    tried.auto_typefix.toggle_enabled_keys = vec!["Ctrl+F2".to_string()];
    let beep = saved.toggle_announce_beep;
    let atf = saved.auto_typefix.enabled;
    keep_typed_text(&mut saved, &tried);
    assert_eq!((saved.toggle_announce_beep, saved.auto_typefix.enabled), (beep, atf));
    assert_eq!(saved.toggle_keys, tried.toggle_keys);
    assert_eq!(saved.auto_typefix.toggle_enabled_keys, tried.auto_typefix.toggle_enabled_keys);
}

/// 설정을 읽지 못한 채 열린 창의 저장은 디스크에 닿기 전에 거부된다.
#[test]
fn save_is_refused_when_window_opened_on_fallback() {
    let cfg = Config { load_failed: true, ..Config::default() };
    assert!(crate::persist_config(&cfg, "test").is_err());
}

/// M-07(GAP-config-02) 회귀 가드: baseline 대비 세션 중 안 건드린 UI-소유 필드는
/// disk(외부 변경, 예: CLI) 값을 보존하고, 실제로 건드린 필드는 ui 값을 확정한다.
/// 테스트 종료 시 baseline 을 반드시 리셋해 스레드 재사용 시 다른 테스트로
/// 누수되지 않게 한다(cargo test 는 테스트마다 스레드를 새로 만들지 않는다).
#[test]
fn merge_ui_owned_preserves_untouched_field_but_keeps_user_edit() {
    let baseline = Config::default(); // 세션 시작 시 로드된 값(양쪽 필드 모두 기본).
    set_config_baseline(&baseline);

    let mut disk = Config::default();
    // 외부(CLI)가 세션 도중 toggle_keys 를 바꿔 놓음 — UI 는 이 필드를 안 건드림.
    disk.engine.toggle_keys = vec!["ExternalCli".to_string()];
    // 외부가 hanja_keys 도 바꿔 놓음 — 이번엔 UI 도 이 필드를 건드릴 것(경합).
    disk.engine.hanja_keys = vec!["ExternalHanja".to_string()];

    let mut ui = baseline.clone();
    // UI 는 hanja_keys 만 이 세션에서 실제로 편집(baseline 과 다름).
    ui.engine.hanja_keys = vec!["UserEdited".to_string()];
    // toggle_keys 는 UI 상 baseline 그대로(세션 중 안 건드림).

    merge_ui_owned(&mut disk, &ui);

    // 안 건드린 필드(toggle_keys) — 외부(CLI) 변경이 보존됨.
    assert_eq!(
        disk.engine.toggle_keys,
        vec!["ExternalCli".to_string()],
        "세션 중 UI 가 안 건드린 필드는 외부 변경을 잃으면 안 됨(M-07)"
    );
    // 건드린 필드(hanja_keys) — 사용자의 이번 세션 편집이 확정됨(외부 변경보다 우선).
    assert_eq!(
        disk.engine.hanja_keys,
        vec!["UserEdited".to_string()],
        "세션 중 UI 가 실제로 편집한 필드는 그 값이 확정돼야 함"
    );

    CONFIG_BASELINE.with(|b| *b.borrow_mut() = None); // 다른 테스트로 누수 방지.
}

/// BLOCKER(M-07 재발) 회귀 가드: baseline 을 "세션 시작값"으로 고정한 채 갱신하지
/// 않으면, 한 세션 안에서 어떤 필드를 껐다가(1차 저장) 다시 켜서(=세션 시작값으로
/// 복귀, 2차 저장) 저장할 때 `merge_field` 가 "미변경"으로 오판해 2차 저장이
/// 무시된다. `persist_config` 가 저장 성공 직후 `set_config_baseline` 을 호출해
/// baseline 을 "마지막으로 저장한 값"으로 갱신하는 계약을 이 테스트로 고정한다
/// (`unim-tsf/src/settings_dialog.rs` 와 동일 계약).
#[test]
fn toggle_off_then_on_in_same_session_is_saved() {
    let mut session_start = Config::default();
    session_start.engine.toggle_announce_beep = true;
    set_config_baseline(&session_start);

    // 1차 저장: 사용자가 끔.
    let mut disk = session_start.clone(); // 디스크는 세션 시작 시점과 동일하다고 가정.
    let mut ui = session_start.clone();
    ui.engine.toggle_announce_beep = false;
    merge_ui_owned(&mut disk, &ui);
    assert!(
        !disk.engine.toggle_announce_beep,
        "1차 저장(끔)은 항상 반영돼야 함"
    );
    // persist_config 계약: 저장 성공 직후 baseline 을 방금 저장한 화면 값으로 갱신.
    set_config_baseline(&ui);

    // 2차 저장: 사용자가 다시 켬(=세션 시작값과 동일하게 복귀).
    let mut disk2 = disk.clone(); // 디스크 재로드 시뮬레이션(1차 저장 결과 그대로).
    let mut ui2 = disk.clone();
    ui2.engine.toggle_announce_beep = true;
    merge_ui_owned(&mut disk2, &ui2);

    assert!(
        disk2.engine.toggle_announce_beep,
        "off→on 왕복 후 2차 저장이 무시되면 안 됨 (BLOCKER M-07 재발)"
    );

    CONFIG_BASELINE.with(|b| *b.borrow_mut() = None); // 다른 테스트로 누수 방지.
}

/// 설정 앱의 소스 파일들(시험 파일과 wizard.rs 제외). 파일을 더하면 여기에도 더한다.
const SETTINGS_SOURCES: &[&str] = &[
    include_str!("atf_page.rs"),
    include_str!("backend.rs"),
    include_str!("general_page.rs"),
    include_str!("hanja_page.rs"),
    include_str!("key_check.rs"),
    include_str!("layouts.rs"),
    include_str!("main.rs"),
    include_str!("notify_page.rs"),
    include_str!("persist.rs"),
    include_str!("presets.rs"),
    include_str!("snippet_ui.rs"),
    include_str!("voice_models_ui.rs"),
    include_str!("voice_page.rs"),
    include_str!("voice_probe.rs"),
];

/// B1 가드: config 저장 사이트는 전부 `persist_and_report` 를 거친다.
/// 자기 문구가 무효 키 경고를 덮어 경고가 점멸하던 회귀를 구조로 막는다.
/// (wizard.rs 는 상태줄이 없어 예외 — 설정 모드 전환 지점에서만 경고를 싣는다.)
///
#[test]
fn no_direct_persist_config_call_site_in_settings() {
    let count = |needle: &str| SETTINGS_SOURCES.iter().map(|s| s.matches(needle).count()).sum::<usize>();
    assert_eq!(
        count("persist_config(&cfg"),
        0,
        "persist_config 직접 호출 금지 — persist_and_report 로 수렴할 것"
    );
    assert_eq!(
        count("persist_config(cfg, label)"),
        1,
        "persist_config 호출은 persist_and_report 안 1곳뿐이어야 함"
    );
}
