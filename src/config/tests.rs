use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use unim_asr::{Punctuation, VoiceBackend, VoiceEngine, VoiceLanguage, VoiceModel, VoiceModelOptions};
use super::{Config, ConfigError, ConfigLoadStatus, EngineConfig};
use super::auto_english::AutoEnglishConfig;
use super::auto_typefix::{AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN, AUTO_TYPEFIX_KOR_THRESHOLD_MAX, AUTO_TYPEFIX_KOR_THRESHOLD_MIN, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX, AUTO_TYPEFIX_TIME_WINDOW_MIN, AtfSuppress, AutoTypeFixConfig};
use super::english::EnglishConfig;
use super::korean::KoreanConfig;
use super::layout::{ENGLISH_LAYOUT_BUILTINS, KOREAN_LAYOUT_BUILTINS, KOREAN_LAYOUT_DUBEOLSIK, english_layout_keymap_name, english_layout_top_row_labels, is_sebeolsik_layout, korean_layout_display_name, normalize_english_layout_name, normalize_korean_layout_name};
use super::mode::{CommitUnit, HanjaOutputFormat, InputCategory, ModeSharingMode};
use super::notify::{NOTIFY_DURATION_MAX, NOTIFY_DURATION_MIN, NOTIFY_EVENT_NAMES, NotifyConfig, NotifyCorner, NotifyLanguage, default_notify_events};
use super::voice::{VoiceConfig, VoiceKeyInterrupt};

#[test]
fn test_default_config() {
    let config = Config::default();
    assert_eq!(config.engine.default_category, InputCategory::English);
    assert_eq!(config.engine.korean.layout, KOREAN_LAYOUT_DUBEOLSIK);
    assert_eq!(config.engine.english.layout, "qwerty");
}

#[test]
fn normalize_korean_layout_name_handles_legacy_and_aliases() {
    // 레거시 enum 이름
    assert_eq!(normalize_korean_layout_name("Dubeolsik"), "ko_2bulstd");
    assert_eq!(normalize_korean_layout_name("Sebeolsik390"), "ko_3bul390");
    // 축약 별칭
    assert_eq!(normalize_korean_layout_name("2bul"), "ko_2bulstd");
    assert_eq!(normalize_korean_layout_name("390"), "ko_3bul390");
    assert_eq!(
        normalize_korean_layout_name("3bul_noshift"),
        "ko_3bul_noshift"
    );
    // 사용자 프로필은 pass-through (쿼티형 세벌식도 0.2.0+에서는 사용자 프로필 경로)
    assert_eq!(
        normalize_korean_layout_name("ko_3bul_qwerty"),
        "ko_3bul_qwerty"
    );
    assert_eq!(normalize_korean_layout_name("my_custom"), "my_custom");
}

#[test]
fn is_sebeolsik_layout_classifies_correctly() {
    assert!(!is_sebeolsik_layout("ko_2bulstd"));
    assert!(!is_sebeolsik_layout("Dubeolsik"));
    assert!(is_sebeolsik_layout("ko_3bul390"));
    assert!(is_sebeolsik_layout("Sebeolsik391"));
    assert!(is_sebeolsik_layout("3bul_noshift"));
    // ko_3bul_qwerty는 빌트인 아니지만 prefix 매칭으로 세벌식 계열 분류됨 (사용자 프로필)
    assert!(is_sebeolsik_layout("ko_3bul_qwerty"));
    // 안마태 자판 — ko_anmatae / anmatae / anmatae_2003 모두 세벌식으로 분류
    assert!(is_sebeolsik_layout("ko_anmatae"));
    assert!(is_sebeolsik_layout("anmatae"));
    assert!(is_sebeolsik_layout("anmatae_2003"));
}

#[test]
fn effective_layout_name_defaults_to_builtin() {
    let kc = KoreanConfig::default();
    assert_eq!(kc.effective_layout_name(), "ko_2bulstd");
}

#[test]
fn effective_layout_name_normalizes_legacy_value() {
    let mut kc = KoreanConfig::default();
    kc.layout = "Dubeolsik".to_string();
    assert_eq!(kc.effective_layout_name(), "ko_2bulstd");
}

#[test]
fn effective_layout_name_accepts_user_profile() {
    let mut kc = KoreanConfig::default();
    kc.layout = "my_custom_layout".to_string();
    assert_eq!(kc.effective_layout_name(), "my_custom_layout");
}

#[test]
fn korean_config_serde_roundtrips_rule_sets() {
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_3bul390".to_string();
    kc.active_rule_sets = Some(vec!["set_a".to_string(), "set_b".to_string()]);
    let yaml = serde_json::to_string(&kc).unwrap();
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.layout, "ko_3bul390");
    assert_eq!(
        back.active_rule_sets,
        Some(vec!["set_a".to_string(), "set_b".to_string()])
    );
}

/// `Some(vec![])` = "사용자가 모든 규칙 세트를 끔" 의도가 round-trip에서 보존되어야 한다.
/// (이전 Vec<String> 시절에는 빈 vec → 프로필 기본값 fallback이라 의도가 손실되던 버그.)
#[test]
fn korean_config_serde_roundtrips_explicit_all_off() {
    let mut kc = KoreanConfig::default();
    kc.active_rule_sets = Some(Vec::new());
    let yaml = serde_json::to_string(&kc).unwrap();
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(
        back.active_rule_sets,
        Some(Vec::<String>::new()),
        "Some(vec![])는 명시적 All OFF 의도, round-trip 보존 필수"
    );
}

/// `None`은 직렬화 시 YAML 필드 자체가 누락된다(`skip_serializing_if`).
#[test]
fn korean_config_none_skips_field_in_yaml() {
    let kc = KoreanConfig::default();
    assert!(kc.active_rule_sets.is_none());
    let yaml = serde_json::to_string(&kc).unwrap();
    assert!(
        !yaml.contains("active_rule_sets"),
        "None일 때 active_rule_sets 키가 직렬화 결과에 없어야 함: {yaml}"
    );
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.active_rule_sets, None);
}

/// 레거시 YAML(필드 부재) → `None` (프로필 기본값 사용).
#[test]
fn korean_config_legacy_missing_field_is_none() {
    let yaml = r"
layout: ko_2bulstd
preedit_johab: false
word_commit: false
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.active_rule_sets, None);
}

// ─────────────────────────────────────────────
// commit_unit (단어별 preedit Phase 2) — 직렬화 + word_commit 브리지
// ─────────────────────────────────────────────

/// 기본값은 Smart (종전 출고 게이트 = winword 만 Word, 그 외 Syllable 과 동치).
#[test]
fn commit_unit_default_is_smart() {
    assert_eq!(CommitUnit::default(), CommitUnit::Smart);
    assert_eq!(KoreanConfig::default().commit_unit, CommitUnit::Smart);
}

/// `CommitUnit::Word` 가 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn commit_unit_serde_roundtrips_word() {
    let mut kc = KoreanConfig::default();
    kc.commit_unit = CommitUnit::Word;
    let yaml = serde_json::to_string(&kc).unwrap();
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.commit_unit, CommitUnit::Word);
}

/// Smart 도 라운드트립 보존.
#[test]
fn commit_unit_serde_roundtrips_smart() {
    let mut kc = KoreanConfig::default();
    kc.commit_unit = CommitUnit::Smart;
    let yaml = serde_json::to_string(&kc).unwrap();
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.commit_unit, CommitUnit::Smart);
}

/// 레거시 `word_commit: true` + `commit_unit` 미지정 → Word 로 승격.
#[test]
fn commit_unit_bridges_legacy_word_commit_true() {
    let yaml = r"
layout: ko_2bulstd
word_commit: true
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.commit_unit, CommitUnit::Word);
}

/// 레거시 `word_commit: false`(또는 부재) + `commit_unit` 미지정 → 기본값(Smart).
///
/// `word_commit` 는 출고된 사용자 가시 설정이 아니라 내부 전환기 브리지 필드라
/// (CLI/GUI 어디에도 노출 안 됨) `false`/부재를 구분할 plain `bool` 이며, 둘 다
/// 기본값으로 떨어진다. 종전 게이트가 winword 를 무조건 Word 로 강제했으므로
/// 이 매핑(Smart)은 그 출고 동작과 정합한다(회귀 아님).
#[test]
fn commit_unit_bridges_legacy_word_commit_false_uses_default() {
    let yaml = r"
layout: ko_2bulstd
word_commit: false
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.commit_unit, CommitUnit::Smart);
}

/// 명시 `commit_unit` 은 레거시 `word_commit` 브리지보다 우선한다 (구 config 보존).
#[test]
fn commit_unit_explicit_overrides_legacy_word_commit() {
    let yaml = r"
layout: ko_2bulstd
word_commit: true
commit_unit: Syllable
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(
        kc.commit_unit,
        CommitUnit::Syllable,
        "명시 commit_unit 이 word_commit 브리지보다 우선해야 함"
    );
}

/// 미지정(필드 부재) + `word_commit` 부재 → 기본값(Smart).
#[test]
fn commit_unit_legacy_missing_field_uses_default_smart() {
    let yaml = "layout: ko_2bulstd\n";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.commit_unit, CommitUnit::Smart);
}

/// `all()/display_name()` 미러 정합성.
#[test]
fn commit_unit_all_and_display_name() {
    assert_eq!(CommitUnit::all().len(), 3);
    for u in CommitUnit::all() {
        assert_ne!(u.display_name(), "");
    }
}

// ─────────────────────────────────────────────
// hanja_output_format (한자 단어 입력 U1) — 기본값 + Compat 브리지 라운드트립
// ─────────────────────────────────────────────

/// 필드 없는 구 config.json → 기본값 `Hanja`(종전 동작, 무회귀).
#[test]
fn hanja_output_format_legacy_missing_field_uses_default_hanja() {
    let yaml = r"
engine:
  default_category: English
  korean:
    layout: ko_2bulstd
";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert_eq!(
        config.engine.korean.hanja_output_format,
        HanjaOutputFormat::Hanja
    );
}

/// 명시 `hanja_output_format: HanjaHangul` 이 `KoreanConfigCompat` 브리지를
/// 거쳐 살아남는다(`KoreanConfig` 는 `#[serde(from = "KoreanConfigCompat")]`).
#[test]
fn hanja_output_format_parses_via_compat_bridge() {
    let yaml = r"
engine:
  korean:
    hanja_output_format: HanjaHangul
";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert_eq!(
        config.engine.korean.hanja_output_format,
        HanjaOutputFormat::HanjaHangul
    );
}

