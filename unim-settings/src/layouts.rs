//! 자판 목록과 규칙 세트·모아치기

use std::cell::RefCell;
use std::rc::Rc;
use super::{RuleSetItem, SettingsWindow};
use slint::SharedString;
use unim::config::{
    Config, UnpackLoneDouble, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT,
};
use unim::keystroke::profile::{resolve_inherits, LayoutProfile, ProfileRegistry};

/// 「한글 자판」 목록의 정규 이름(콤보 인덱스 → 이름). 파일에서 자판을 추가하면 다시 만든다.
pub(super) type KoreanNames = Rc<RefCell<Vec<String>>>;

/// 내장 자판 목록 + 현재값 → (정규 이름 Vec, 표시용 Vec, 선택 인덱스).
/// 현재값이 내장이 아니면(사용자 프로필) 목록 맨 앞에 보존한다.
pub(super) fn build_layout_lists(
    current: &str,
    builtins: &[&str],
    disp: fn(&str) -> &'static str,
) -> (Vec<String>, Vec<SharedString>, i32) {
    let mut canon: Vec<String> = builtins.iter().map(std::string::ToString::to_string).collect();
    if !current.is_empty() && !canon.iter().any(|c| c == current) {
        canon.insert(0, current.to_string());
    }
    let display: Vec<SharedString> = canon
        .iter()
        .map(|c| {
            let d = disp(c);
            if d.is_empty() {
                SharedString::from(c.as_str())
            } else {
                SharedString::from(format!("{d} ({c})"))
            }
        })
        .collect();
    let index = i32::try_from(canon.iter().position(|c| c == current).unwrap_or(0)).unwrap_or(i32::MAX);
    (canon, display, index)
}

/// 한국어 자판 프로필 선택지 — `(정규 이름, 친화명)` 목록.
///
/// 코어 `ProfileRegistry` 를 열거해 `language == "korean"` 프로필만 수집한다
/// (내장 + 사용자 프로필, 친화명 포함). GTK 설정앱의
/// `unim-gui-common::settings_helpers::collect_korean_profile_choices` 와 동일
/// 의미론이지만, 그 크레이트는 이 크레이트에 **Linux 전용** 의존(Cargo.toml)이라
/// 직접 호출하면 Windows 빌드가 깨진다. 크로스플랫폼(Windows/Linux 동일 목록)을
/// 위해 코어(`unim::keystroke::profile`)만 사용해 여기에 인라인 복제한다.
pub(super) fn collect_korean_profile_choices() -> Vec<(String, String)> {
    let reg = ProfileRegistry::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for name in reg.list_names() {
        if let Some(p) = reg.find_raw(&name) {
            if p.language != "korean" {
                continue;
            }
            let disp = p
                .metadata
                .display_name
                .as_ref().map_or_else(|| name.clone(), |d| d.resolve("ko").to_string());
            out.push((name, disp));
        }
    }
    out
}

/// `(정규 이름, 친화명)` 쌍 목록 + 현재값 → (정규 이름 Vec, 표시용 Vec, 선택 인덱스).
///
/// `build_layout_lists` 의 (name, display) 쌍 변형. 표시는 친화명이 비었거나 이름과
/// 같으면 이름만, 아니면 `친화명 (정규이름)`. 현재값이 목록에 없으면(정규화 실패·
/// 스테일 이름 등) 맨 앞에 보존한다(기존 동작 유지).
pub(super) fn build_layout_lists_from_pairs(
    current: &str,
    pairs: &[(String, String)],
) -> (Vec<String>, Vec<SharedString>, i32) {
    let mut canon: Vec<String> = Vec::with_capacity(pairs.len() + 1);
    let mut display: Vec<SharedString> = Vec::with_capacity(pairs.len() + 1);
    if !current.is_empty() && !pairs.iter().any(|(n, _)| n == current) {
        canon.push(current.to_string());
        display.push(SharedString::from(current));
    }
    for (name, disp) in pairs {
        canon.push(name.clone());
        display.push(if disp.is_empty() || disp == name {
            SharedString::from(name.as_str())
        } else {
            SharedString::from(format!("{disp} ({name})"))
        });
    }
    let index = i32::try_from(canon.iter().position(|c| c == current).unwrap_or(0)).unwrap_or(i32::MAX);
    (canon, display, index)
}

/// 레지스트리에서 프로필을 찾아 inherits까지 해석한다. 실패 시 `None`.
pub(super) fn load_profile(name: &str) -> Option<LayoutProfile> {
    let reg = ProfileRegistry::new();
    let raw = reg.find_raw(name)?;
    resolve_inherits(&raw, &reg).ok()
}