// ─────────────────────────────────────────────
// word_mode_apps (I4 per-app 앱호환 외부화) — 기본값 보존 + 직렬화 라운드트립
// ─────────────────────────────────────────────

/// 기본 단어모드 화이트리스트는 플랫폼 분기 — Windows=winword.exe 만, 리눅스=빈 목록
/// (winword.exe 는 리눅스에서 실행 불가 → 죽은 항목 seed 회피). wmux 는 양 플랫폼
/// 모두 음절모드 synth 라우팅 동작 확인 후 제외(device-QA PASS).
#[test]
fn word_mode_apps_default_is_platform_branched() {
    #[cfg(target_os = "windows")]
    assert_eq!(
        KoreanConfig::default().word_mode_apps,
        vec!["winword.exe".to_string()],
        "Windows 기본 단어모드 화이트리스트는 winword.exe 만"
    );
    #[cfg(not(target_os = "windows"))]
    assert_eq!(
        KoreanConfig::default().word_mode_apps,
        Vec::<String>::new(),
        "리눅스 기본 단어모드 화이트리스트는 빈 목록"
    );
}

/// 사용자 지정 목록이 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn word_mode_apps_serde_roundtrips() {
    let mut kc = KoreanConfig::default();
    kc.word_mode_apps = vec!["winword.exe".to_string(), "foo.exe".to_string()];
    let yaml = serde_json::to_string(&kc).unwrap();
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(
        back.word_mode_apps,
        vec!["winword.exe".to_string(), "foo.exe".to_string()]
    );
}

/// 레거시 YAML(필드 부재) → 플랫폼 기본값. Windows=winword.exe, 리눅스=빈 목록.
/// 기존 config.json 무회귀.
#[test]
fn word_mode_apps_legacy_missing_field_uses_default() {
    let yaml = r"
layout: ko_2bulstd
word_commit: false
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    #[cfg(target_os = "windows")]
    assert_eq!(
        kc.word_mode_apps,
        vec!["winword.exe".to_string()],
        "Windows: 필드 부재 시 기본값(winword.exe)"
    );
    #[cfg(not(target_os = "windows"))]
    assert_eq!(
        kc.word_mode_apps,
        Vec::<String>::new(),
        "리눅스: 필드 부재 시 빈 목록"
    );
}

/// 리눅스 마이그레이션: 구 기본값 잔재 `word_mode_apps: [winword.exe]`(단일 원소)는
/// 리눅스에서 빈 목록으로 치환되고, Windows 에서는 실제 대상이므로 보존된다.
#[test]
fn word_mode_apps_winword_singleton_migrates_on_linux() {
    let yaml = r"
layout: ko_2bulstd
word_mode_apps:
  - winword.exe
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    #[cfg(target_os = "windows")]
    assert_eq!(kc.word_mode_apps, vec!["winword.exe".to_string()]);
    #[cfg(not(target_os = "windows"))]
    assert_eq!(
        kc.word_mode_apps,
        Vec::<String>::new(),
        "리눅스: winword.exe 단일 잔재는 빈 목록으로 마이그레이션"
    );
}

/// 명시적 빈 목록(`word_mode_apps: []`)은 빈 vec 로 보존된다
/// (= Smart 게이트가 어떤 앱도 단어 모드로 켜지 않음, 유효한 의도).
#[test]
fn word_mode_apps_explicit_empty_list_preserved() {
    let yaml = r"
layout: ko_2bulstd
word_mode_apps: []
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.word_mode_apps, Vec::<String>::new());
}

/// 사용자 지정 목록이 `KoreanConfigCompat` 브리지를 통해 그대로 흡수된다.
#[test]
fn word_mode_apps_explicit_list_overrides_default() {
    let yaml = r"
layout: ko_2bulstd
word_mode_apps:
  - winword.exe
  - wmux.exe
  - kakaotalk.exe
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(
        kc.word_mode_apps,
        vec![
            "winword.exe".to_string(),
            "wmux.exe".to_string(),
            "kakaotalk.exe".to_string()
        ]
    );
}

// ─────────────────────────────────────────────
// toggle_announce_beep (I7 한/영 전환 능동 통지) — 기본값 + 직렬화 라운드트립
// ─────────────────────────────────────────────

/// 기본값은 false — 현행 무음 동작을 바이트동일 보존(무회귀).
#[test]
fn toggle_announce_beep_default_is_false() {
    assert!(!EngineConfig::default().toggle_announce_beep);
    assert!(!Config::default().engine.toggle_announce_beep);
}

/// true 설정이 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn toggle_announce_beep_serde_roundtrips() {
    let mut config = Config::default();
    config.engine.toggle_announce_beep = true;
    let yaml = serde_json::to_string(&config).unwrap();
    let back: Config = serde_json::from_str(&yaml).unwrap();
    assert!(back.engine.toggle_announce_beep);
}

/// 레거시 YAML(필드 부재) → false (기존 config.json 무회귀).
#[test]
fn toggle_announce_beep_legacy_missing_field_is_false() {
    let yaml = r"
engine:
  default_category: English
  toggle_keys:
    - Korean
    - RightAlt
";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert!(
        !config.engine.toggle_announce_beep,
        "필드 부재 시 false(현행 무음 동작)로 채워져야 함"
    );
}

// ─────────────────────────────────────────────
// ignore_key_repeat (조합키 자동반복 억제, 접근성) — 기본값 + 라운드트립
// ─────────────────────────────────────────────

/// 기본값은 false — 현행 자동반복 동작을 바이트동일 보존(무회귀).
#[test]
fn ignore_key_repeat_default_is_false() {
    assert!(!EngineConfig::default().ignore_key_repeat);
    assert!(!Config::default().engine.ignore_key_repeat);
}

/// true 설정이 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn ignore_key_repeat_serde_roundtrips() {
    let mut config = Config::default();
    config.engine.ignore_key_repeat = true;
    let yaml = serde_json::to_string(&config).unwrap();
    let back: Config = serde_json::from_str(&yaml).unwrap();
    assert!(back.engine.ignore_key_repeat);
}

/// 레거시 YAML(필드 부재) → false (기존 config.json 무회귀).
#[test]
fn ignore_key_repeat_legacy_missing_field_is_false() {
    let yaml = r"
engine:
  default_category: English
  toggle_keys:
    - Korean
    - RightAlt
";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert!(
        !config.engine.ignore_key_repeat,
        "필드 부재 시 false(현행 자동반복 동작)로 채워져야 함"
    );
}

// ─────────────────────────────────────────────
// AutoTypeFix 토글 단축키 3종 — 기본값 + 라운드트립 + 레거시 호환
// ─────────────────────────────────────────────

/// 전체 토글 기본값은 `Shift+F8`, 순방향/역방향은 빈 목록(옵트인).
///
/// F8 인 이유(F9~F11 리매핑 소실 회피)는 `default_auto_typefix_toggle_enabled_keys`
/// 주석 참조.
#[test]
fn atf_toggle_keys_default_is_shift_f8() {
    let atf = AutoTypeFixConfig::default();
    assert_eq!(atf.toggle_enabled_keys, vec!["Shift+F8"]);
    assert_eq!(atf.toggle_forward_keys, [] as [std::string::String; 0]);
    assert_eq!(atf.toggle_reverse_keys, [] as [std::string::String; 0]);
    // Config → EngineConfig 경유 기본값도 동일.
    assert_eq!(
        Config::default().engine.auto_typefix.toggle_enabled_keys,
        vec!["Shift+F8"]
    );
}

/// 값 설정이 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn atf_toggle_keys_serde_roundtrips() {
    let mut config = Config::default();
    config.engine.auto_typefix.toggle_enabled_keys = vec!["F10".to_string()];
    config.engine.auto_typefix.toggle_forward_keys = vec!["F11".to_string()];
    config.engine.auto_typefix.toggle_reverse_keys = vec!["F12".to_string()];
    let yaml = serde_json::to_string(&config).unwrap();
    let back: Config = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.engine.auto_typefix.toggle_enabled_keys, vec!["F10"]);
    assert_eq!(back.engine.auto_typefix.toggle_forward_keys, vec!["F11"]);
    assert_eq!(back.engine.auto_typefix.toggle_reverse_keys, vec!["F12"]);
}

/// 레거시 YAML(필드 부재) → serde default 로 기본값이 채워진다.
///
/// 기존 config.json 에 이 필드가 없던 사용자도 전체 토글 `Shift+F8` 를 얻는다
/// (기본값 제공이 의도 — 필드가 명시돼 있으면 그 값이 그대로 존중된다).
#[test]
fn atf_toggle_keys_legacy_missing_field_uses_default() {
    let yaml = r"
engine:
  auto_typefix:
    enabled: true
    forward: true
";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert_eq!(
        config.engine.auto_typefix.toggle_enabled_keys,
        vec!["Shift+F8"],
        "필드 부재 시 기본값(Shift+F8)으로 채워져야 함"
    );
    assert_eq!(config.engine.auto_typefix.toggle_forward_keys, [] as [std::string::String; 0]);
    assert_eq!(config.engine.auto_typefix.toggle_reverse_keys, [] as [std::string::String; 0]);
}

/// 명시적 빈 목록은 존중된다 — 핫키를 완전히 끄는 opt-out 경로.
#[test]
fn atf_toggle_keys_explicit_empty_is_respected() {
    let yaml = r"
engine:
  auto_typefix:
    toggle_enabled_keys: []
";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert!(
        config.engine.auto_typefix.toggle_enabled_keys.is_empty(),
        "명시적 빈 목록은 기본값으로 덮이면 안 됨"
    );
}

// ─────────────────────────────────────────────
// 음성 입력 토글 단축키 — 기본값 + 라운드트립 + 레거시 호환
// ─────────────────────────────────────────────

/// 기본값은 모든 플랫폼에서 `Ctrl+Shift+Insert` 이고, 엔진 파서가 그 표기를 받아들인다.
#[test]
fn voice_toggle_keys_default_is_ctrl_shift_insert() {
    let want = "Ctrl+Shift+Insert";
    assert_eq!(VoiceConfig::default().toggle_keys, vec![want]);
    assert_eq!(Config::default().engine.voice.toggle_keys, vec![want]);
    let hk = crate::input_engine::InputEngine::parse_atf_hotkey(want).expect("기본 표기는 파싱돼야 함");
    assert!(hk.mods.control && hk.mods.shift && !hk.mods.alt && !hk.mods.super_key);
    assert_eq!(hk.code, crate::keycode::KeyCode::Insert);
}

/// 값 설정이 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn voice_toggle_keys_serde_roundtrips() {
    let mut config = Config::default();
    config.engine.voice.toggle_keys = vec!["Super+F10".to_string(), "Ctrl+Alt+V".to_string()];
    let yaml = serde_json::to_string(&config).unwrap();
    let back: Config = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.engine.voice.toggle_keys, vec!["Super+F10", "Ctrl+Alt+V"]);
}

/// 레거시 YAML(`voice` 섹션 부재, 또는 섹션만 있고 필드 부재)도 기본값으로 로드된다.
#[test]
fn voice_toggle_keys_legacy_missing_field_uses_default() {
    let yaml = r"
engine:
  auto_typefix:
    enabled: true
";
    let want = "Ctrl+Shift+Insert";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert_eq!(config.engine.voice.toggle_keys, vec![want]);

    let yaml = "engine:\n  voice: {}\n";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert_eq!(config.engine.voice.toggle_keys, vec![want]);
}

/// 명시적 빈 목록은 존중된다 — 단축키를 완전히 끄는 opt-out 경로.
#[test]
fn voice_toggle_keys_explicit_empty_is_respected() {
    let yaml = "engine:\n  voice:\n    toggle_keys: []\n";
    let config: Config = serde_norway::from_str(yaml).unwrap();
    assert_eq!(config.engine.voice.toggle_keys, [] as [std::string::String; 0]);
}