/// 선택된 자판 프로필의 규칙 세트 → UI 항목 목록.
///
/// active 판정 (GTK `settings_dialog` 와 동일):
///   `config.active_rule_sets` Some(list) → 명시 override (빈 list = 모두 OFF)
///   None → 프로필의 `active_rule_sets` 또는 각 `rule_set.active`
pub(super) fn rule_set_items_for(cfg: &Config, profile: &LayoutProfile) -> Vec<RuleSetItem> {
    let config_active = &cfg.engine.korean.active_rule_sets;
    let profile_default = profile.active_rule_sets.as_ref();
    profile
        .rule_sets
        .iter()
        .map(|(name, rs)| {
            let label = rs
                .description
                .as_ref()
                .map(|d| d.resolve("ko").to_string())
                .unwrap_or_default();
            let active = match config_active {
                Some(list) => list.contains(name),
                None => match profile_default {
                    Some(list) => list.contains(name),
                    None => rs.active,
                },
            };
            RuleSetItem {
                name: name.as_str().into(),
                label: label.into(),
                active,
            }
        })
        .collect()
}

/// 유효 활성 `chord_window_ms` 판정 — `Some(10..=200)` 만 "모아치기 켜짐".
/// `None`(미설정)·`Some(0)`(명시 OFF)·`Some(1..=9)`(무효)은 모두 꺼짐으로 본다.
pub(super) fn moachigi_is_enabled(chord_window_ms: Option<u16>) -> bool {
    matches!(chord_window_ms, Some(n) if (10..=200).contains(&n))
}

/// 현재 자판 프로필의 moachigi capability + config `chord_window` 상태를 UI 에 반영.
/// - supported: 프로필이 `moachigi` capability 를 선언한 자판인가(안마태 등).
/// - enabled: `chord_window_ms` 가 유효 활성값인가.
/// - window: 슬라이더 표시값(비활성이면 권장 기본 60ms).
pub(super) fn push_moachigi_to_ui(ui: &SettingsWindow, cfg: &Config, profile: Option<&LayoutProfile>) {
    let supported = profile.is_some_and(|p| p.moachigi.is_some());
    let cw = cfg.engine.korean.chord_window_ms;
    let enabled = moachigi_is_enabled(cw);
    ui.set_moachigi_supported(supported);
    ui.set_moachigi_enabled(enabled);
    ui.set_moachigi_window(if enabled { f32::from(cw.unwrap()) } else { 60.0 });
    // bidirectional_combine 은 chord 활성과 독립 — GTK 표시 규칙(OPT-IN, None→OFF)과 동일.
    ui.set_moachigi_bidirectional(cfg.engine.korean.bidirectional_combine.unwrap_or(false));
    // 끌어오기(vowel pull) — 자판이 supports_vowel_pull 일 때만 스위치 노출.
    // 규칙 세트를 끄면 대상이 사라지므로 엔진과 같은 방식으로 최종 조합에서 판정한다.
    ui.set_vowel_pull_supported(
        profile.is_some_and(unim::keystroke::profile::LayoutProfile::vowel_pull_enabled)
            && unim::input_engine::vowel_pull_active_for(cfg),
    );
    ui.set_vowel_pull_stretch_cancel(cfg.engine.korean.vowel_pull.stretch_cancel);
    // 홀로 쌍자음 풀어쓰기 — 끌어오기와 무관하게 활성 조합에 X+X=쌍초성 규칙이 있을 때 노출.
    ui.set_unpack_lone_supported(unim::input_engine::unpack_lone_double_available_for(cfg));
    ui.set_unpack_lone_index(
        i32::try_from(UnpackLoneDouble::all()
            .iter()
            .position(|m| *m == cfg.engine.korean.unpack_lone_double)
            .unwrap_or(0)).unwrap_or(i32::MAX),
    );
}

/// 선택된 한글 자판이 '세벌식 순아래'인지 — 접근성 추천 배지 노출 판정.
pub(super) fn is_noshift_layout(cfg: &Config) -> bool {
    cfg.engine.korean.effective_layout_name() == KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT
}

thread_local! {
    /// (자판 이름, 모아치기 지원 여부) 캐시 — 프리셋 판정이 저장 때마다 프로필 레지스트리를
    /// 다시 읽지 않게 한다. 자판 이름이 바뀌면 다시 계산한다.
    static MOACHIGI_SUPPORT_CACHE: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
}

/// 현재 한글 자판이 모아치기를 지원하는가(자판 이름 기준 캐시).
pub(super) fn layout_supports_moachigi(cfg: &Config) -> bool {
    let name = cfg.engine.korean.effective_layout_name();
    MOACHIGI_SUPPORT_CACHE.with(|c| {
        if let Some((n, v)) = c.borrow().as_ref()
            && *n == name {
                return *v;
            }
        let v = load_profile(&name).is_some_and(|p| p.moachigi.is_some());
        *c.borrow_mut() = Some((name, v));
        v
    })
}

/// 자판 파일이 바뀌어 위 캐시를 믿을 수 없을 때 비운다.
pub(super) fn forget_moachigi_support() {
    MOACHIGI_SUPPORT_CACHE.with(|c| c.borrow_mut().take());
}