/// 연산 장치: 기본 Auto, 레거시(필드 없음)→Auto, 라운드트립, 알 수 없는 값은 Auto.
#[test]
fn voice_backend_default_legacy_roundtrip_and_unknown() {
    assert_eq!(VoiceConfig::default().backend, VoiceBackend::Auto);
    let config: Config = serde_norway::from_str("engine:\n  voice: {}\n").unwrap();
    assert_eq!(config.engine.voice.backend, VoiceBackend::Auto);
    let config: Config =
        serde_norway::from_str("engine:\n  voice:\n    toggle_keys: []\n").unwrap();
    assert_eq!(config.engine.voice.backend, VoiceBackend::Auto);

    for b in [VoiceBackend::Auto, VoiceBackend::Gpu, VoiceBackend::Cpu] {
        let mut c = Config::default();
        c.engine.voice.backend = b;
        let yaml = serde_json::to_string(&c).unwrap();
        assert!(yaml.contains(&format!(r#""backend":"{}""#, b.as_str())), "{yaml}");
        let back: Config = serde_json::from_str(&yaml).unwrap();
        assert_eq!(back.engine.voice.backend, b);
        assert_eq!(VoiceBackend::parse(b.as_str()), Some(b));
    }
    assert_eq!(VoiceBackend::parse(" GPU "), Some(VoiceBackend::Gpu));
    assert_eq!(VoiceBackend::parse("npu"), None);
    // 알 수 없는 값은 오류가 아니라 Auto — 설정 전체가 손상 판정되지 않게 한다.
    let c: Config = serde_norway::from_str("engine:\n  voice:\n    backend: npu\n").unwrap();
    assert_eq!(c.engine.voice.backend, VoiceBackend::Auto);
}

/// 인식 모델: 기본 Auto, 레거시→Auto, 라운드트립(`.` 든 id 포함), 알 수 없는 값은 Auto.
#[test]
fn voice_model_default_legacy_roundtrip_and_unknown() {
    assert_eq!(VoiceConfig::default().model, VoiceModel::Auto);
    let config: Config = serde_norway::from_str("engine:\n  voice: {}\n").unwrap();
    assert_eq!(config.engine.voice.model, VoiceModel::Auto);

    for m in [
        VoiceModel::Auto,
        VoiceModel::CohereTranscribe2,
        VoiceModel::CohereTranscribe2Nano,
    ] {
        let mut c = Config::default();
        c.engine.voice.model = m.clone();
        let yaml = serde_json::to_string(&c).unwrap();
        assert!(yaml.contains(&format!(r#""model":"{}""#, m.as_str())), "{yaml}");
        let back: Config = serde_json::from_str(&yaml).unwrap();
        assert_eq!(back.engine.voice.model, m);
        assert_eq!(VoiceModel::parse(m.as_str()), Some(m));
    }
    assert_eq!(VoiceModel::parse(" Cohere-Transcribe-2.0 "), Some(VoiceModel::CohereTranscribe2));
    assert_eq!(VoiceModel::parse("gpt"), None);
    assert_eq!(VoiceModel::parse("whisper-turbo"), None);
    let c: Config = serde_norway::from_str("engine:\n  voice:\n    model: gpt\n").unwrap();
    assert_eq!(c.engine.voice.model, VoiceModel::Auto);
}

/// 옛 모델 id 는 `auto` 로 읽고, 설정의 다른 값은 그대로 남는다(잘못된 모델 값이 설정 전체를 초기화하면 안 된다).
#[test]
fn voice_engine_and_local_model_roundtrip() {
    assert_eq!(VoiceConfig::default().engine, VoiceEngine::Auto);
    let c: Config = serde_norway::from_str("engine:\n  voice:\n    model: auto\n").unwrap();
    assert_eq!(c.engine.voice.engine, VoiceEngine::Auto, "필드 부재는 auto");
    for e in VoiceEngine::ALL {
        assert_eq!(VoiceEngine::parse(e.as_str()), Some(e));
    }
    assert_eq!(VoiceEngine::parse(" Transcribe-CPP "), Some(VoiceEngine::TranscribeCpp));
    assert_eq!(VoiceEngine::parse("sherpa"), None);
    let c: Config =
        serde_norway::from_str("engine:\n  voice:\n    engine: no-such-engine\n    model: 3\n").unwrap();
    assert_eq!(c.engine.voice.engine, VoiceEngine::Auto);
    assert_eq!(c.engine.voice.model, VoiceModel::Auto, "문자열이 아닌 값도 auto");

    let m = VoiceModel::parse("LOCAL:My Model.gguf").unwrap();
    assert_eq!(m.as_str(), "local:My Model.gguf");
    assert_eq!(m.local_file(), Some("My Model.gguf"));
    assert_eq!(VoiceModel::parse("local:../x.gguf"), None);
    assert_eq!(VoiceModel::parse("local:"), None);
    for bad in [
        "D:evil.gguf",
        "a.gguf:stream",
        "a\nb.gguf",
        " lead.gguf",
        "notes.txt",
        "cohere-transcribe-2.0-Q4_K_M.gguf.27ce7f9d.part",
        ".hidden.gguf",
    ] {
        assert_eq!(VoiceModel::local(bad), None, "{bad:?}");
    }
    assert_eq!(VoiceModel::parse(&format!("local:{}.gguf", "a".repeat(260))), None);
    for y in ["engine:\n  voice:\n    engine:\n", "engine:\n  voice:\n    engine: 1\n", "engine:\n  voice:\n    engine: true\n"] {
        let c: Config = serde_norway::from_str(y).unwrap();
        assert_eq!(c.engine.voice.engine, VoiceEngine::Auto, "{y:?}");
    }
    let mut c = Config::default();
    c.engine.voice.engine = VoiceEngine::TranscribeCpp;
    c.engine.voice.model = m.clone();
    let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back.engine.voice.engine, VoiceEngine::TranscribeCpp);
    assert_eq!(back.engine.voice.model, m);
}

#[test]
fn voice_model_options_roundtrip_and_lenient() {
    let y = "engine:\n  voice:\n    model_options:\n      qwen3-asr-0.6b:\n        punctuation: strip_end\n        language: auto\n      local:Fun-ASR-MLT-Nano-2512-Q8_0.gguf:\n        itn: false\n      bad:\n        punctuation: nope\n        language: 3\n        itn: maybe\n      on-key:\n        itn: \"On\"\n";
    let c: Config = serde_norway::from_str(y).unwrap();
    let v = &c.engine.voice;
    assert_eq!(v.options_for("qwen3-asr-0.6b").punctuation, Punctuation::StripEnd);
    assert_eq!(v.options_for("qwen3-asr-0.6b").language, VoiceLanguage::Auto);
    assert_eq!(v.options_for("local:Fun-ASR-MLT-Nano-2512-Q8_0.gguf").itn, Some(false));
    // 알 수 없는 값은 기본값(문장부호 그대로·한국어·모델 기본 ITN)
    assert!(v.options_for("bad").is_default(), "{:?}", v.options_for("bad"));
    assert!(v.options_for("없는-모델").is_default());
    // CLI 표기(on/off, 대소문자 무시)도 읽는다
    assert_eq!(v.options_for("on-key").itn, Some(true));
    let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back.engine.voice.model_options, c.engine.voice.model_options);
    // 기본값으로 되돌리면 항목이 빠지고, 모두 빠지면 설정 파일에 키가 남지 않는다
    let mut v = VoiceConfig::default();
    v.set_options_for("x", VoiceModelOptions { punctuation: Punctuation::StripAll, ..Default::default() });
    assert_eq!(v.model_options.len(), 1);
    v.set_options_for("x", VoiceModelOptions::default());
    assert!(v.model_options.is_empty());
    assert!(!serde_json::to_string(&v).unwrap().contains("model_options"));
}

#[test]
fn voice_model_old_ids_load_as_auto_keeping_other_keys() {
    // qwen3-asr-0.6b 는 0.5.0 에서 빠졌다가 같은 기본판으로 다시 들어와 그대로 읽힌다(아래).
    for old in [
        "whisper-turbo",
        "whisper-turbo-ko-dys",
        "qwen3-asr-0.6b-ko-dys",
        "zipformer-korean-2024-06-24",
        "dolphin-small-2025-04-02",
    ] {
        let y = format!(
            "engine:\n  voice:\n    model: {old}\n    backend: cpu\n    bar_visible: false\n    key_interrupt: continue\n    toggle_keys: [\"Super+F10\"]\n"
        );
        let c: Config = serde_norway::from_str(&y).unwrap();
        assert_eq!(c.engine.voice.model, VoiceModel::Auto, "{old}");
        assert_eq!(c.engine.voice.backend, VoiceBackend::Cpu, "{old}");
        assert!(!c.engine.voice.bar_visible, "{old}");
        assert_eq!(c.engine.voice.key_interrupt, VoiceKeyInterrupt::Continue, "{old}");
        assert_eq!(c.engine.voice.toggle_keys, vec!["Super+F10".to_string()], "{old}");
    }
    // 모델이 빠진 엔진은 자동으로 읽는다(2026-12-19 Zipformer·Dolphin 제외 뒤 sherpa-onnx)
    let c: Config = serde_norway::from_str("engine:\n  voice:\n    engine: sherpa-onnx\n").unwrap();
    assert_eq!(c.engine.voice.engine, VoiceEngine::Auto);
    let c: Config = serde_norway::from_str("engine:\n  voice:\n    model: qwen3-asr-0.6b\n").unwrap();
    assert_eq!(c.engine.voice.model.as_str(), "qwen3-asr-0.6b");
}

/// 키 입력 시 동작: 기본 Stop, 레거시→Stop, 라운드트립, 알 수 없는 값은 Stop.
#[test]
fn voice_key_interrupt_default_legacy_roundtrip_and_unknown() {
    assert_eq!(VoiceConfig::default().key_interrupt, VoiceKeyInterrupt::Stop);
    let c: Config = serde_norway::from_str("engine:\n  voice: {}\n").unwrap();
    assert_eq!(c.engine.voice.key_interrupt, VoiceKeyInterrupt::Stop);
    for k in [VoiceKeyInterrupt::Stop, VoiceKeyInterrupt::Continue] {
        let mut c = Config::default();
        c.engine.voice.key_interrupt = k;
        let yaml = serde_json::to_string(&c).unwrap();
        assert!(yaml.contains(&format!(r#""key_interrupt":"{}""#, k.as_str())), "{yaml}");
        let back: Config = serde_json::from_str(&yaml).unwrap();
        assert_eq!(back.engine.voice.key_interrupt, k);
        assert_eq!(VoiceKeyInterrupt::parse(k.as_str()), Some(k));
    }
    assert_eq!(VoiceKeyInterrupt::parse(" Continue "), Some(VoiceKeyInterrupt::Continue));
    assert_eq!(VoiceKeyInterrupt::parse("pause"), None);
    let c: Config =
        serde_norway::from_str("engine:\n  voice:\n    key_interrupt: pause\n").unwrap();
    assert_eq!(c.engine.voice.key_interrupt, VoiceKeyInterrupt::Stop);
    let c: Config =
        serde_norway::from_str("engine:\n  voice:\n    key_interrupt: continue\n").unwrap();
    assert_eq!(c.engine.voice.key_interrupt, VoiceKeyInterrupt::Continue);
}

/// 막대 표시·신호음·마이크: 기본값, 레거시(필드 없음)→기본, 라운드트립, 알 수 없는 값 무시.
#[test]
fn voice_bar_beep_microphone_default_legacy_roundtrip() {
    let d = VoiceConfig::default();
    assert!(d.bar_visible);
    assert!(d.beep);
    assert_eq!(d.microphone, "");
    let c: Config = serde_norway::from_str("engine:\n  voice: {}\n").unwrap();
    assert!(c.engine.voice.bar_visible && c.engine.voice.beep);
    assert_eq!(c.engine.voice.microphone, "");
    let c: Config =
        serde_norway::from_str("engine:\n  voice:\n    backend: gpu\n").unwrap();
    assert!(c.engine.voice.bar_visible && c.engine.voice.beep);

    let mut c = Config::default();
    c.engine.voice.bar_visible = false;
    c.engine.voice.beep = false;
    c.engine.voice.microphone = "alsa_input.usb-Mic.analog-stereo".to_string();
    let yaml = serde_json::to_string(&c).unwrap();
    let back: Config = serde_json::from_str(&yaml).unwrap();
    assert!(!back.engine.voice.bar_visible);
    assert!(!back.engine.voice.beep);
    assert_eq!(back.engine.voice.microphone, "alsa_input.usb-Mic.analog-stereo");
    // 모르는 키(미래 버전)가 있어도 읽힌다 — 손상 판정으로 초기화되지 않게.
    let c: Config = serde_norway::from_str(
        "engine:\n  voice:\n    future_key: 1\n    beep: false\n",
    )
    .unwrap();
    assert!(!c.engine.voice.beep);
}

// ─────────────────────────────────────────────
// layout_rule_sets 캐시 동작 — switch_layout / cache_active_rule_sets
// ─────────────────────────────────────────────

#[test]
fn switch_layout_caches_old_and_restores_new() {
    // A에서 토글 후 B로 전환 → A의 상태가 캐시에 보존되어야 한다.
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.active_rule_sets = Some(vec!["a_set".to_string()]);
    kc.switch_layout("ko_3bul390", None);

    assert_eq!(kc.layout, "ko_3bul390");
    // 새 자판은 캐시 없으므로 None (프로필 기본값 사용).
    assert_eq!(kc.active_rule_sets, None);
    // 이전 자판 상태는 캐시에 보존.
    assert_eq!(
        kc.layout_rule_sets.get("ko_2bulstd"),
        Some(&vec!["a_set".to_string()])
    );
}

#[test]
fn switch_layout_restores_cached_state_on_return() {
    // A → B → A 왕복 시 A의 상태가 복원되어야 한다.
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.active_rule_sets = Some(vec!["a_set".to_string()]);
    kc.switch_layout("ko_3bul390", None);
    // B에서 다른 상태로 토글.
    kc.active_rule_sets = Some(vec!["b_set".to_string()]);
    kc.cache_active_rule_sets();
    // 다시 A로.
    kc.switch_layout("ko_2bulstd", None);

    assert_eq!(kc.layout, "ko_2bulstd");
    assert_eq!(
        kc.active_rule_sets,
        Some(vec!["a_set".to_string()]),
        "A로 돌아왔을 때 A의 활성 룰셋 상태가 복원되어야 함"
    );
    // B의 캐시도 보존되어야 함 (다음에 B로 갈 때 사용).
    assert_eq!(
        kc.layout_rule_sets.get("ko_3bul390"),
        Some(&vec!["b_set".to_string()])
    );
}

#[test]
fn switch_layout_preserves_explicit_all_off() {
    // Some(vec![]) (명시 All OFF) 의도가 캐시 → 복원 시 보존되어야 한다.
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.active_rule_sets = Some(Vec::new()); // 명시 All OFF
    kc.switch_layout("ko_3bul390", None);
    kc.switch_layout("ko_2bulstd", None);

    assert_eq!(
        kc.active_rule_sets,
        Some(Vec::<String>::new()),
        "명시 All OFF 의도가 자판 왕복 후에도 보존"
    );
}

#[test]
fn switch_layout_does_not_cache_none() {
    // None(프로필 기본값 사용)은 캐시하지 않는다 — 캐시되면 다음에 None을 못 만듦.
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.active_rule_sets = None;
    kc.switch_layout("ko_3bul390", None);

    assert!(
        kc.layout_rule_sets.is_empty(),
        "None은 캐시되지 않아야 함 (의미상 '캐시 없음 = 프로필 기본')"
    );
}

#[test]
fn switch_layout_same_name_is_noop() {
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.active_rule_sets = Some(vec!["x".to_string()]);
    let before = kc.layout_rule_sets.clone();
    kc.switch_layout("ko_2bulstd", None);
    assert_eq!(kc.layout_rule_sets, before);
    assert_eq!(kc.active_rule_sets, Some(vec!["x".to_string()]));
}

#[test]
fn switch_layout_filters_stale_rule_set_names() {
    // 캐시된 이름 중 새 프로필에 없는 것은 정리.
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.layout_rule_sets.insert(
        "ko_3bul390".to_string(),
        vec!["valid".to_string(), "stale".to_string()],
    );
    let valid_names = vec!["valid".to_string(), "other".to_string()];
    kc.switch_layout("ko_3bul390", Some(&valid_names));
    assert_eq!(kc.active_rule_sets, Some(vec!["valid".to_string()]));
}

#[test]
fn cache_active_rule_sets_writes_some_removes_none() {
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_2bulstd".to_string();
    kc.active_rule_sets = Some(vec!["x".to_string()]);
    kc.cache_active_rule_sets();
    assert_eq!(
        kc.layout_rule_sets.get("ko_2bulstd"),
        Some(&vec!["x".to_string()])
    );
    // None으로 되돌리면 캐시 entry 제거.
    kc.active_rule_sets = None;
    kc.cache_active_rule_sets();
    assert!(!kc.layout_rule_sets.contains_key("ko_2bulstd"));
}

#[test]
fn korean_config_serde_roundtrips_layout_rule_sets() {
    let mut kc = KoreanConfig::default();
    kc.layout = "ko_3bul390".to_string();
    kc.layout_rule_sets
        .insert("ko_2bulstd".to_string(), vec!["a".to_string()]);
    kc.layout_rule_sets
        .insert("ko_3bul390".to_string(), vec!["b".to_string(), "c".to_string()]);
    let yaml = serde_json::to_string(&kc).unwrap();
    let back: KoreanConfig = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.layout_rule_sets.len(), 2);
    assert_eq!(
        back.layout_rule_sets.get("ko_2bulstd"),
        Some(&vec!["a".to_string()])
    );
}

#[test]
fn korean_config_empty_layout_rule_sets_skips_field_in_yaml() {
    let kc = KoreanConfig::default();
    assert!(kc.layout_rule_sets.is_empty());
    let yaml = serde_json::to_string(&kc).unwrap();
    assert!(
        !yaml.contains("layout_rule_sets"),
        "빈 BTreeMap일 때 YAML에 layout_rule_sets 키 없어야 함: {yaml}"
    );
}

/// 명시적 빈 list (`active_rule_sets: []`)는 `Some(vec![])`로 로드되어
/// "모두 OFF" 의도로 해석된다.
#[test]
fn korean_config_explicit_empty_list_is_some_empty() {
    let yaml = r"
layout: ko_2bulstd
preedit_johab: false
word_commit: false
active_rule_sets: []
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.active_rule_sets, Some(Vec::<String>::new()));
}

#[test]
fn korean_config_legacy_yaml_enum_variant_normalized() {
    // Phase 4 이전 포맷 (`layout: Dubeolsik`)도 로드 가능 — 자동 정식 이름 승격.
    let yaml = r"
layout: Dubeolsik
preedit_johab: false
word_commit: false
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(kc.layout, "ko_2bulstd");
    assert_eq!(kc.active_rule_sets, None);
    assert_eq!(kc.effective_layout_name(), "ko_2bulstd");
}

#[test]
fn korean_config_legacy_custom_layout_overrides_layout() {
    // Phase 4b 포맷 (`layout: Dubeolsik, custom_layout: "my_x"`) 흡수.
    let yaml = r"
layout: Dubeolsik
custom_layout: my_custom
preedit_johab: false
word_commit: false
";
    let kc: KoreanConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(
        kc.layout, "my_custom",
        "custom_layout이 Some이면 layout을 덮어씀"
    );
}

#[test]
fn test_input_category() {
    let korean = InputCategory::Korean;
    let english = InputCategory::English;
    assert_ne!(korean, english);
}

// === Config 직렬화/역직렬화 테스트 ===

#[test]
fn test_config_serialize_deserialize() {
    let config = Config::default();
    let yaml = serde_json::to_string(&config).unwrap();
    let deserialized: Config = serde_json::from_str(&yaml).unwrap();
    assert_eq!(
        deserialized.engine.default_category,
        config.engine.default_category
    );
    assert_eq!(
        deserialized.engine.korean.layout,
        config.engine.korean.layout
    );
    assert_eq!(
        deserialized.engine.english.layout,
        config.engine.english.layout
    );
    assert_eq!(deserialized.engine.mode_sharing, config.engine.mode_sharing);
}

#[test]
fn test_config_save_and_load() {
    let config = Config::default();
    let dir = std::env::temp_dir().join("unim_test_config");
    let path = dir.join("test_config.yaml");

    config.save_to_path(&path).unwrap();
    let loaded = Config::load_from_path(&path).unwrap();

    assert_eq!(loaded.engine.korean.layout, config.engine.korean.layout);
    assert_eq!(loaded.engine.toggle_keys, config.engine.toggle_keys);

    // 정리
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_config_load_nonexistent() {
    let path = PathBuf::from("/tmp/unim_nonexistent_config_12345.yaml");
    let result = Config::load_from_path(&path);
    assert!(result.is_err());
}

#[test]
fn test_config_load_invalid_yaml() {
    let dir = std::env::temp_dir().join("unim_test_invalid");
    let path = dir.join("bad_config.yaml");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&path, "{{{{invalid yaml").unwrap();

    let result = Config::load_from_path(&path);
    assert!(result.is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

/// GAP-config-durability-and-write-races-01: 파싱 실패 시 기본값으로 덮어쓰기
/// 전에 손상 파일을 `<path>.corrupt-<ts>` 로 백업해야 한다.
#[test]
fn test_handle_load_error_backs_up_corrupt_file_before_overwrite() {
    let dir = std::env::temp_dir().join("unim_test_corrupt_backup");
    let path = dir.join("bad_config.yaml");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&path, "{{{{invalid yaml").unwrap();

    let error = Config::load_from_path(&path).unwrap_err();
    assert!(matches!(error, ConfigError::ParseError(_)));

    // 손상 복구 경로를 그대로 태운다 (load_from_default_path와 동일 로직).
    let (_recovered, _) = Config::handle_load_error(&path, &error);

    // 원본은 기본값으로 덮어써졌어야 하고, 손상 시점 원본은 백업으로 남아야 한다.
    let backup_exists = fs::read_dir(&dir)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("bad_config.yaml.corrupt-")
        });
    assert!(backup_exists, "손상된 설정 파일 백업이 생성되지 않음");

    let backed_up_content = fs::read_dir(&dir)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("bad_config.yaml.corrupt-")
        })
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .unwrap();
    assert_eq!(backed_up_content, "{{{{invalid yaml");

    let _ = std::fs::remove_dir_all(&dir);
}

/// MINOR(검증자 지적): 손상 백업 후 기본값 저장이 계속 실패하는 환경에서는
/// 기동할 때마다 `.corrupt-*` 가 하나씩 늘어날 수 있다. `MAX_CORRUPT_BACKUPS`
/// 를 넘으면 오래된 것부터(mtime 기준) 정리해 무한 누적을 막는다.
#[test]
fn test_prune_corrupt_backups_caps_count_and_keeps_newest() {
    let dir = std::env::temp_dir().join("unim_test_corrupt_prune");
    let _ = std::fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");

    // MAX_CORRUPT_BACKUPS(3)보다 많은 5개를 mtime 순서를 명확히 두고 생성.
    let mut backup_paths = Vec::new();
    for i in 0..5u64 {
        let backup = path.with_extension(format!("json.corrupt-{i}"));
        fs::write(&backup, format!("backup-{i}")).unwrap();
        let mtime = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000 + i);
        // Windows 는 `SetFileTime` 에 쓰기 권한 핸들을 요구한다 — 읽기 전용
        // `File::open` 으로는 ERROR_ACCESS_DENIED(5) 가 난다.
        let file = std::fs::OpenOptions::new().write(true).open(&backup).unwrap();
        file.set_modified(mtime).unwrap();
        backup_paths.push(backup);
    }

    Config::prune_corrupt_backups(&path);

    let remaining: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("config.json.corrupt-"))
        .collect();

    assert_eq!(
        remaining.len(),
        Config::MAX_CORRUPT_BACKUPS,
        "MAX_CORRUPT_BACKUPS 개까지만 남아야 함: {remaining:?}"
    );
    // 가장 오래된 2개(인덱스 0, 1)는 지워지고 최신 3개(2, 3, 4)만 남아야 함.
    assert!(!remaining.contains(&"config.json.corrupt-0".to_string()));
    assert!(!remaining.contains(&"config.json.corrupt-1".to_string()));
    assert!(remaining.contains(&"config.json.corrupt-4".to_string()));

    let _ = std::fs::remove_dir_all(&dir);
}

fn load_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("unim_load_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// 기본값과 다른 설정 파일을 만들고 그 내용을 돌려준다.
fn write_custom_config(path: &Path) -> String {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    config.save_to_path(path).unwrap();
    fs::read_to_string(path).unwrap()
}

/// 읽기 오류(잠김·권한 등)에서는 파일을 건드리지 않고, 그 기본값의 저장도 막는다.
#[test]
fn test_read_error_never_overwrites_config() {
    let dir = load_test_dir("read_err");
    let path = dir.join("config.json");
    let original = write_custom_config(&path);

    for msg in [
        "The process cannot access the file because it is being used by another process. (os error 32)",
        "Too many open files (os error 24)",
        "Permission denied (os error 13)",
    ] {
        let (mut config, status) = Config::handle_load_error(&path, &ConfigError::IoError(msg.to_string()));
        assert!(matches!(status, ConfigLoadStatus::Unreadable { .. }), "{msg}");
        assert!(config.load_failed && config.needs_reload(), "{msg}");
        // 읽고 → 한 항목 바꾸고 → 저장하는 호출자(CLI·단축키·설정 창)도 원본을 덮지 못한다.
        config.engine.auto_typefix.enabled = false;
        assert!(config.clone().save_to_path(&path).is_err(), "{msg}");
        assert_eq!(fs::read_to_string(&path).unwrap(), original, "{msg}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// 실제 읽기 오류(설정 자리에 폴더가 있음)를 로더 전체 경로로 태운다.
#[test]
fn test_unreadable_path_goes_through_loader_untouched() {
    let dir = load_test_dir("is_dir");
    let path = dir.join("config.json");
    fs::create_dir(&path).unwrap();
    let (config, status) = Config::load_or_recover(&path);
    assert!(config.load_failed);
    assert!(matches!(status, ConfigLoadStatus::Unreadable { .. }));
    assert!(path.is_dir());
    let _ = fs::remove_dir_all(&dir);
}

/// 다른 프로그램이 파일을 독점으로 잡은 Windows 공유 위반을 그대로 재현한다.
#[cfg(windows)]
#[test]
fn test_sharing_violation_keeps_config() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = load_test_dir("sharing");
    let path = dir.join("config.json");
    let original = write_custom_config(&path);

    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let (config, status) = Config::load_or_recover(&path);
    assert!(config.load_failed);
    assert!(matches!(status, ConfigLoadStatus::Unreadable { .. }));
    drop(lock);

    assert!(config.save_to_path(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    // 잠금이 풀리면 정상으로 돌아온다.
    let (config, status) = Config::load_or_recover(&path);
    assert!(!config.load_failed);
    assert_eq!(status, ConfigLoadStatus::Fresh);
    assert_eq!(config.engine.korean.layout, "ko_3bul390");
    let _ = fs::remove_dir_all(&dir);
}

/// 최초 실행: 파일이 없으면 기본 파일을 만들고 저장도 된다(OS 언어와 무관).
#[test]
fn test_missing_config_is_created() {
    let dir = load_test_dir("missing");
    let path = dir.join("unim").join("config.json");
    let (config, status) = Config::load_or_recover(&path);
    assert_eq!(status, ConfigLoadStatus::Fresh);
    assert!(!config.load_failed && config.last_modified.is_some());
    assert!(path.exists());
    config.save_to_path(&path).unwrap();
    let _ = fs::remove_dir_all(&dir);
}

/// "없음" 판정 뒤 다른 프로세스가 먼저 만든 파일은 덮지 않고 읽는다.
#[test]
fn test_missing_then_created_by_other_process_is_not_overwritten() {
    let dir = load_test_dir("race");
    let path = dir.join("config.json");
    let original = write_custom_config(&path);
    let (config, _) = Config::handle_load_error(&path, &ConfigError::NotFound("없음".to_string()));
    assert_eq!(config.engine.korean.layout, "ko_3bul390");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let _ = fs::remove_dir_all(&dir);
}

/// UTF-8 이 아닌 파일은 손상으로 보고 백업한 뒤 되돌린다.
#[test]
fn test_non_utf8_config_is_backed_up() {
    let dir = load_test_dir("cp949");
    let path = dir.join("config.json");
    let bytes = [0xb0, 0xa1, 0xb3, 0xaa];
    fs::write(&path, bytes).unwrap();
    let (config, status) = Config::load_or_recover(&path);
    assert!(!config.load_failed);
    assert!(matches!(status, ConfigLoadStatus::Recovered { .. }));
    let backup = fs::read_dir(&dir)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .find(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .expect("백업이 있어야 한다");
    assert_eq!(fs::read(backup.path()).unwrap(), bytes);
    let _ = fs::remove_dir_all(&dir);
}

/// 백업하지 못한 손상 파일은 덮어쓰지 않는다. 이름이 길어 `.corrupt-*` 를 붙일 수 없게 만든다.
#[cfg(unix)]
#[test]
fn test_corrupt_without_backup_is_not_overwritten() {
    let dir = load_test_dir("no_backup");
    let path = dir.join(format!("{}.json", "c".repeat(240)));
    fs::write(&path, "{broken").unwrap();
    let (config, status) = Config::load_or_recover(&path);
    assert!(config.load_failed);
    assert!(matches!(status, ConfigLoadStatus::Unreadable { .. }));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
    let _ = fs::remove_dir_all(&dir);
}

/// 옛 config.yaml 을 읽지 못한 동안 기본값 config.json 을 만들면 옛 설정이 영영 옮겨지지 않는다.
#[test]
fn test_unreadable_legacy_yaml_does_not_create_default_json() {
    let dir = load_test_dir("yaml_locked");
    let path = dir.join("config.json");
    let yaml = dir.join("config.yaml");
    fs::create_dir(&yaml).unwrap();
    let (config, _) = Config::load_or_recover(&path);
    assert!(config.load_failed);
    assert!(!path.exists(), "기본값 파일이 생기면 안 된다");

    // 읽을 수 있게 되면 옛 설정이 옮겨진다.
    fs::remove_dir(&yaml).unwrap();
    fs::write(&yaml, "engine:\n  korean:\n    layout: ko_3bul390\n").unwrap();
    let (config, _) = Config::load_or_recover(&path);
    assert_eq!(config.engine.korean.layout, "ko_3bul390");
    assert!(path.exists());
    let _ = fs::remove_dir_all(&dir);
}

// === Config needs_reload 테스트 ===

#[test]
fn test_config_needs_reload_no_mtime() {
    let config = Config {
        last_modified: None,
        ..Config::default()
    };
    // mtime이 None이면 reload 필요 (파일이 존재할 경우)
    // 파일 경로가 없으면 false 반환
    let _ = config.needs_reload();
}

// === 레이아웃 enum 테스트 ===

#[test]
fn test_korean_layout_builtins() {
    let all = KOREAN_LAYOUT_BUILTINS;
    assert_eq!(all.len(), 5);
    assert!(all.contains(&"ko_2bulstd"));
    assert!(all.contains(&"ko_2bul_noshift"));
    assert_eq!(normalize_korean_layout_name("2bul_noshift"), "ko_2bul_noshift");
    assert_eq!(korean_layout_display_name("ko_2bul_noshift"), "두벌식 순아래");
    // "noshift" 는 세벌식 순아래 별칭. 두벌식 순아래를 세벌식으로 보면 안 된다.
    assert!(!is_sebeolsik_layout("ko_2bul_noshift"));
    assert!(!is_sebeolsik_layout("2bul_noshift"));
    assert!(all.contains(&"ko_3bul390"));
    assert!(all.contains(&"ko_3bul391"));
    assert!(all.contains(&"ko_3bul_noshift"));
    // 0.2.0+: ko_3bul_qwerty는 빌트인 아님 (연구 자료로만 보존)
    assert!(!all.contains(&"ko_3bul_qwerty"));
}

#[test]
fn test_english_layout_builtins() {
    let all = ENGLISH_LAYOUT_BUILTINS;
    assert_eq!(all.len(), 5);
    assert!(all.contains(&"qwerty"));
    assert!(all.contains(&"colemak_dh"));
}

#[test]
fn test_english_layout_keymap_name() {
    assert_eq!(english_layout_keymap_name("dvorak"), "en_dvorak");
    assert_eq!(english_layout_keymap_name("colemak"), "en_colemak");
    assert_eq!(english_layout_keymap_name("colemak_dh"), "en_colemak_dh");
    assert_eq!(english_layout_keymap_name("workman"), "en_workman");
    // 레거시 enum 이름 → 소문자 승격
    assert_eq!(english_layout_keymap_name("Dvorak"), "en_dvorak");
}

#[test]
fn test_english_layout_top_row_labels() {
    assert_eq!(english_layout_top_row_labels("qwerty"), "QWERTYUIO");
    assert_eq!(english_layout_top_row_labels("dvorak"), "',.PYFGCR");
    assert_eq!(english_layout_top_row_labels("colemak"), "QWFPGJLUY");
}

#[test]
fn normalize_english_layout_name_handles_legacy() {
    assert_eq!(normalize_english_layout_name("Qwerty"), "qwerty");
    assert_eq!(normalize_english_layout_name("ColemakDh"), "colemak_dh");
    assert_eq!(normalize_english_layout_name("colemak-dh"), "colemak_dh");
    assert_eq!(normalize_english_layout_name("workman"), "workman");
    // 사용자 프로필 pass-through
    assert_eq!(normalize_english_layout_name("my_dvorak"), "my_dvorak");
}

#[test]
fn english_config_legacy_yaml_enum_variant_normalized() {
    // 레거시 `layout: Qwerty` 포맷 로드 → 정식 소문자 이름으로 승격.
    let yaml = r"
layout: Qwerty
preferred_direct: true
";
    let ec: EnglishConfig = serde_norway::from_str(yaml).unwrap();
    assert_eq!(ec.layout, "qwerty");

    let yaml2 = r"
layout: ColemakDh
preferred_direct: false
";
    let ec2: EnglishConfig = serde_norway::from_str(yaml2).unwrap();
    assert_eq!(ec2.layout, "colemak_dh");
}

#[test]
fn test_mode_sharing_all() {
    let all = ModeSharingMode::all();
    assert_eq!(all.len(), 2);
}

#[test]
fn test_mode_sharing_display_name() {
    assert_ne!(ModeSharingMode::Global.display_name(), "");
    assert_ne!(ModeSharingMode::PerApp.display_name(), "");
}

// === KoreanConfig 모아치기 설정 테스트 ===

#[test]
fn default_chord_window_unset() {
    let config = Config::default();
    assert_eq!(
        config.engine.korean.chord_window_ms, None,
        "chord_window_ms default must be None (OPT-IN OFF)"
    );
    assert_eq!(
        config.engine.korean.bidirectional_combine, None,
        "bidirectional_combine default must be None"
    );
}

#[test]
fn vowel_pull_stretch_cancel_default_and_deserialize() {
    assert!(Config::default().engine.korean.vowel_pull.stretch_cancel);
    // 키 없음 → true
    let c: Config = serde_norway::from_str("engine:\n  korean:\n    layout: ko_2bulstd\n").unwrap();
    assert!(c.engine.korean.vowel_pull.stretch_cancel);
    let c: Config = serde_norway::from_str("engine:\n  korean:\n    vowel_pull: {}\n").unwrap();
    assert!(c.engine.korean.vowel_pull.stretch_cancel);
    // 명시 false
    let c: Config = serde_norway::from_str(
        "engine:\n  korean:\n    vowel_pull:\n      stretch_cancel: false\n",
    )
    .unwrap();
    assert!(!c.engine.korean.vowel_pull.stretch_cancel);
    // 왕복
    let y = serde_json::to_string(&c).unwrap();
    let c2: Config = serde_json::from_str(&y).unwrap();
    assert!(!c2.engine.korean.vowel_pull.stretch_cancel);
}

#[test]
fn unpack_lone_double_default_and_roundtrip() {
    use super::UnpackLoneDouble as U;
    let from = |y: &str| serde_norway::from_str::<Config>(y).unwrap().engine.korean;
    // 키 없음 → layout
    assert_eq!(Config::default().engine.korean.unpack_lone_double, U::Layout);
    assert_eq!(from("engine:\n  korean:\n    layout: ko_2bulstd\n").unpack_lone_double, U::Layout);
    // 3상태 직렬화·역직렬화
    for (word, v) in [("layout", U::Layout), ("on", U::On), ("off", U::Off)] {
        let k = from(&format!("engine:\n  korean:\n    unpack_lone_double: {word}\n"));
        assert_eq!(k.unpack_lone_double, v);
        assert_eq!(v.as_str(), word);
        assert_eq!(U::parse(word), Some(v));
        let mut c = Config::default();
        c.engine.korean.unpack_lone_double = v;
        let y = serde_json::to_string(&c).unwrap();
        assert!(y.contains(&format!(r#""unpack_lone_double":"{word}""#)), "{y}");
        assert_eq!(from(&y).unpack_lone_double, v);
    }
    assert_eq!(U::parse("ON"), Some(U::On));
    assert_eq!(U::parse("x"), None);
    assert_eq!(U::Layout.as_override(), None);
    assert_eq!(U::On.as_override(), Some(true));
    assert_eq!(U::Off.as_override(), Some(false));
}

#[test]
fn unpack_lone_double_migrates_legacy_key() {
    use super::UnpackLoneDouble as U;
    let from = |y: &str| serde_norway::from_str::<Config>(y).unwrap().engine.korean;
    let legacy = |v: &str| format!("engine:\n  korean:\n    vowel_pull:\n      unpack_lone_on_space: {v}\n");
    // true → on
    let k = from(&legacy("true"));
    assert_eq!(k.unpack_lone_double, U::On);
    assert!(k.vowel_pull.stretch_cancel);
    // false → 옮기지 않음(layout 유지)
    assert_eq!(from(&legacy("false")).unpack_lone_double, U::Layout);
    // 새 키가 명시돼 있으면 새 키가 이긴다(`layout` 명시도 마찬가지).
    let k = from(&format!("{}    unpack_lone_double: off\n", legacy("true")));
    assert_eq!(k.unpack_lone_double, U::Off);
    let kl = from(&format!("{}    unpack_lone_double: layout\n", legacy("true")));
    assert_eq!(kl.unpack_lone_double, U::Layout);
    // 옛 키는 다시 저장하지 않는다.
    let mut c = Config::default();
    c.engine.korean = k;
    let y = serde_json::to_string(&c).unwrap();
    assert!(!y.contains("unpack_lone_on_space"), "{y}");
}

#[test]
fn validate_chord_window_range() {
    // OK cases
    assert!(KoreanConfig::validate_chord_window_ms(None).is_ok());
    assert!(KoreanConfig::validate_chord_window_ms(Some(0)).is_ok());
    assert!(KoreanConfig::validate_chord_window_ms(Some(10)).is_ok());
    assert!(KoreanConfig::validate_chord_window_ms(Some(60)).is_ok());
    assert!(KoreanConfig::validate_chord_window_ms(Some(150)).is_ok());
    assert!(KoreanConfig::validate_chord_window_ms(Some(200)).is_ok());
    // Err cases
    assert!(KoreanConfig::validate_chord_window_ms(Some(1)).is_err());
    assert!(KoreanConfig::validate_chord_window_ms(Some(9)).is_err());
    assert!(KoreanConfig::validate_chord_window_ms(Some(201)).is_err());
    assert!(KoreanConfig::validate_chord_window_ms(Some(65535)).is_err());
}

// === EngineConfig 기본값 테스트 ===

#[test]
fn test_engine_config_defaults() {
    let config = EngineConfig::default();
    assert_eq!(config.toggle_keys, vec!["Korean", "RightAlt"]);
    assert_eq!(config.hanja_keys, vec!["Hanja", "F9"]);
    assert_eq!(config.mode_sharing, ModeSharingMode::Global);
}

// === Custom config 직렬화 테스트 ===

#[test]
fn test_config_custom_values() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    config.engine.english.layout = "dvorak".to_string();
    config.engine.mode_sharing = ModeSharingMode::PerApp;

    let yaml = serde_json::to_string(&config).unwrap();
    let loaded: Config = serde_json::from_str(&yaml).unwrap();

    assert_eq!(loaded.engine.korean.layout, "ko_3bul390");
    assert_eq!(loaded.engine.english.layout, "dvorak");
    assert_eq!(loaded.engine.mode_sharing, ModeSharingMode::PerApp);
}

// === AutoTypeFix 기본값/범위 테스트 ===

#[test]
fn test_auto_typefix_defaults() {
    let c = AutoTypeFixConfig::default();
    assert!(c.enabled);
    assert_eq!(c.forward_time_window_ms, 5000);
    assert_eq!(c.reverse_time_window_ms, 5000);
    assert_eq!(c.kor_syllable_threshold, 2);
    assert_eq!(c.eng_word_min_length, 5);
    assert!(c.forward);
    assert!(c.reverse);
    assert!(c.suppress.english_word);
    assert!(c.suppress.complete_syllable);
    assert!(c.suppress.rollback);
    assert_eq!(c.tentative_expiry_hours, 4);
    assert_eq!(c.observation_timeout_secs, 10);
}

#[test]
fn test_auto_typefix_clamp_expiry() {
    let mut c = AutoTypeFixConfig {
        tentative_expiry_hours: 500,
        ..Default::default()
    };
    c.clamp_ranges();
    assert_eq!(c.tentative_expiry_hours, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX);

    let mut c = AutoTypeFixConfig {
        tentative_expiry_hours: 0,
        ..Default::default()
    };
    c.clamp_ranges();
    assert_eq!(c.tentative_expiry_hours, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN);

    let mut c = AutoTypeFixConfig {
        observation_timeout_secs: 99,
        ..Default::default()
    };
    c.clamp_ranges();
    assert_eq!(
        c.observation_timeout_secs,
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX
    );

    let mut c = AutoTypeFixConfig {
        observation_timeout_secs: 0,
        ..Default::default()
    };
    c.clamp_ranges();
    assert_eq!(
        c.observation_timeout_secs,
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN
    );
}

#[test]
fn test_auto_typefix_clamp() {
    let mut c = AutoTypeFixConfig {
        kor_syllable_threshold: 10,
        eng_word_min_length: 1,
        forward_time_window_ms: 100,
        reverse_time_window_ms: 100,
        ..Default::default()
    };
    c.clamp_ranges();
    assert_eq!(c.kor_syllable_threshold, AUTO_TYPEFIX_KOR_THRESHOLD_MAX);
    assert_eq!(c.eng_word_min_length, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN);
    assert_eq!(c.forward_time_window_ms, AUTO_TYPEFIX_TIME_WINDOW_MIN);
    assert_eq!(c.reverse_time_window_ms, AUTO_TYPEFIX_TIME_WINDOW_MIN);

    let mut c2 = AutoTypeFixConfig {
        kor_syllable_threshold: 0,
        eng_word_min_length: 99,
        forward_time_window_ms: 99999,
        reverse_time_window_ms: 99999,
        ..Default::default()
    };
    c2.clamp_ranges();
    assert_eq!(c2.kor_syllable_threshold, AUTO_TYPEFIX_KOR_THRESHOLD_MIN);
    assert_eq!(c2.eng_word_min_length, AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX);
    assert_eq!(c2.forward_time_window_ms, AUTO_TYPEFIX_TIME_WINDOW_MAX);
    assert_eq!(c2.reverse_time_window_ms, AUTO_TYPEFIX_TIME_WINDOW_MAX);
}

/// 구(旧) config.json (신규 필드 없음) 파싱 역호환성 검증.
#[test]
fn test_legacy_yaml_backcompat_autotypefix() {
    let legacy = r"
engine:
  auto_typefix:
    enabled: true
    time_window_ms: 3000
    kor_syllable_threshold: 2
    eng_word_min_length: 5
    forward: true
    reverse: true
";
    let mut cfg: Config = serde_norway::from_str(legacy).expect("legacy yaml must parse");
    cfg.engine.auto_typefix.clamp_ranges();
    // 누락 필드는 serde default로 채워져야 함.
    assert!(cfg.engine.auto_typefix.suppress.english_word);
    assert!(cfg.engine.auto_typefix.suppress.complete_syllable);
    // 구 time_window_ms 값이 forward/reverse 양쪽에 주입되어야 함.
    assert_eq!(cfg.engine.auto_typefix.forward_time_window_ms, 3000);
    assert_eq!(cfg.engine.auto_typefix.reverse_time_window_ms, 3000);
}

/// 옛 평면 키(`skip_on_*`·`rollback_detection`·`user_dict_enabled`)는 묶음 구조로 옮겨지고,
/// 다시 저장하면 새 형식만 남는다.
#[test]
fn atf_legacy_flat_bools_migrate_to_groups() {
    let legacy = r#"{"engine": {"auto_typefix": {
            "skip_on_english_word": false,
            "skip_on_complete_syllable": false,
            "rollback_detection": false,
            "user_dict_enabled": false
        }}}"#;
    let mut cfg: Config = serde_json::from_str(legacy).expect("legacy json must parse");
    cfg.engine.auto_typefix.clamp_ranges();
    let atf = &cfg.engine.auto_typefix;
    assert_eq!(
        atf.suppress,
        AtfSuppress { english_word: false, complete_syllable: false, rollback: false }
    );
    assert!(!atf.user_dict.enabled);

    let saved = serde_json::to_value(&cfg).unwrap();
    let saved_atf = &saved["engine"]["auto_typefix"];
    for old in ["skip_on_english_word", "skip_on_complete_syllable", "rollback_detection", "user_dict_enabled"] {
        assert!(saved_atf.get(old).is_none(), "옛 키 {old} 가 다시 저장되면 안 된다");
    }
    assert_eq!(saved_atf["suppress"]["rollback"], serde_json::json!(false));
    assert_eq!(saved_atf["user_dict"]["enabled"], serde_json::json!(false));

    // 새 형식으로 저장한 것을 다시 읽어도 값이 그대로다.
    let mut again: Config = serde_json::from_value(saved).unwrap();
    again.engine.auto_typefix.clamp_ranges();
    assert_eq!(again.engine.auto_typefix.suppress, cfg.engine.auto_typefix.suppress);
    assert!(!again.engine.auto_typefix.user_dict.enabled);
}

/// 0.5.x 의 config.yaml 만 있는 상태에서 처음 읽어도 옛 키 값이 config.json 까지 살아남는다.
#[test]
fn atf_legacy_keys_survive_yaml_to_json_migration() {
    let d = std::env::temp_dir().join(format!("unim-atf-yaml-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    let yaml = "engine:\n  auto_typefix:\n    time_window_ms: 3000\n    skip_on_english_word: false\n    \
                    skip_on_complete_syllable: false\n    rollback_detection: false\n    user_dict_enabled: false\n";
    fs::write(d.join("config.yaml"), yaml).unwrap();
    let json = d.join("config.json");
    // 첫 번째는 옮기며 읽고, 두 번째는 옮겨진 JSON 만 읽는다.
    for _ in 0..2 {
        let atf = Config::load_from_path(&json).unwrap().engine.auto_typefix;
        assert_eq!(
            atf.suppress,
            AtfSuppress { english_word: false, complete_syllable: false, rollback: false }
        );
        assert!(!atf.user_dict.enabled);
        assert_eq!((atf.forward_time_window_ms, atf.reverse_time_window_ms), (3000, 3000));
    }
    let _ = fs::remove_dir_all(&d);
}

/// 옛 키가 일부만 있으면 그 값만 옮기고, 나머지 묶음 값은 새 형식(또는 기본값)을 따른다.
#[test]
fn atf_partial_legacy_keys_keep_new_group_values() {
    let mixed = r#"{"engine": {"auto_typefix": {
            "suppress": {"english_word": false, "complete_syllable": false},
            "rollback_detection": false
        }}}"#;
    let mut cfg: Config = serde_json::from_str(mixed).unwrap();
    cfg.engine.auto_typefix.clamp_ranges();
    let s = &cfg.engine.auto_typefix.suppress;
    assert!(!s.english_word);
    assert!(!s.complete_syllable);
    assert!(!s.rollback);
    assert!(cfg.engine.auto_typefix.user_dict.enabled, "없는 키는 기본값(켜짐)");
}

/// 새 필드(forward/reverse)만 있는 yaml 파싱.
#[test]
fn test_new_yaml_separate_time_windows() {
    let yaml = r"
engine:
  auto_typefix:
    forward_time_window_ms: 2500
    reverse_time_window_ms: 4000
";
    let mut cfg: Config = serde_norway::from_str(yaml).unwrap();
    cfg.engine.auto_typefix.clamp_ranges();
    assert_eq!(cfg.engine.auto_typefix.forward_time_window_ms, 2500);
    assert_eq!(cfg.engine.auto_typefix.reverse_time_window_ms, 4000);
}

/// 구 `time_window_ms` + 신 `forward_time_window_ms` 혼재 시 신 필드 우선.
#[test]
fn test_mixed_yaml_new_field_wins() {
    let yaml = r"
engine:
  auto_typefix:
    time_window_ms: 1500
    forward_time_window_ms: 3500
";
    let mut cfg: Config = serde_norway::from_str(yaml).unwrap();
    cfg.engine.auto_typefix.clamp_ranges();
    assert_eq!(cfg.engine.auto_typefix.forward_time_window_ms, 3500);
    // reverse는 신 필드 미지정 → 기본값이었으므로 legacy 값(1500) 주입.
    assert_eq!(cfg.engine.auto_typefix.reverse_time_window_ms, 1500);
}

#[test]
fn test_empty_yaml_full_defaults() {
    // 완전히 빈 YAML에서도 모든 기본값이 채워져야 함.
    let cfg: Config = serde_norway::from_str("{}").unwrap();
    assert!(cfg.engine.auto_typefix.suppress.english_word);
    assert!(cfg.engine.auto_typefix.suppress.complete_syllable);
}

/// 제거된 필드(`auto_switch`, `manual_shortcuts`)가 포함된 구 yaml도
/// 파싱 실패 없이 무시되어야 한다 (YAML 읽기 기본 동작: unknown field ignore).
#[test]
fn test_legacy_yaml_removed_fields_ignored() {
    let yaml = "engine:\n  auto_switch:\n    enabled: true\n    threshold: 0.7\n  manual_shortcuts:\n    forward: ['<Super>k']\n    reverse: ['<Shift><Super>k']\n";
    let _: crate::config::Config =
        serde_norway::from_str(yaml).expect("legacy yaml must still parse");
}

// === AutoEnglish 설정 테스트 ===

#[test]
fn test_auto_english_defaults() {
    let c = AutoEnglishConfig::default();
    assert!(!c.enabled, "기본은 비활성 (opt-in)");
    assert_eq!(
        c.trigger_keys,
        vec!["key:Escape", "char:/"],
        "기본 트리거 키는 key:Escape / char:/ (비-QWERTY 한국어 안전)"
    );
}

#[test]
fn test_auto_english_serde_roundtrip() {
    let mut cfg = Config::default();
    cfg.engine.auto_english.enabled = true;
    cfg.engine.auto_english.trigger_keys = vec!["Escape".into(), "Period".into()];

    let yaml = serde_json::to_string(&cfg).unwrap();
    let loaded: Config = serde_json::from_str(&yaml).unwrap();
    assert!(loaded.engine.auto_english.enabled);
    assert_eq!(
        loaded.engine.auto_english.trigger_keys,
        vec!["Escape", "Period"]
    );
}

/// 구 YAML에 `auto_english` 섹션이 없어도 기본값으로 채워져야 한다.
#[test]
fn test_auto_english_serde_backcompat() {
    let legacy = r"
engine:
  auto_typefix:
    enabled: true
";
    let cfg: Config = serde_norway::from_str(legacy).expect("legacy yaml must parse");
    assert!(!cfg.engine.auto_english.enabled);
    assert_eq!(
        cfg.engine.auto_english.trigger_keys,
        vec!["key:Escape", "char:/"]
    );
}

// === ConfigError Display 테스트 ===

#[test]
fn test_config_error_display() {
    let e = ConfigError::IoError("test".to_string());
    assert!(e.to_string().contains("test"));

    let e = ConfigError::ParseError("bad".to_string());
    assert!(e.to_string().contains("bad"));

    let e = ConfigError::SerializeError("err".to_string());
    assert!(e.to_string().contains("err"));
}

// ─────────────────────────────────────────────
// engine.notify (상황 알림, NOTIFY_SPEC §5) — 기본값·직렬화·clamp
// ─────────────────────────────────────────────

/// 기본값: 켜짐·2000ms·auto·가림·auto 모서리·ON 7종(`password_leave/mode_changed` 제외).
#[test]
fn notify_defaults() {
    let n = NotifyConfig::default();
    assert!(n.enabled);
    assert_eq!(n.duration_ms, 2000);
    assert_eq!(n.language, NotifyLanguage::Auto);
    assert!(!n.show_text, "D1: 기본 가림");
    assert_eq!(n.corner, NotifyCorner::Auto);
    assert_eq!(n.events.len(), 7);
    assert!(n.event_enabled("atf_corrected"));
    assert!(n.event_enabled("password_enter"));
    assert!(!n.event_enabled("password_leave"));
    assert!(!n.event_enabled("mode_changed"));
    for ev in &n.events {
        assert!(NOTIFY_EVENT_NAMES.contains(&ev.as_str()), "{ev}");
    }
    assert_eq!(Config::default().engine.notify, n);
}

/// 6개 키 모두 직렬화/역직렬화 라운드트립을 통과한다.
#[test]
fn notify_serde_roundtrips() {
    let mut config = Config::default();
    config.engine.notify = NotifyConfig {
        enabled: false,
        duration_ms: 3500,
        language: NotifyLanguage::Ko,
        show_text: true,
        corner: NotifyCorner::TopLeft,
        events: vec!["mode_changed".to_string(), "password_leave".to_string()],
    };
    let yaml = serde_json::to_string(&config).unwrap();
    assert!(yaml.contains(r#""corner":"top_left""#), "{yaml}");
    let back: Config = serde_json::from_str(&yaml).unwrap();
    assert_eq!(back.engine.notify, config.engine.notify);
}

/// 레거시 YAML(notify 섹션 부재) → 기본값 (기존 config.json 무회귀).
/// 일부 키만 있어도 나머지는 기본값.
#[test]
fn notify_legacy_and_partial_yaml_use_defaults() {
    let cfg: Config = serde_norway::from_str("engine:\n  toggle_keys: [Korean]\n").unwrap();
    assert_eq!(cfg.engine.notify, NotifyConfig::default());

    let cfg: Config =
        serde_norway::from_str("engine:\n  notify:\n    show_text: true\n    language: en\n")
            .unwrap();
    assert!(cfg.engine.notify.show_text);
    assert_eq!(cfg.engine.notify.language, NotifyLanguage::En);
    assert!(cfg.engine.notify.enabled);
    assert_eq!(cfg.engine.notify.duration_ms, 2000);
    assert_eq!(cfg.engine.notify.events, default_notify_events());
}

/// `duration_ms` 는 500~5000 으로 clamp.
#[test]
fn notify_clamp_duration() {
    let mut n = NotifyConfig {
        duration_ms: 10,
        ..NotifyConfig::default()
    };
    n.clamp_ranges();
    assert_eq!(n.duration_ms, NOTIFY_DURATION_MIN);
    n.duration_ms = 99_999;
    n.clamp_ranges();
    assert_eq!(n.duration_ms, NOTIFY_DURATION_MAX);
    n.duration_ms = 2500;
    n.clamp_ranges();
    assert_eq!(n.duration_ms, 2500);
}

/// 파일 로드 경로도 clamp 를 적용한다.
#[test]
fn notify_load_from_path_clamps() {
    let dir = std::env::temp_dir().join(format!("unim-notify-clamp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"engine":{"notify":{"duration_ms":90000}}}"#).unwrap();
    let cfg = Config::load_from_path(&path).unwrap();
    assert_eq!(cfg.engine.notify.duration_ms, NOTIFY_DURATION_MAX);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `set_event` 는 멱등이고 다른 원소(미지 원소 포함)를 보존한다.
#[test]
fn notify_set_event_toggles_idempotently() {
    let mut n = NotifyConfig {
        events: vec!["future_event".to_string()],
        ..NotifyConfig::default()
    };
    n.set_event("mode_changed", true);
    n.set_event("mode_changed", true);
    assert_eq!(n.events, vec!["future_event", "mode_changed"]);
    n.set_event("mode_changed", false);
    n.set_event("mode_changed", false);
    assert_eq!(n.events, vec!["future_event"]);
}

/// 열거형 파서: 대소문자·`-` 허용, 미지 값 None.
#[test]
fn notify_enum_parsers() {
    assert_eq!(NotifyLanguage::parse("KO"), Some(NotifyLanguage::Ko));
    assert_eq!(NotifyLanguage::parse("fr"), None);
    assert_eq!(
        NotifyCorner::parse("top-right"),
        Some(NotifyCorner::TopRight)
    );
    assert_eq!(NotifyCorner::parse("center"), None);
    for c in [
        NotifyCorner::Auto,
        NotifyCorner::TopRight,
        NotifyCorner::BottomRight,
        NotifyCorner::TopLeft,
        NotifyCorner::BottomLeft,
    ] {
        assert_eq!(NotifyCorner::parse(c.as_str()), Some(c));
    }
}

/// 0.5.x 가 쓰던 config.yaml(`serde_yaml` 0.9 표기 = `serde_norway` 표기)만 있으면
/// `load_from_path` 가 config.json 으로 옮기고, 값은 그대로이며 옛 파일은 남는다.
#[test]
fn legacy_config_yaml_migrates_to_json_with_same_values() {
    let dir = std::env::temp_dir().join(format!(
        "unim-config-migrate-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let mut old = Config::default();
    old.engine.korean.layout = "ko_3bul390".into();
    old.engine.toggle_keys = vec!["RightAlt".into()];
    old.engine.auto_typefix.enabled = false;
    old.engine.notify.corner = NotifyCorner::TopLeft;
    old.engine.voice.backend = VoiceBackend::Cpu;
    let yaml = serde_norway::to_string(&old).unwrap();
    let yaml_path = dir.join("config.yaml");
    fs::write(&yaml_path, &yaml).unwrap();

    let json_path = dir.join("config.json");
    let loaded = Config::load_from_path(&json_path).unwrap();
    assert!(json_path.exists(), "config.json 이 생겨야 한다");
    assert_eq!(fs::read_to_string(&yaml_path).unwrap(), yaml, "옛 YAML 은 그대로");
    assert_eq!(
        serde_json::to_value(&loaded).unwrap(),
        serde_json::to_value(&old).unwrap(),
        "옮긴 뒤 값이 같아야 한다"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// examples/config/example.json 이 지금 Config 로 읽히는지(예시가 낡지 않게).
#[test]
fn example_config_json_parses() {
    let text = include_str!("../../examples/config/example.json");
    let c: Config = serde_json::from_str(text).expect("example.json must parse");
    assert_eq!(c.engine.korean.layout, "ko_2bulstd");
}
