//! UNIM 설정 GUI (Slint, 크로스플랫폼 — Windows/Linux).
//!
//! 기원: Windows 에서 DLL 내부 Win32 모달 다이얼로그(`unim-tsf/src/settings_dialog.rs`)의
//! 호스트 메시지 펌프 충돌 문제를 피하기 위해 설정 UI 를 별도 프로세스로 분리했고
//! (구 unim-tsf-settings), platform/ 백엔드 분리로 Linux 에서도 동일 UI 를 쓴다.
//! 코어 `unim::config::Config` 와 blacklist/userdict yaml 을 그대로 공유한다.
//!
//! - 일반: 한글/영문 자판, 시작 모드, 모드 공유, 토글/한자 키, 자동 영문 전환
//! - 오타 교정: `AutoTypeFix` 방향·임계값·옵션
//! - 억제 단어: blacklist 조회/삭제 (변경 즉시 저장)
//! - 자동 교정 사전: `AutoTypeFix` userdict 추가/삭제 (변경 즉시 저장)
//! - 한자 사용자 사전: hanja-userdict.json 추가/수정/삭제 (쓰기마다 디스크에서 다시 읽고
//!   `(한글, 한자)` 쌍으로 대상을 찾는다. 2초 mtime 폴링으로 CLI·GTK 변경도 반영)
//
// GUI 전용 앱이므로 콘솔 창을 띄우지 않는다(무조건). debug 빌드에서도 빈
// 콘솔 창이 먼저 뜨지 않도록 cfg_attr 없이 항상 windows 서브시스템을 쓴다.
#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use slint::{Model, ModelRc, SharedString, StandardListViewItem, VecModel};

use unim::config::{
    english_layout_display_name, normalize_korean_layout_name,
    AppRule, AutoTypeFixConfig, CommitUnit, Config, EngineConfig, HanjaOutputFormat, InputCategory,
    ModeSharingMode, NotifyConfig, NotifyCorner, NotifyLanguage, UnpackLoneDouble, NOTIFY_DURATION_MAX,
    NOTIFY_DURATION_MIN,
    ENGLISH_LAYOUT_BUILTINS, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT,
    AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN,
    AUTO_TYPEFIX_KOR_THRESHOLD_MAX, AUTO_TYPEFIX_KOR_THRESHOLD_MIN,
    AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
    AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN,
    AUTO_TYPEFIX_TIME_WINDOW_MAX, AUTO_TYPEFIX_TIME_WINDOW_MIN,
};
use unim::hanja::{EntryError, HanjaUserDict, HanjaUserEntry, LoadError};
use unim::input_engine::{InputEngine, HANJA_MAX_KEY_CHARS};
use unim::keystroke::profile::{resolve_inherits, LayoutProfile, ProfileRegistry};
use unim::typefix_blacklist::{Blacklist, BlacklistEntry, Direction, EntryStatus};
use unim::typefix_userdict::{ReverseWord, UserDictionary};

slint::include_modules!();

mod platform;
mod snippet_ui;
mod voice_probe;
#[cfg(any(target_os = "linux", windows))]
mod voice_models_ui;
mod wizard;

/// `"a, b, c"` → `["a","b","c"]` (공백 trim, 빈 항목 제거).
fn split_keys(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(std::string::ToString::to_string)
        .collect()
}

/// 키 성격 설정 필드 4군의 무효 표기 수집 결과.
///
/// 판정은 전부 엔진 파서(단일 진실 공급원)에 위임한다 — 설정앱은 파서 사본을 두지
/// 않는다. 필드마다 **엔진이 실제로 그 필드를 파싱하는 함수**와 1:1 로 맞춰야 한다.
/// 예컨대 toggle/hanja 에 `parse_atf_hotkey` 를 쓰면 수정자 base 배제 규칙 때문에
/// 출하 기본값 `RightAlt` 가 무효로 오탐된다.
///
/// 플랫폼 중립 — 이 판정에 `#[cfg]` 가 끼어들면 Linux/Windows 경고가 갈라진다.
#[derive(Debug, Default, PartialEq, Eq)]
struct InvalidKeys {
    toggle: Vec<String>,
    hanja: Vec<String>,
    auto_english: Vec<String>,
    /// ATF 토글 3필드(전체·정방향·역방향)와 음성 입력 토글 합산 — 종전 단일 경고 문구를 유지한다.
    atf: Vec<String>,
}

impl InvalidKeys {
    fn is_empty(&self) -> bool {
        self.toggle.is_empty()
            && self.hanja.is_empty()
            && self.auto_english.is_empty()
            && self.atf.is_empty()
    }

    /// 비어 있지 않은 그룹 수 — 상태줄 단일/복수 문구 분기에 쓴다.
    fn group_count(&self) -> usize {
        [&self.toggle, &self.hanja, &self.auto_english, &self.atf]
            .iter()
            .filter(|g| !g.is_empty())
            .count()
    }
}

/// Config 의 키 성격 필드를 엔진 파서로 검증한다. 저장 경로(`auto_save`·접근성 프리셋)가
/// 공유하는 단일 진입점 — 어느 경로로 저장하든 같은 판정이 나오게 한다.
///
/// 정책은 "저장은 하되 경고" — 여기서 무효를 찾아도 저장은 그대로 진행한다.
/// 무효 표기는 엔진이 조용히 버리므로(키가 죽음) 사용자에게 알리는 것이 목적이다.
pub(crate) fn collect_invalid_keys(cfg: &Config) -> InvalidKeys {
    let e = &cfg.engine;
    InvalidKeys {
        toggle: e
            .toggle_keys
            .iter()
            .filter(|k| InputEngine::parse_switch_key(k).is_none())
            .cloned()
            .collect(),
        hanja: e
            .hanja_keys
            .iter()
            .filter(|k| InputEngine::parse_switch_key(k).is_none())
            .cloned()
            .collect(),
        auto_english: e
            .auto_english
            .trigger_keys
            .iter()
            .filter(|k| !InputEngine::is_valid_auto_english_key(k))
            .cloned()
            .collect(),
        atf: e
            .auto_typefix
            .toggle_enabled_keys
            .iter()
            .chain(&e.auto_typefix.toggle_forward_keys)
            .chain(&e.auto_typefix.toggle_reverse_keys)
            // 음성 입력 토글 단축키도 같은 표기·같은 파서 — 무효 표기는 같은 경고 묶음에 합산한다.
            .chain(&e.voice.toggle_keys)
            .filter(|k| InputEngine::parse_atf_hotkey(k).is_none())
            .cloned()
            .collect(),
    }
}

/// 2그룹 이상 동시 무효일 때 상태줄에 넣을 `필드명: 키들 / 필드명: 키들` 조각.
///
/// `labels` 순서는 `InvalidKeys` 필드 순서(토글·한자·자동 영문·오타 교정)와 같다.
/// Slint 를 타지 않는 순수 함수 — 단위 테스트 대상.
fn invalid_keys_detail(inv: &InvalidKeys, labels: [&str; 4]) -> String {
    [
        (labels[0], &inv.toggle),
        (labels[1], &inv.hanja),
        (labels[2], &inv.auto_english),
        (labels[3], &inv.atf),
    ]
    .iter()
    .filter(|(_, keys)| !keys.is_empty())
    .map(|(label, keys)| format!("{label}: {}", keys.join(", ")))
    .collect::<Vec<_>>()
    .join(" / ")
}

/// 저장 직후 상태줄 문구. 전부 유효하면 `None`(호출부가 자기 기본 문구를 쓴다).
///
/// 상태줄은 1줄짜리 단일 슬롯이라 4군 문구를 그대로 이으면 잘린다. 그래서
/// 단일 그룹이면 그룹 전용 문구(문법 힌트 + 유효 예시 포함)를, 2그룹 이상이면
/// `필드명: 키들` 축약 문구를 쓴다 — 어느 칸이 문제인지가 최우선 정보다.
pub(crate) fn invalid_keys_status(ui: &SettingsWindow, inv: &InvalidKeys) -> Option<SharedString> {
    if inv.is_empty() {
        return None;
    }
    let tr = ui.global::<Tr>();
    if inv.group_count() == 1 {
        // 99% 케이스 — 기존 ATF 경고 스타일(예시 포함)을 그대로 유지한다.
        return Some(if !inv.toggle.is_empty() {
            tr.invoke_toggle_keys_invalid(inv.toggle.join(", ").into())
        } else if !inv.hanja.is_empty() {
            tr.invoke_hanja_keys_invalid(inv.hanja.join(", ").into())
        } else if !inv.auto_english.is_empty() {
            tr.invoke_auto_english_keys_invalid(inv.auto_english.join(", ").into())
        } else {
            tr.invoke_atf_hotkey_invalid(inv.atf.join(", ").into())
        });
    }
    let (lt, lh, la, lf) = (
        tr.get_key_field_toggle(),
        tr.get_key_field_hanja(),
        tr.get_key_field_auto_english(),
        tr.get_key_field_atf(),
    );
    let detail = invalid_keys_detail(inv, [lt.as_str(), lh.as_str(), la.as_str(), lf.as_str()]);
    Some(tr.invoke_keys_invalid_multi(detail.into()))
}

/// 필수 키 필드 중 "비어 있지 않은데 전 항목 무효"인 첫 필드의 인덱스.
///
/// 0=한/영 토글, 1=한자, 2=자동 영문 트리거. CLI(`all_keys_invalid`)·DBus(SetConfig/
/// SetConfigJson)와 동일 정책 — 전 항목 무효는 엔진 파서가 전부 걸러 빈 목록 저장과
/// 결과가 같아지므로(한/영 전환 불능 등) 저장 자체를 반려한다. 부분 무효는 경고 후
/// 저장(warn-not-block) 유지. ATF 토글 3종은 빈 목록이 정상 옵트아웃이라 제외.
pub(crate) fn fully_invalid_required_field(cfg: &Config) -> Option<usize> {
    let e = &cfg.engine;
    let all_bad = |keys: &[String], valid: &dyn Fn(&str) -> bool| {
        !keys.is_empty() && keys.iter().all(|k| !valid(k))
    };
    if all_bad(&e.toggle_keys, &|k| InputEngine::parse_switch_key(k).is_some()) {
        return Some(0);
    }
    if all_bad(&e.hanja_keys, &|k| InputEngine::parse_switch_key(k).is_some()) {
        return Some(1);
    }
    if all_bad(&e.auto_english.trigger_keys, &|k| {
        InputEngine::is_valid_auto_english_key(k)
    }) {
        return Some(2);
    }
    None
}

/// config 저장 + 저장 후 상태줄 문구 결정을 한 곳으로 수렴하는 헬퍼.
///
/// 상태줄은 "이 저장의 결과" 를 말하는 1줄 슬롯이다. 무효 표기가 남아 있으면 그 키는
/// 엔진에서 조용히 죽으므로, **어떤 config 저장 경로(`persist_config` 경유)든** 그
/// 사실이 자기 문구(적용됨/강도 적용/모아치기 켬 …)보다 우선한다 — 경로마다 자기
/// 문구로 덮으면 경고가 점멸한다(B1). blacklist/userdict 처럼 자체 파일로 저장하는
/// 비-config 경로는 이 헬퍼를 타지 않아 자기 문구가 그대로 나온다(현행 유지).
///
/// * 필수 필드 전 항목 무효  → `keys_all_invalid` 반려 — 저장하지 않는다(최우선)
/// * 저장 성공 + 무효 키 있음 → `invalid_keys_status` 경고
/// * 저장 성공 + 전부 유효   → 호출부의 `own`
/// * 저장 실패               → `save_failed` (경고보다 우선 — 저장 자체가 안 됐다)
///
/// 병기(자기 문구 + 경고)는 채택하지 않는다: 상태줄이 1줄이라 4군 문구가 잘리고,
/// 새 Slint 조합 문자열(+ .po 항목)이 필요해진다. 자기 문구가 정보성인 경로
/// (강도 적용·모아치기 창 ms·기본값 복원)는 슬라이더/스위치/토스트가 이미 시각
/// 피드백을 주므로 문구를 양보해도 정보 손실이 없다.
///
/// 반환값은 "실제로 저장됐는가" — 반려·저장 실패면 false. 호출부는 되돌리기 토스트처럼
/// '저장됐다'를 전제한 표시를 이 값으로 가른다. 프리셋 '적용됨' 표시도 저장된 뒤에만 갱신한다.
fn persist_and_report(ui: &SettingsWindow, cfg: &Config, label: &str, own: SharedString) -> bool {
    let tr = ui.global::<Tr>();
    // 전 항목 무효인 필수 키 필드가 있으면 저장 자체를 반려 — config 는 통째로
    // 저장되므로 무관한 항목의 저장이라도 그 파일 쓰기가 죽은 키 목록을 함께
    // 영속화한다. UI 값은 남겨 두어 사용자가 바로 고칠 수 있게 한다.
    if let Some(idx) = fully_invalid_required_field(cfg) {
        let field = match idx {
            0 => tr.get_key_field_toggle(),
            1 => tr.get_key_field_hanja(),
            _ => tr.get_key_field_auto_english(),
        };
        ui.set_status_text(tr.invoke_keys_all_invalid(field));
        return false;
    }
    match persist_config(cfg, label) {
        Ok(()) => {
            let invalid = collect_invalid_keys(cfg);
            ui.set_status_text(invalid_keys_status(ui, &invalid).unwrap_or(own));
            push_preset_state(ui, cfg);
            true
        }
        Err(err) => {
            ui.set_status_text(tr.invoke_save_failed(err.to_string().into()));
            false
        }
    }
}

/// 내장 자판 목록 + 현재값 → (정규 이름 Vec, 표시용 Vec, 선택 인덱스).
/// 현재값이 내장이 아니면(사용자 프로필) 목록 맨 앞에 보존한다.
fn build_layout_lists(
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
fn collect_korean_profile_choices() -> Vec<(String, String)> {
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
fn build_layout_lists_from_pairs(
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

/// 이 컴퓨터 GPU 조사 결과 — 로더(`push_voice_backend_to_ui`)가 다시 불려도 이름·잠금이 유지되게 보관한다.
static GPU_PROBE: std::sync::Mutex<Option<voice_probe::GpuProbe>> =
    std::sync::Mutex::new(None);

/// `engine.voice.backend` → 연산 장치 콤보(순서: 자동/GPU/CPU). GPU 이름·잠금은 조사 결과를 따른다.
fn push_voice_backend_to_ui(ui: &SettingsWindow, backend: unim::config::VoiceBackend) {
    use unim::config::VoiceBackend;
    let tr = ui.global::<Tr>();
    let probe = GPU_PROBE.lock().ok().and_then(|g| g.clone());
    let gpu_label = match probe.as_ref().and_then(|p| p.first_name()) {
        Some(name) => format!("{} ({})", tr.get_voice_backend_gpu(), name).into(),
        None => tr.get_voice_backend_gpu(),
    };
    ui.set_voice_backend_options(string_model(vec![
        tr.get_voice_backend_auto(),
        gpu_label,
        tr.get_voice_backend_cpu(),
    ]));
    ui.set_voice_backend_index(match backend {
        VoiceBackend::Auto => 0,
        VoiceBackend::Gpu => 1,
        VoiceBackend::Cpu => 2,
    });
    ui.set_voice_backend_locked(probe.is_some_and(|p| p.blocks_setting()));
}

/// 설치된 unim-voice 에 든 인식 엔진(`--list-devices` 조사 결과). 조사 전·실패면 `None` — 아무것도
/// 숨기지 않는다. 조사가 끝나면 음성 모델 구역(`voice_models_ui`)이 채우고 엔진·모델 콤보를 다시 채운다.
pub(crate) static VOICE_ENGINES_AVAILABLE: std::sync::Mutex<Option<Vec<unim::config::VoiceEngine>>> =
    std::sync::Mutex::new(None);

/// 이 엔진을 지금 설치본에서 쓸 수 있는가(모르면 참).
fn voice_engine_available(e: unim::config::VoiceEngine) -> bool {
    VOICE_ENGINES_AVAILABLE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|v| v.contains(&e)))
        .unwrap_or(true)
}

/// 인식 모델 콤보에 올릴 모델 — 자동, 그 엔진의 카탈로그 모델(카탈로그 순서), 모델 폴더에 직접 넣은 파일.
/// 설치본에 없는 엔진(`available` 거짓)의 모델은 뺀다. 지금 설정된 모델이 목록에 없으면(파일이 사라짐
/// 등) 끝에 붙여 저장할 때 값이 바뀌지 않게 한다.
fn voice_model_choices(
    engine: unim::config::VoiceEngine,
    local: &[unim::config::VoiceModel],
    current: &unim::config::VoiceModel,
    available: impl Fn(unim::config::VoiceEngine) -> bool,
) -> Vec<unim::config::VoiceModel> {
    use unim::config::{VoiceEngine, VoiceModel};
    use unim::voice_models::{catalog_for, model_engine};
    let mut v = vec![VoiceModel::Auto];
    v.extend(catalog_for(engine).filter(|e| available(e.engine)).map(|e| VoiceModel::catalog(e.id)));
    v.extend(
        local
            .iter()
            .filter(|m| engine == VoiceEngine::Auto || model_engine(m) == Some(engine))
            .filter(|m| model_engine(m).is_some_and(&available))
            .cloned(),
    );
    if !v.contains(current) {
        v.push(current.clone());
    }
    v
}

/// 인식 모델 콤보 한 칸의 이름.
fn voice_model_label(ui: &SettingsWindow, m: &unim::config::VoiceModel) -> slint::SharedString {
    use unim::config::VoiceModel;
    use unim::voice_models::{catalog_entry, Fit};
    let tr = ui.global::<Tr>();
    if m.is_auto() {
        // 엔진을 골랐으면 그 엔진 안에서의 자동이다 — 「GPU: Cohere 2.0 · CPU: Qwen3 0.6B」는 모든 엔진일 때만 맞다.
        return match voice_engine_from_index(ui.get_voice_engine_index()) {
            unim::config::VoiceEngine::Auto => tr.get_voice_model_auto(),
            _ => tr.get_voice_model_auto_engine(),
        };
    }
    if *m == VoiceModel::CohereTranscribe2 {
        return tr.get_voice_model_cohere2();
    }
    if *m == VoiceModel::CohereTranscribe2Nano {
        return tr.get_voice_model_cohere();
    }
    if let Some(e) = catalog_entry(m) {
        let fit = match e.fit {
            Fit::Gpu => tr.get_voice_model_fit_gpu(),
            Fit::Cpu => tr.get_voice_model_fit_cpu(),
            Fit::Dysarthria => tr.get_voice_model_fit_dysarthria(),
        };
        return format!("{} ({fit})", e.title).into();
    }
    match m.local_file() {
        Some(f) => tr.get_voice_model_local().replace("{0}", f).into(),
        None => m.as_str().into(),
    }
}

/// `engine.voice.engine` → 인식 엔진 콤보(순서: `selectable_engines`, 첫 칸 자동). 고를 모델이 없는 엔진은
/// 빠지고, 그런 엔진이 설정돼 있으면 자동 칸을 가리킨다(저장하면 자동이 된다).
fn push_voice_engine_to_ui(ui: &SettingsWindow, engine: unim::config::VoiceEngine) {
    let tr = ui.global::<Tr>();
    let engines = unim::voice_models::selectable_engines();
    let labels: Vec<slint::SharedString> = engines
        .iter()
        .map(|e| match unim::voice_models::engine_info(*e) {
            Some(i) if voice_engine_available(*e) => i.title.into(),
            Some(i) => tr.get_voice_engine_missing().replace("{0}", i.title).into(),
            None => tr.get_voice_engine_auto(),
        })
        .collect();
    ui.set_voice_engine_options(string_model(labels));
    ui.set_voice_engine_index(i32::try_from(engines.iter().position(|e| *e == engine).unwrap_or(0)).unwrap_or(i32::MAX));
}

/// 인식 엔진 콤보 인덱스 → 설정 값.
fn voice_engine_from_index(i: i32) -> unim::config::VoiceEngine {
    usize::try_from(i)
        .ok()
        .and_then(|i| unim::voice_models::selectable_engines().get(i).copied())
        .unwrap_or_default()
}

/// `engine.voice.model` → 인식 모델 콤보(엔진 콤보가 고른 엔진의 모델). 이름과 id 를 함께 채운다.
fn push_voice_model_to_ui(ui: &SettingsWindow, model: &unim::config::VoiceModel) {
    let engine = voice_engine_from_index(ui.get_voice_engine_index());
    let local: Vec<_> = unim::voice_models::local_models(&unim::voice_models::search_dirs())
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    let choices = voice_model_choices(engine, &local, model, voice_engine_available);
    let labels: Vec<slint::SharedString> = choices.iter().map(|m| voice_model_label(ui, m)).collect();
    let ids: Vec<slint::SharedString> = choices.iter().map(|m| m.as_str().into()).collect();
    ui.set_voice_model_options(string_model(labels));
    ui.set_voice_model_ids(string_model(ids));
    ui.set_voice_model_index(i32::try_from(choices.iter().position(|m| m == model).unwrap_or(0)).unwrap_or(i32::MAX));
}

/// 인식 모델 콤보 → 설정 값(`voice-model-ids` 의 그 칸). 알 수 없으면 자동.
fn voice_model_from_ui(ui: &SettingsWindow) -> unim::config::VoiceModel {
    use slint::Model;
    let i = ui.get_voice_model_index();
    usize::try_from(i)
        .ok()
        .and_then(|i| ui.get_voice_model_ids().row_data(i))
        .and_then(|id| unim::config::VoiceModel::parse(id.as_str()))
        .unwrap_or_default()
}

/// 엔진을 바꿨다 — 모델 콤보를 그 엔진의 모델로 다시 채운다. 고른 모델이 새 목록에 없으면 자동.
fn on_voice_engine_changed(ui: &SettingsWindow) {
    let current = voice_model_from_ui(ui);
    let engine = voice_engine_from_index(ui.get_voice_engine_index());
    push_voice_model_to_ui(ui, &unim::voice_models::model_for_engine(engine, &current));
}

/// 모델별 옵션 상태. 화면에는 한 모델의 옵션만 보이므로 나머지 모델의 값은 여기 둔다.
#[derive(Default)]
struct VoiceOpts {
    map: std::collections::BTreeMap<String, unim::config::VoiceModelOptions>,
    /// 지금 화면에 보이는 모델의 옵션 키와 그 모델이 고를 수 있는 언어(콤보 순서).
    shown: Option<(String, Vec<unim::config::VoiceLanguage>)>,
}

thread_local! {
    static VOICE_OPTS: std::cell::RefCell<VoiceOpts> = std::cell::RefCell::new(VoiceOpts::default());
}

/// 모델이 고를 수 있는 언어(콤보 순서: 한국어 · 영어 · 자동 판별).
fn voice_opt_langs(caps: unim::voice_models::OptionCaps) -> Vec<unim::config::VoiceLanguage> {
    use unim::config::VoiceLanguage;
    let mut v = vec![VoiceLanguage::Ko];
    if caps.english {
        v.push(VoiceLanguage::En);
    }
    if caps.auto_language {
        v.push(VoiceLanguage::Auto);
    }
    v
}

fn punct_to_index(p: unim::config::Punctuation) -> i32 {
    use unim::config::Punctuation;
    match p {
        Punctuation::Keep => 0,
        Punctuation::StripEnd => 1,
        Punctuation::StripAll => 2,
    }
}

fn punct_from_index(i: i32) -> unim::config::Punctuation {
    use unim::config::Punctuation;
    match i {
        1 => Punctuation::StripEnd,
        2 => Punctuation::StripAll,
        _ => Punctuation::Keep,
    }
}

fn itn_to_index(v: Option<bool>) -> i32 {
    match v {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    }
}

fn itn_from_index(i: i32) -> Option<bool> {
    match i {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// 화면의 옵션 값을 상태로 옮긴다(보이는 모델의 것만). 모델이 못 하는 값은 기본값으로 둔다.
fn voice_opts_store(ui: &SettingsWindow) {
    VOICE_OPTS.with(|st| {
        let mut st = st.borrow_mut();
        let Some((key, langs)) = st.shown.clone() else { return };
        let caps = unim::config::VoiceModel::parse(&key)
            .and_then(|m| unim::voice_models::option_caps(&m))
            .unwrap_or(unim::voice_models::OptionCaps::KO_ONLY);
        let o = unim::config::VoiceModelOptions {
            punctuation: punct_from_index(ui.get_voice_opt_punct_index()),
            language: usize::try_from(ui.get_voice_opt_lang_index())
                .ok()
                .and_then(|i| langs.get(i).copied())
                .unwrap_or_default(),
            itn: if caps.itn { itn_from_index(ui.get_voice_opt_itn_index()) } else { None },
        };
        let mut o = o;
        // 설정 파일에 손으로 적은, 이 모델이 고를 수 없는 언어는 화면이 한국어(첫 칸)로 보일 뿐이다 — 사용자가
        // 언어 콤보를 건드리지 않았으면 원래 값을 지킨다.
        if let Some(old) = st.map.get(&key) {
            if !langs.contains(&old.language) && o.language == unim::config::VoiceLanguage::Ko {
                o.language = old.language;
            }
        }
        if o.is_default() {
            st.map.remove(&key);
        } else {
            st.map.insert(key, o);
        }
    });
}

/// 옵션 콤보가 고른 모델의 값을 화면에 보인다.
fn voice_opts_show(ui: &SettingsWindow) {
    use slint::Model;
    let key = usize::try_from(ui.get_voice_opt_model_index())
        .ok()
        .and_then(|i| ui.get_voice_opt_ids().row_data(i))
        .map(|s| s.to_string());
    let Some(key) = key else {
        VOICE_OPTS.with(|st| st.borrow_mut().shown = None);
        ui.set_voice_opt_langs(string_model(Vec::new()));
        ui.set_voice_opt_itn_available(false);
        return;
    };
    let caps = unim::config::VoiceModel::parse(&key)
        .and_then(|m| unim::voice_models::option_caps(&m))
        .unwrap_or(unim::voice_models::OptionCaps::KO_ONLY);
    let langs = voice_opt_langs(caps);
    let o = VOICE_OPTS.with(|st| st.borrow().map.get(&key).cloned().unwrap_or_default());
    let tr = ui.global::<Tr>();
    let labels: Vec<SharedString> = langs
        .iter()
        .map(|l| match l {
            unim::config::VoiceLanguage::Ko => tr.get_voice_opt_lang_ko(),
            unim::config::VoiceLanguage::En => tr.get_voice_opt_lang_en(),
            unim::config::VoiceLanguage::Auto => tr.get_voice_opt_lang_auto(),
        })
        .collect();
    ui.set_voice_opt_langs(string_model(labels));
    ui.set_voice_opt_lang_index(i32::try_from(langs.iter().position(|l| *l == o.language).unwrap_or(0)).unwrap_or(i32::MAX));
    ui.set_voice_opt_punct_index(punct_to_index(o.punctuation));
    ui.set_voice_opt_itn_available(caps.itn);
    ui.set_voice_opt_itn_index(itn_to_index(o.itn));
    VOICE_OPTS.with(|st| st.borrow_mut().shown = Some((key, langs)));
}

/// 옵션 콤보의 모델 목록을 채우고 `prefer` 를 고른다(자동이면 서비스가 실제로 쓸 모델). 목록은 인식 모델 콤보와 같은
/// 모델에서 자동을 뺀 것이다.
fn push_voice_opts_models(ui: &SettingsWindow, prefer: &unim::config::VoiceModel) {
    use slint::Model;
    voice_opts_store(ui);
    let ids = ui.get_voice_model_ids();
    let labels = ui.get_voice_model_options();
    let mut opt_ids = Vec::new();
    let mut opt_labels = Vec::new();
    for i in 0..ids.row_count() {
        let (Some(id), Some(label)) = (ids.row_data(i), labels.row_data(i)) else { continue };
        if unim::config::VoiceModel::parse(&id).is_some_and(|m| !m.is_auto()) {
            opt_ids.push(id);
            opt_labels.push(label);
        }
    }
    #[cfg(any(target_os = "linux", windows))]
    let rec = || voice_models_ui::auto_pick_here(ui);
    #[cfg(not(any(target_os = "linux", windows)))]
    let rec = || unim::voice_models::recommended_for(false, voice_engine_from_index(ui.get_voice_engine_index()));
    let want = if prefer.is_auto() { rec() } else { prefer.clone() };
    let idx = opt_ids.iter().position(|id| id.as_str() == want.as_str()).unwrap_or(0);
    ui.set_voice_opt_ids(string_model(opt_ids));
    ui.set_voice_opt_models(string_model(opt_labels));
    ui.set_voice_opt_model_index(i32::try_from(idx).unwrap_or(i32::MAX));
    voice_opts_show(ui);
}

/// 설정 파일의 모델 옵션을 상태로 들이고 화면을 채운다.
fn load_voice_opts(ui: &SettingsWindow, v: &unim::config::VoiceConfig) {
    VOICE_OPTS.with(|st| {
        let mut st = st.borrow_mut();
        st.map = v.model_options.clone();
        st.shown = None;
    });
    push_voice_opts_models(ui, &v.model);
}

/// 화면 값을 상태에 넣고 설정에 옮긴다.
fn save_voice_opts(ui: &SettingsWindow, v: &mut unim::config::VoiceConfig) {
    voice_opts_store(ui);
    v.model_options = VOICE_OPTS.with(|st| st.borrow().map.clone());
}

/// 마이크 조사 결과 — 목록(이름, 0 번 = 시스템 기본 = 빈 문자열). 콤보 번호 → 저장할 이름 변환에 쓴다.
static MIC_NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// pactl 조사로 얻은 마이크 목록(조사 전에는 비어 있다).
static MIC_DEVICES: std::sync::Mutex<Vec<voice_probe::AudioSource>> =
    std::sync::Mutex::new(Vec::new());

/// `engine.voice.microphone` → 마이크 콤보. 목록은 조사 결과(`MIC_DEVICES`)를 쓰고, 조사 전·실패 때는
/// "시스템 기본" + 저장된 값만 보인다(값을 잃지 않는다).
fn push_voice_microphone_to_ui(ui: &SettingsWindow, saved: &str) {
    use voice_probe::mic_choices;
    let tr = ui.global::<Tr>();
    let devices = MIC_DEVICES.lock().map(|g| g.clone()).unwrap_or_default();
    let missing = if saved.is_empty() {
        String::new()
    } else {
        format!("{} {}", saved, tr.get_voice_microphone_missing())
    };
    let c = mic_choices(&devices, saved, tr.get_voice_microphone_default().as_str(), &missing);
    // 조사 전(목록 비어 있음)에 저장값이 없으면 "기본" 한 항목뿐이다 — mic_choices 가 이미 그렇게 만든다.
    if let Ok(mut g) = MIC_NAMES.lock() {
        (*g).clone_from(&c.names);
    }
    ui.set_voice_microphone_options(string_model(c.labels.iter().map(|s| s.as_str().into()).collect()));
    ui.set_voice_microphone_index(i32::try_from(c.selected).unwrap_or(i32::MAX));
}

/// 마이크 콤보 번호 → 저장할 장치 이름 (범위 밖·미조사는 `fallback` 그대로).
fn voice_microphone_from_index(i: i32, fallback: &str) -> String {
    MIC_NAMES
        .lock()
        .ok()
        .and_then(|g| usize::try_from(i).ok().and_then(|i| g.get(i).cloned()))
        .unwrap_or_else(|| fallback.to_string())
}

/// 음성 중 키 입력 콤보 인덱스(0=멈춤 1=계속 듣기) ↔ 설정 값.
fn voice_key_interrupt_from_index(i: i32) -> unim::config::VoiceKeyInterrupt {
    use unim::config::VoiceKeyInterrupt;
    if i == 1 {
        VoiceKeyInterrupt::Continue
    } else {
        VoiceKeyInterrupt::Stop
    }
}

fn voice_key_interrupt_to_index(k: unim::config::VoiceKeyInterrupt) -> i32 {
    i32::from(k == unim::config::VoiceKeyInterrupt::Continue)
}

/// 연산 장치 콤보 인덱스 → 설정 값.
fn voice_backend_from_index(i: i32) -> unim::config::VoiceBackend {
    use unim::config::VoiceBackend;
    match i {
        1 => VoiceBackend::Gpu,
        2 => VoiceBackend::Cpu,
        _ => VoiceBackend::Auto,
    }
}

/// `engine.notify` → 알림 페이지 컨트롤.
fn push_notify_to_ui(ui: &SettingsWindow, n: &NotifyConfig) {
    let tr = ui.global::<Tr>();
    ui.set_notify_enabled(n.enabled);
    ui.set_notify_duration(unim_num::u32_to_f32(n.duration_ms));
    // 콤보 순서: 언어 = 자동/한국어/영어, 모서리 = 자동/우상/우하/좌상/좌하 (GTK 와 동일).
    ui.set_notify_language_options(string_model(vec![
        tr.get_notify_lang_auto(),
        tr.get_notify_lang_ko(),
        tr.get_notify_lang_en(),
    ]));
    ui.set_notify_language_index(match n.language {
        NotifyLanguage::Auto => 0,
        NotifyLanguage::Ko => 1,
        NotifyLanguage::En => 2,
    });
    ui.set_notify_corner_options(string_model(vec![
        tr.get_notify_corner_auto(),
        tr.get_notify_corner_top_right(),
        tr.get_notify_corner_bottom_right(),
        tr.get_notify_corner_top_left(),
        tr.get_notify_corner_bottom_left(),
    ]));
    ui.set_notify_corner_index(match n.corner {
        NotifyCorner::Auto => 0,
        NotifyCorner::TopRight => 1,
        NotifyCorner::BottomRight => 2,
        NotifyCorner::TopLeft => 3,
        NotifyCorner::BottomLeft => 4,
    });
    ui.set_notify_show_text(n.show_text);
    ui.set_notify_ev_atf_corrected(n.event_enabled("atf_corrected"));
    ui.set_notify_ev_atf_suppressed(n.event_enabled("atf_suppressed"));
    ui.set_notify_ev_blacklist_learned(n.event_enabled("blacklist_learned"));
    ui.set_notify_ev_password_enter(n.event_enabled("password_enter"));
    ui.set_notify_ev_password_leave(n.event_enabled("password_leave"));
    ui.set_notify_ev_mode_toggle_suppressed(n.event_enabled("mode_toggle_suppressed"));
    ui.set_notify_ev_mode_changed(n.event_enabled("mode_changed"));
    ui.set_notify_ev_feature_toggled(n.event_enabled("feature_toggled"));
    ui.set_notify_ev_feature_result(n.event_enabled("feature_result"));
}

/// 알림 페이지 컨트롤 → `engine.notify`. 이벤트 스위치는 리스트로 직렬화하되 목록의
/// 미지 원소(향후 이벤트)는 건드리지 않는다.
fn pull_notify_from_ui(ui: &SettingsWindow, n: &mut NotifyConfig) {
    n.enabled = ui.get_notify_enabled();
    // Slider 는 float 값을 주므로 반올림 후 정수 범위로 clamp 한다.
    n.duration_ms =
        unim_num::f32_to_u32(ui.get_notify_duration().round()).clamp(NOTIFY_DURATION_MIN, NOTIFY_DURATION_MAX);
    n.language = match ui.get_notify_language_index() {
        1 => NotifyLanguage::Ko,
        2 => NotifyLanguage::En,
        _ => NotifyLanguage::Auto,
    };
    n.corner = match ui.get_notify_corner_index() {
        1 => NotifyCorner::TopRight,
        2 => NotifyCorner::BottomRight,
        3 => NotifyCorner::TopLeft,
        4 => NotifyCorner::BottomLeft,
        _ => NotifyCorner::Auto,
    };
    n.show_text = ui.get_notify_show_text();
    // 설정명 순서 = `NOTIFY_EVENT_NAMES`.
    for (name, on) in [
        ("atf_corrected", ui.get_notify_ev_atf_corrected()),
        ("atf_suppressed", ui.get_notify_ev_atf_suppressed()),
        ("blacklist_learned", ui.get_notify_ev_blacklist_learned()),
        ("password_enter", ui.get_notify_ev_password_enter()),
        ("password_leave", ui.get_notify_ev_password_leave()),
        ("mode_toggle_suppressed", ui.get_notify_ev_mode_toggle_suppressed()),
        ("mode_changed", ui.get_notify_ev_mode_changed()),
        ("feature_toggled", ui.get_notify_ev_feature_toggled()),
        ("feature_result", ui.get_notify_ev_feature_result()),
    ] {
        n.set_event(name, on);
    }
}

fn string_model(items: Vec<SharedString>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items))
}

/// 레지스트리에서 프로필을 찾아 inherits까지 해석한다. 실패 시 `None`.
fn load_profile(name: &str) -> Option<LayoutProfile> {
    let reg = ProfileRegistry::new();
    let raw = reg.find_raw(name)?;
    resolve_inherits(&raw, &reg).ok()
}

/// 선택된 자판 프로필의 규칙 세트 → UI 항목 목록.
///
/// active 판정 (GTK `settings_dialog` 와 동일):
///   `config.active_rule_sets` Some(list) → 명시 override (빈 list = 모두 OFF)
///   None → 프로필의 `active_rule_sets` 또는 각 `rule_set.active`
fn rule_set_items_for(cfg: &Config, profile: &LayoutProfile) -> Vec<RuleSetItem> {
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
fn moachigi_is_enabled(chord_window_ms: Option<u16>) -> bool {
    matches!(chord_window_ms, Some(n) if (10..=200).contains(&n))
}

/// 현재 자판 프로필의 moachigi capability + config `chord_window` 상태를 UI 에 반영.
/// - supported: 프로필이 `moachigi` capability 를 선언한 자판인가(안마태 등).
/// - enabled: `chord_window_ms` 가 유효 활성값인가.
/// - window: 슬라이더 표시값(비활성이면 권장 기본 60ms).
fn push_moachigi_to_ui(ui: &SettingsWindow, cfg: &Config, profile: Option<&LayoutProfile>) {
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
fn is_noshift_layout(cfg: &Config) -> bool {
    cfg.engine.korean.effective_layout_name() == KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT
}

fn fmt_blacklist(tr: &Tr, e: &BlacklistEntry) -> String {
    let dir = match e.direction {
        Direction::Forward => tr.get_dir_forward(),
        Direction::Reverse => tr.get_dir_reverse(),
    };
    let st = match e.status {
        EntryStatus::Tentative => tr.get_st_tentative(),
        EntryStatus::Confirmed => tr.get_st_confirmed(),
        EntryStatus::Inactive => tr.get_st_inactive(),
    };
    // 리눅스 GUI 미러링: 교정 결과(한글형)를 계산해 "원본 → 변환" 병기(단어 저장 안 함).
    // Forward(영→한): 입력 영문 ascii → 교정 한글 / Reverse(한→영): 입력 한글 → 교정 영문.
    let korean = unim::typefix::eng_to_kor(&e.ascii, &e.korean_layout, &e.english_layout);
    let pair = match e.direction {
        Direction::Forward => format!("{} → {}", e.ascii, korean),
        Direction::Reverse => format!("{} → {}", korean, e.ascii),
    };
    tr.invoke_blacklist_entry(pair.as_str().into(), dir, st, i32::try_from(e.hit_count).unwrap_or(i32::MAX))
        .to_string()
}

fn fmt_userdict(w: &ReverseWord) -> String {
    match &w.note {
        Some(n) if !n.is_empty() => format!("{} — {n}", w.word),
        _ => w.word.clone(),
    }
}

/// `AutoTypeFix` 설정 → UI 프로퍼티 일괄 반영. 초기 주입·프리셋 적용·기본값
/// 복원·되돌리기 네 경로에서 공통 사용(중복 제거, 값 동기화 누락 방지).
fn push_atf_to_ui(ui: &SettingsWindow, a: &AutoTypeFixConfig) {
    ui.set_atf_enabled(a.enabled);
    ui.set_atf_forward(a.forward);
    ui.set_atf_reverse(a.reverse);
    // 수치 항목은 Slider(값 라벨 병기) 와 양방향 바인딩하므로 float 로 노출한다.
    // Rust 는 저장 시 반올림해 정수 config 필드로 되돌린다(모아치기 슬라이더와 동일 패턴).
    ui.set_atf_kor_threshold(f32::from(a.kor_syllable_threshold));
    ui.set_atf_eng_min_length(f32::from(a.eng_word_min_length));
    ui.set_atf_forward_window(unim_num::u32_to_f32(a.forward_time_window_ms));
    ui.set_atf_reverse_window(unim_num::u32_to_f32(a.reverse_time_window_ms));
    ui.set_atf_tentative_expiry(f32::from(a.tentative_expiry_hours));
    ui.set_atf_observation_timeout(f32::from(a.observation_timeout_secs));
    ui.set_atf_skip_english_word(a.suppress.english_word);
    ui.set_atf_skip_complete_syllable(a.suppress.complete_syllable);
    ui.set_atf_rollback_detection(a.suppress.rollback);
    ui.set_atf_user_dict_enabled(a.user_dict.enabled);
    // 토글 단축키 3종 (옵트인) — 빈 목록이면 빈 문자열로 노출.
    ui.set_atf_toggle_enabled_keys(a.toggle_enabled_keys.join(", ").into());
    ui.set_atf_toggle_forward_keys(a.toggle_forward_keys.join(", ").into());
    ui.set_atf_toggle_reverse_keys(a.toggle_reverse_keys.join(", ").into());
}

/// 오타 교정 강도 프리셋 (0=보수적, 1=표준, 2=적극적)이 세팅하는 값: (한글 음절 임계값, 영문 최소 길이, 감지창 ms).
/// 적용(`apply_atf_preset`)과 '현재 적용됨' 판정(`active_atf_preset`)이 같은 표를 쓴다.
fn atf_preset_values(preset: i32) -> (u8, u8, u32) {
    match preset {
        0 => (4, 7, 2000), // 보수적: 더 많은 근거를 모은 뒤 교정 → 오탐 최소
        2 => (2, 3, 5000), // 적극적: 짧은 입력·긴 감지창으로 더 자주 교정
        _ => (3, 5, 3500), // 표준(1): 균형
    }
}

/// 오타 교정 강도 프리셋 (0=보수적, 1=표준, 2=적극적).
/// 인지부하가 큰 임계값·단어 길이·감지창만 일괄 세팅하고, 만료/관찰 타임아웃과
/// 불리언 옵션(사전·롤백 등)은 사용자가 고급에서 정한 값을 존중해 건드리지 않는다.
/// 세 프리셋은 단조 증가(보수적→적극적)로 교정 적극성이 커진다. 모든 값은
/// config clamp 허용 범위(kor 2~6, eng 3~8, window 500~5000) 안이다.
fn apply_atf_preset(a: &mut AutoTypeFixConfig, preset: i32) {
    let (kor, eng, window) = atf_preset_values(preset);
    a.kor_syllable_threshold = kor;
    a.eng_word_min_length = eng;
    a.forward_time_window_ms = window;
    a.reverse_time_window_ms = window;
}

/// 지금 값이 가리키는 강도 프리셋 번호(0~2). 프리셋이 건드리는 네 값이 모두 같을 때만
/// 일치로 보며, 하나라도 다르면(고급에서 직접 조정함) -1.
fn active_atf_preset(a: &AutoTypeFixConfig) -> i32 {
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
/// (kor 2·eng 5·감지창 5000) '직접 조정한 값'이 아니라 '기본값'으로 따로 알려 준다.
fn atf_strength_is_default(a: &AutoTypeFixConfig) -> bool {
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
fn onehand_preset_applied(cfg: &Config, moachigi_supported: impl FnOnce() -> bool) -> bool {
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
fn relaxed_preset_applied(cfg: &Config, moachigi_supported: impl FnOnce() -> bool) -> bool {
    let a = &cfg.engine.auto_typefix;
    cfg.engine.ignore_key_repeat
        && a.forward_time_window_ms == AUTO_TYPEFIX_TIME_WINDOW_MAX
        && a.reverse_time_window_ms == AUTO_TYPEFIX_TIME_WINDOW_MAX
        && a.observation_timeout_secs == AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX
        && (!moachigi_supported() || cfg.engine.korean.chord_window_ms == Some(RELAXED_CHORD_WINDOW_MS))
}

/// '넉넉한 타이밍' 프리셋이 지원 자판에 거는 모아치기 조합창(ms).
const RELAXED_CHORD_WINDOW_MS: u16 = 150;

thread_local! {
    /// (자판 이름, 모아치기 지원 여부) 캐시 — 프리셋 판정이 저장 때마다 프로필 레지스트리를
    /// 다시 읽지 않게 한다. 자판 이름이 바뀌면 다시 계산한다.
    static MOACHIGI_SUPPORT_CACHE: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
}

/// 현재 한글 자판이 모아치기를 지원하는가(자판 이름 기준 캐시).
fn layout_supports_moachigi(cfg: &Config) -> bool {
    let name = cfg.engine.korean.effective_layout_name();
    MOACHIGI_SUPPORT_CACHE.with(|c| {
        if let Some((n, v)) = c.borrow().as_ref() {
            if *n == name {
                return *v;
            }
        }
        let v = load_profile(&name).is_some_and(|p| p.moachigi.is_some());
        *c.borrow_mut() = Some((name, v));
        v
    })
}

/// 프리셋 '현재 적용됨' 표시 → UI. 저장이 성공한 경로(`persist_and_report`)와 초기 로드에서
/// 호출한다(비교는 여기서만, Slint 는 표시만).
fn push_preset_state(ui: &SettingsWindow, cfg: &Config) {
    let a = &cfg.engine.auto_typefix;
    ui.set_atf_active_preset(active_atf_preset(a));
    ui.set_atf_strength_default(atf_strength_is_default(a));
    ui.set_preset_onehand_active(onehand_preset_applied(cfg, || layout_supports_moachigi(cfg)));
    ui.set_preset_relaxed_active(relaxed_preset_applied(cfg, || layout_supports_moachigi(cfg)));
}

/// config.json 저장 + (Linux) 데몬 통지를 한 곳으로 수렴하는 헬퍼.
///
/// 기존 GTK 설정창의 `save_and_notify` 와 동일했던 계약:
///   ① `Config::save_to_default_path()` 로 파일 선저장
///   ② 성공 시에만 `platform::notify_config_saved` 로 데몬에 통지
///      (Linux = `DBus` `SetConfigJson` fire-and-forget → 데몬이 저장 +
///       `ConfigChangedJson` 브로드캐스트, Windows = no-op — TSF DLL 이 mtime 폴링).
/// 저장 실패 시 통지하지 않고 `Err` 를 그대로 돌려 호출부가 상태 문구를 정하게 한다.
/// 모든 config 저장 사이트를 이 헬퍼로 수렴해 통지 누락을 구조적으로 막는다
/// (blacklist/userdict 저장은 데몬 mtime 감지로 충분하므로 이 헬퍼를 쓰지 않는다).
pub(crate) fn persist_config(cfg: &Config, label: &str) -> Result<(), unim::config::ConfigError> {
    // F7: 저장 직전 디스크 상태를 재로드해 UI 가 소유하지 않은 필드(데몬/CLI 가
    // 설정 창이 뜬 사이 라이브로 바꿨을 수 있는 값)를 보존한다. UI-소유 필드만
    // in-memory 값으로 덮어써 저장하고, 실제 저장된 config 로 데몬에 통지한다.
    let mut disk = Config::load_from_default_path();
    merge_ui_owned(&mut disk, cfg);
    disk.save_to_default_path()?;
    // 검증자 지적(BLOCKER, M-07 재발): baseline 을 "세션 시작값" 으로 고정해 두면
    // 세션 중 어떤 필드를 껐다가 다시 켜서(=세션 시작값으로 복귀) 저장하면
    // `merge_field` 가 "미변경" 으로 오판해 disk(이전 저장값)를 그대로 보존해버려
    // 방금 한 저장이 무시된다. baseline 을 "마지막으로 저장한 값" 으로 갱신해
    // `unim-tsf/src/settings_dialog.rs` 의 저장 후 baseline 갱신 계약과 맞춘다.
    set_config_baseline(&disk);
    platform::notify_config_saved(&disk, label);
    Ok(())
}

thread_local! {
    /// M-07(GAP-config-02) 세션 baseline — 설정 창 시작 시 로드된 config 의 스냅샷(세션
    /// 동안 불변, `set_config_baseline` 로 1회 고정). `merge_ui_owned` 가 "이 세션에서
    /// 사용자가 실제로 이 필드를 건드렸는가" 를 판별하는 데만 쓴다. Slint 이벤트 루프는
    /// 메인 스레드 단일 실행이라 스레드 간 공유가 필요 없어 `Mutex` 대신 `thread_local`.
    static CONFIG_BASELINE: RefCell<Option<Config>> = const { RefCell::new(None) };
}

/// `main()` 시작 시 1회 호출 — 이후 세션 동안 `merge_ui_owned` 의 lost-update 판별
/// 기준선을 고정한다. 테스트 등 호출하지 않는 경로는 baseline 이 `None` 으로 남아
/// 종전과 동일하게 "UI 값 무조건 우선" 으로 동작한다(회귀 0).
fn set_config_baseline(cfg: &Config) {
    CONFIG_BASELINE.with(|b| *b.borrow_mut() = Some(cfg.clone()));
}

/// `Debug` 포맷 비교로 값 동치를 판정한다. `merge_field` 가 다루는 타입 다수
/// (`AutoTypeFixConfig` 등)가 `PartialEq` 를 구현하지 않아(코어 `src/config.rs` 소유,
/// 이 크레이트에서 손댈 수 없음) 이미 파생돼 있는 `Debug` 로 근사 동치를 본다 —
/// "세션 중 안 바뀜" 판정에만 쓰이므로 정확한 구조적 동치가 아니어도 충분하다.
fn debug_eq<T: std::fmt::Debug>(a: &T, b: &T) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

/// M-07(GAP-config-02): baseline 대비 세션 중 미변경이면 disk(외부 변경, 예: CLI) 값을
/// 보존하고, 변경됐으면 ui(이 세션에서 사용자가 실제로 바꾼 값)를 확정한다. baseline
/// 미확보(`None`)면 종전과 동일하게 무조건 ui 를 채택한다.
fn merge_field<T: Clone + std::fmt::Debug>(dst: &mut T, baseline: Option<&T>, ui: &T) {
    match baseline {
        Some(b) if debug_eq(b, ui) => {} // 세션 중 미변경 — disk(외부 변경) 보존.
        _ => *dst = ui.clone(),
    }
}

/// F7: 디스크에서 재로드한 `disk` 에 UI 가 소유·편집하는 필드만 in-memory(`ui`)
/// 값으로 덮어쓴다. UI 가 노출하지 않는 필드는 `disk` 값을 그대로 보존해, 설정
/// 창이 열려 있는 동안 외부(데몬/CLI)에서 바뀐 값을 저장 시 되돌리지 않게 한다.
///
/// UI-소유 필드(이 설정앱이 실제 편집하는 것):
///   `engine.{default_category`, `mode_sharing`, `toggle_keys`, `hanja_keys`, `app_rules`,
///           `toggle_announce_beep`, `auto_typefix`, `auto_english`, notify,
///           snippet.{enabled, trigger, `exclude_apps`, `register_keys`, `undo_keys`}},
///   engine.korean.{layout, `active_rule_sets`, `layout_rule_sets`, `bidirectional_combine`,
///                  `chord_window_ms`, `vowel_pull.stretch_cancel`, `unpack_lone_double`, `commit_unit`, `hanja_output_format`, `word_mode_apps`},
///   engine.english.layout.
/// `ignore_key_repeat` 는 양 플랫폼 UI-소유(Windows·Linux 모두 설정에 노출)라 UI 값으로
///   덮어쓴다 — Linux 는 데몬 repeat 게이트가 이 값을 집행한다.
///
/// M-07(GAP-config-02): 위 목록은 "UI-소유 필드는 disk 값을 무조건 덮어쓴다" 는 뜻이라,
/// 설정 창이 떠 있는 동안 CLI/DBus 가 UI-소유 필드를 바꿔도 저장 시 그 변경이 사라졌다
/// (창 시작 시점 in-memory 값이 항상 이김). 이제 각 필드는 세션 baseline 대비 "이 세션
/// 에서 사용자가 실제로 건드렸는가" 로 한 번 더 걸러, 안 건드린 필드는 disk(외부 변경)
/// 값을 보존한다. baseline 부재(테스트 등)는 종전 동작(ui 우선)과 바이트 동일하다.
fn merge_ui_owned(disk: &mut Config, ui: &Config) {
    let baseline = CONFIG_BASELINE.with(|b| b.borrow().clone());
    let be = baseline.as_ref().map(|c| &c.engine);
    let bk = be.map(|e| &e.korean);

    let d = &mut disk.engine;
    let u = &ui.engine;

    merge_field(&mut d.default_category, be.map(|e| &e.default_category), &u.default_category);
    merge_field(&mut d.mode_sharing, be.map(|e| &e.mode_sharing), &u.mode_sharing);
    merge_field(&mut d.toggle_keys, be.map(|e| &e.toggle_keys), &u.toggle_keys);
    merge_field(&mut d.hanja_keys, be.map(|e| &e.hanja_keys), &u.hanja_keys);
    merge_field(&mut d.app_rules, be.map(|e| &e.app_rules), &u.app_rules);
    merge_field(
        &mut d.toggle_announce_beep,
        be.map(|e| &e.toggle_announce_beep),
        &u.toggle_announce_beep,
    );
    merge_field(&mut d.auto_typefix, be.map(|e| &e.auto_typefix), &u.auto_typefix);
    merge_field(&mut d.auto_english, be.map(|e| &e.auto_english), &u.auto_english);
    merge_field(&mut d.notify, be.map(|e| &e.notify), &u.notify);
    // 상용구 설정: 필드별로 합친다(창이 열린 동안 CLI 가 바꾼 다른 필드를 되돌리지 않는다).
    merge_field(&mut d.snippet.enabled, be.map(|e| &e.snippet.enabled), &u.snippet.enabled);
    merge_field(&mut d.snippet.trigger, be.map(|e| &e.snippet.trigger), &u.snippet.trigger);
    merge_field(
        &mut d.snippet.exclude_apps,
        be.map(|e| &e.snippet.exclude_apps),
        &u.snippet.exclude_apps,
    );
    merge_field(
        &mut d.snippet.register_keys,
        be.map(|e| &e.snippet.register_keys),
        &u.snippet.register_keys,
    );
    merge_field(
        &mut d.snippet.undo_keys,
        be.map(|e| &e.snippet.undo_keys),
        &u.snippet.undo_keys,
    );
    merge_field(&mut d.korean.layout, bk.map(|k| &k.layout), &u.korean.layout);
    merge_field(
        &mut d.korean.active_rule_sets,
        bk.map(|k| &k.active_rule_sets),
        &u.korean.active_rule_sets,
    );
    merge_field(
        &mut d.korean.layout_rule_sets,
        bk.map(|k| &k.layout_rule_sets),
        &u.korean.layout_rule_sets,
    );
    merge_field(
        &mut d.korean.bidirectional_combine,
        bk.map(|k| &k.bidirectional_combine),
        &u.korean.bidirectional_combine,
    );
    merge_field(
        &mut d.korean.vowel_pull.stretch_cancel,
        bk.map(|k| &k.vowel_pull.stretch_cancel),
        &u.korean.vowel_pull.stretch_cancel,
    );
    merge_field(
        &mut d.korean.unpack_lone_double,
        bk.map(|k| &k.unpack_lone_double),
        &u.korean.unpack_lone_double,
    );
    merge_field(
        &mut d.korean.chord_window_ms,
        bk.map(|k| &k.chord_window_ms),
        &u.korean.chord_window_ms,
    );
    merge_field(&mut d.korean.commit_unit, bk.map(|k| &k.commit_unit), &u.korean.commit_unit);
    merge_field(
        &mut d.korean.hanja_output_format,
        bk.map(|k| &k.hanja_output_format),
        &u.korean.hanja_output_format,
    );
    merge_field(
        &mut d.korean.word_mode_apps,
        bk.map(|k| &k.word_mode_apps),
        &u.korean.word_mode_apps,
    );
    merge_field(&mut d.english.layout, be.map(|e| &e.english.layout), &u.english.layout);
    // ignore_key_repeat: 양 플랫폼 UI-소유 (Linux 데몬 집행 + UI 노출과 정합).
    merge_field(&mut d.ignore_key_repeat, be.map(|e| &e.ignore_key_repeat), &u.ignore_key_repeat);
    // 음성 입력 토글 단축키: Linux UI 소유(GTK 설정창과 같은 필드).
    // 모델별 옵션은 CLI(`unim-cli voice model option`)도 직접 쓰므로 키 단위로 합친다 — 이 창에서 바꾼 모델의
    // 항목만 덮고, 창이 열린 동안 밖에서 바꾼 다른 모델의 항목은 남긴다.
    let disk_opts = d.voice.model_options.clone();
    merge_field(&mut d.voice, be.map(|e| &e.voice), &u.voice);
    let base_opts = be.map(|e| &e.voice.model_options);
    let mut merged = disk_opts;
    let keys: std::collections::BTreeSet<&String> =
        u.voice.model_options.keys().chain(base_opts.into_iter().flat_map(|b| b.keys())).collect();
    for k in keys {
        let ui_v = u.voice.model_options.get(k);
        if base_opts.is_some_and(|b| b.get(k) == ui_v) {
            continue; // 이 창에서 안 바꿈 — 디스크 값 유지
        }
        match ui_v {
            Some(v) => {
                merged.insert(k.clone(), v.clone());
            }
            None => {
                merged.remove(k);
            }
        }
    }
    d.voice.model_options = merged;
}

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

/// 되돌리기 가능 시간(ms). 삭제·복원 직후 토스트의 남은 시간 표시와 [되돌리기] 단추 수명이
/// 같은 카운터(`toast-remaining-ms`)를 쓰고, 그 시작값이 이 상수다. 확인창·설명 문구의 "5초"와
/// 같아야 하며 시험(`undo_window_matches_slint_and_texts`)이 확인한다.
const UNDO_WINDOW_MS: i32 = 5000;

/// 삭제·복원 직후의 되돌리기 토스트를 띄운다(이미 떠 있으면 남은 시간을 다시 채운다).
fn show_undo_toast(ui: &SettingsWindow, message: SharedString) {
    ui.set_toast_message(message);
    ui.set_toast_undoable(true);
    ui.set_toast_remaining_ms(UNDO_WINDOW_MS);
    ui.set_toast_visible(true);
}

/// 억제 단어 목록의 상태별 개수 (확정, 임시, 비활성) — 삭제 확인창 상세 행용.
fn blacklist_status_counts(entries: &[BlacklistEntry]) -> (i32, i32, i32) {
    let mut c = (0, 0, 0);
    for e in entries {
        match e.status {
            EntryStatus::Confirmed => c.0 += 1,
            EntryStatus::Tentative => c.1 += 1,
            EntryStatus::Inactive => c.2 += 1,
        }
    }
    c
}

fn refresh_blacklist(ui: &SettingsWindow, bl: &Blacklist) {
    let tr = ui.global::<Tr>();
    let (confirmed, tentative, inactive) = blacklist_status_counts(&bl.entries);
    ui.set_bl_count_confirmed(confirmed);
    ui.set_bl_count_tentative(tentative);
    ui.set_bl_count_inactive(inactive);
    let items: Vec<StandardListViewItem> = bl
        .entries
        .iter()
        .map(|e| StandardListViewItem::from(SharedString::from(fmt_blacklist(&tr, e))))
        .collect();
    ui.set_blacklist_model(ModelRc::new(VecModel::from(items)));
    ui.set_atf_bl_corrupt_text(if bl.is_unreadable() {
        tr.invoke_atf_file_corrupt(path_text(Blacklist::default_path()).as_str().into())
    } else {
        "".into()
    });
}

fn path_text(p: Option<std::path::PathBuf>) -> String {
    p.map(|x| x.display().to_string()).unwrap_or_default()
}

/// 저장 실패 안내. 읽을 수 없는 파일 때문이면 경로와 함께 그렇게 알린다(배너도 함께 뜬다).
fn report_atf_save_err(ui: &SettingsWindow, e: &std::io::Error, path: Option<std::path::PathBuf>) {
    let tr = ui.global::<Tr>();
    if unim::atomic_io::is_unreadable_err(e) {
        ui.set_status_text(tr.invoke_atf_file_corrupt(path_text(path).as_str().into()));
    } else {
        ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into()));
    }
}

/// 새로 읽은 억제 단어를 저장하고 표시본을 맞춘다. 실패하면 디스크 상태로 되돌리고 안내한다.
fn bl_commit(ui: &SettingsWindow, slot: &mut Blacklist, mut fresh: Blacklist) -> bool {
    let ok = match fresh.save_to_default_path() {
        Ok(()) => {
            *slot = fresh;
            true
        }
        Err(e) => {
            *slot = Blacklist::load_from_default_path();
            report_atf_save_err(ui, &e, Blacklist::default_path());
            false
        }
    };
    refresh_blacklist(ui, slot);
    ok
}

fn ud_commit(ui: &SettingsWindow, slot: &mut UserDictionary, mut fresh: UserDictionary) -> bool {
    let ok = match fresh.save_to_default_path() {
        Ok(()) => {
            *slot = fresh;
            true
        }
        Err(e) => {
            *slot = UserDictionary::load_from_default_path();
            report_atf_save_err(ui, &e, UserDictionary::default_path());
            false
        }
    };
    refresh_userdict(ui, slot);
    ok
}

/// 행에 보인 억제 단어 항목(ascii·방향·자판 조합)의 현재 파일 속 위치.
fn bl_find(bl: &Blacklist, shown: &BlacklistEntry) -> Option<usize> {
    bl.entries.iter().position(|e| {
        e.ascii == shown.ascii
            && e.direction == shown.direction
            && e.korean_layout == shown.korean_layout
            && e.english_layout == shown.english_layout
    })
}

/// 행에 보인 사용자 사전 항목(단어·메모·등록 시각 전부 일치)의 현재 파일 속 위치.
fn ud_find(ud: &UserDictionary, shown: &ReverseWord) -> Option<usize> {
    ud.reverse_words
        .iter()
        .position(|e| e.word == shown.word && e.note == shown.note && e.added_at == shown.added_at)
}

// ───────────────────────── 한자 사용자 사전 ─────────────────────────
//
// 규칙(HANJA_USERDICT_SPEC §6·§8): 화면용 사본(`HanjaPage::dict`)은 **표시·검증 전용**이다.
// 쓰기는 항상 디스크에서 다시 읽어(`load_default`) 그 사본에 적용하고 저장한다. 행은
// 인덱스가 아니라 `(한글, 한자)` 쌍으로 찾는다. 읽을 수 없는 파일은 절대 덮어쓰지 않는다.
// 항목 내용(한글·한자·뜻)은 로그에 남기지 않는다 — 이 모듈은 아무것도 출력하지 않는다.

/// 파일 서명(mtime, 길이). 파일이 없으면 `None`.
type HanjaSig = Option<(SystemTime, u64)>;

struct HanjaPage {
    /// 마지막으로 읽은 내용(표시·검증용). 읽기 실패 시 빈 사전.
    dict: HanjaUserDict,
    /// 폼이 묶여 있는 행의 (표시 위치, 선택 시점 전체 스냅샷). `Some` 이면 [고친 내용 저장] 대상.
    editing: Option<(usize, HanjaUserEntry)>,
    sig: HanjaSig,
    model: Rc<VecModel<StandardListViewItem>>,
}

type HanjaState = Rc<RefCell<HanjaPage>>;

/// 화면에 보이던 행(`shown_idx`, 스냅샷 `snap`)이 방금 읽은 사전의 어느 위치인지 찾는다.
/// 같은 (한글, 한자) 가 여럿이어도 **전체 필드(뜻·`added_at` 포함)가 같은** 항목만 인정한다:
/// 표시 위치의 항목이 스냅샷과 완전히 같으면 그것, 아니면 완전히 같은 마지막 항목, 없으면 `None`.
fn hanja_locate(d: &HanjaUserDict, shown_idx: usize, snap: &HanjaUserEntry) -> Option<usize> {
    if d.entries.get(shown_idx) == Some(snap) {
        return Some(shown_idx);
    }
    d.entries.iter().rposition(|e| e == snap)
}

fn hanja_file_sig() -> HanjaSig {
    let path = HanjaUserDict::default_path()?;
    let md = std::fs::metadata(path).ok()?;
    Some((md.modified().ok()?, md.len()))
}

fn hanja_err_text(tr: &Tr, e: &EntryError) -> String {
    match e {
        EntryError::HangulEmpty => tr.get_hd_err_hangul_empty().to_string(),
        EntryError::HangulNotSyllable { ch, pos } => tr
            .invoke_hd_err_not_syllable(i32::try_from(*pos).unwrap_or(i32::MAX) + 1, ch.to_string().as_str().into())
            .to_string(),
        EntryError::HangulTooLong { len } => tr
            .invoke_hd_err_too_long(i32::try_from(*len).unwrap_or(i32::MAX), i32::try_from(HANJA_MAX_KEY_CHARS).unwrap_or(i32::MAX))
            .to_string(),
        EntryError::HanjaLenMismatch { hangul, hanja } => tr
            .invoke_hd_err_len_mismatch(i32::try_from(*hangul).unwrap_or(i32::MAX), i32::try_from(*hanja).unwrap_or(i32::MAX))
            .to_string(),
        EntryError::HanjaNotHan { ch, pos } => tr
            .invoke_hd_err_not_han(i32::try_from(*pos).unwrap_or(i32::MAX) + 1, ch.to_string().as_str().into())
            .to_string(),
        EntryError::MeaningTooLong { len } => tr
            .invoke_hd_err_meaning_long(i32::try_from(*len).unwrap_or(i32::MAX), i32::try_from(unim::hanja::user_dict::MEANING_MAX_CHARS).unwrap_or(i32::MAX))
            .to_string(),
        EntryError::MeaningControl => tr.get_hd_err_meaning_control().to_string(),
        EntryError::Duplicate => tr.get_hd_err_dup().to_string(),
        EntryError::NotFound => tr.get_hd_err_notfound().to_string(),
    }
}

fn hanja_row_text(tr: &Tr, d: &HanjaUserDict, idx: usize) -> String {
    let e = &d.entries[idx];
    if let Some(err) = d.entry_error(idx) { tr
    .invoke_hd_row_invalid(
        e.hangul.as_str().into(),
        e.hanja.as_str().into(),
        hanja_err_text(tr, &err).as_str().into(),
    )
    .to_string() } else {
        let note = match e.meaning.as_deref() {
            Some(m) if !m.is_empty() => m.to_string(),
            _ => format!("({})", tr.get_hd_meaning_auto()),
        };
        tr.invoke_hd_row(
            e.hangul.as_str().into(),
            e.hanja.as_str().into(),
            note.as_str().into(),
        )
        .to_string()
    }
}

/// 모델을 **제자리에서** 맞춘다. 통째로 바꾸면 목록 스크롤이 맨 위로 튀므로 바뀐 행만
/// 고치고 남는 행을 지운다/덧붙인다(삭제 뒤 스크롤 위치 유지).
fn sync_list_model(model: &VecModel<StandardListViewItem>, rows: Vec<String>) {
    let n = rows.len();
    for (i, text) in rows.into_iter().enumerate() {
        let item = StandardListViewItem::from(SharedString::from(text));
        if i < model.row_count() {
            if model.row_data(i).map(|r| r.text) != Some(item.text.clone()) {
                model.set_row_data(i, item);
            }
        } else {
            model.push(item);
        }
    }
    while model.row_count() > n {
        model.remove(model.row_count() - 1);
    }
}

/// 현재 폼 값 → (메시지, 종류 0/1/2, 추가 가능, 저장 가능). 중복은 화면용 사본으로 본다
/// (실제 쓰기 때 다시 읽어 한 번 더 확인).
fn hanja_form_state(ui: &SettingsWindow, st: &HanjaPage) -> (String, i32, bool, bool) {
    let tr = ui.global::<Tr>();
    let (h, j, m) = (
        ui.get_hanja_hangul().to_string(),
        ui.get_hanja_hanja().to_string(),
        ui.get_hanja_meaning().to_string(),
    );
    if h.trim().is_empty() && j.trim().is_empty() && m.trim().is_empty() {
        return (String::new(), 0, false, false);
    }
    let (h, j, _m) = match HanjaUserDict::validate(&h, &j, Some(&m)) {
        Ok(v) => v,
        // 한글이 비었으면 오류가 아니라 아직 입력 전이다.
        Err(EntryError::HangulEmpty) => {
            return (tr.get_hd_err_hangul_empty().to_string(), 1, false, false)
        }
        // 한자를 한 글자씩 넣는 중 — 모자라기만 하면 진행 안내로 보여 준다.
        Err(EntryError::HanjaLenMismatch { hangul, hanja }) if hanja < hangul => {
            let msg = if hanja == 0 {
                String::new()
            } else {
                tr.invoke_hd_msg_more_hanja(i32::try_from(hangul - hanja).unwrap_or(i32::MAX)).to_string()
            };
            return (msg, 1, false, false);
        }
        Err(e) => return (hanja_err_text(&tr, &e), 2, false, false),
    };
    let editing_idx = st
        .editing
        .as_ref()
        .and_then(|(i, snap)| hanja_locate(&st.dict, *i, snap));
    let same = |e: &HanjaUserEntry| e.hangul == h && e.hanja == j;
    let dup_any = st.dict.entries.iter().any(same);
    let dup_other = st
        .dict
        .entries
        .iter()
        .enumerate()
        .any(|(i, e)| Some(i) != editing_idx && same(e));
    if dup_other {
        return (tr.get_hd_err_dup().to_string(), 2, false, false);
    }
    // [추가] 는 같은 쌍이 이미 있으면(편집 중인 자기 자신 포함) 막고,
    // [고친 내용 저장] 은 편집 대상이 있고 다른 항목과 겹치지 않을 때만 연다.
    (String::new(), 0, !dup_any, editing_idx.is_some())
}

fn hanja_validate(ui: &SettingsWindow, st: &HanjaState) {
    let (msg, kind, can_add, can_save) = hanja_form_state(ui, &st.borrow());
    ui.set_hanja_msg(msg.into());
    ui.set_hanja_msg_kind(kind);
    ui.set_hanja_can_add(can_add);
    ui.set_hanja_can_save(can_save);
}

fn hanja_clear_form(ui: &SettingsWindow, st: &HanjaState) {
    st.borrow_mut().editing = None;
    ui.set_hanja_hangul("".into());
    ui.set_hanja_hanja("".into());
    ui.set_hanja_meaning("".into());
    ui.set_hanja_editing(false);
    hanja_validate(ui, st);
}

/// 디스크에서 다시 읽어 목록·깨짐 상태·개수·편집 대상을 갱신한다. 선택 인덱스는 범위만
/// 보정한다(호출부가 필요하면 덮어쓴다).
fn hanja_refresh(ui: &SettingsWindow, st: &HanjaState) {
    let tr = ui.global::<Tr>();
    let sig = hanja_file_sig();
    let loaded = HanjaUserDict::load_default();
    {
        let mut p = st.borrow_mut();
        p.sig = sig;
        match &loaded {
            Ok(d) => {
                p.dict = d.clone();
                ui.set_hanja_corrupt(false);
                ui.set_hanja_corrupt_text("".into());
                ui.set_hanja_can_quarantine(false);
            }
            Err(e) => {
                p.dict = HanjaUserDict::default();
                let path = HanjaUserDict::default_path()
                    .map(|x| x.display().to_string())
                    .unwrap_or_default();
                let text = match e {
                    LoadError::NewerVersion(v) => {
                        tr.invoke_hd_corrupt_newer(i32::from(*v), path.as_str().into())
                    }
                    other => tr.invoke_hd_corrupt_parse(
                        other.to_string().as_str().into(),
                        path.as_str().into(),
                    ),
                };
                ui.set_hanja_corrupt(true);
                ui.set_hanja_corrupt_text(text);
                // 이름 바꿔 보관은 "파싱 실패" 에만(SPEC §8). 새 버전·IO 오류는 읽기 전용 안내.
                ui.set_hanja_can_quarantine(matches!(e, LoadError::Parse { .. }));
            }
        }
        let rows: Vec<String> = (0..p.dict.entries.len())
            .map(|i| hanja_row_text(&tr, &p.dict, i))
            .collect();
        let n = rows.len();
        sync_list_model(&p.model, rows);
        ui.set_hanja_count_text(tr.invoke_hd_count(i32::try_from(n).unwrap_or(i32::MAX)));
        // 편집 대상이 사라졌으면(다른 곳에서 삭제·이름 변경) 폼의 묶임만 푼다(입력값은 둔다).
        let located = p
            .editing
            .as_ref()
            .and_then(|(i, snap)| hanja_locate(&p.dict, *i, snap));
        match (located, p.editing.as_mut()) {
            (Some(i), Some(e)) => e.0 = i,
            _ => p.editing = None,
        }
        ui.set_hanja_editing(p.editing.is_some());
        let sel = ui.get_hanja_selected();
        if sel >= i32::try_from(n).unwrap_or(i32::MAX) {
            ui.set_hanja_selected(i32::try_from(n).unwrap_or(i32::MAX) - 1);
        }
    }
    hanja_validate(ui, st);
}

fn hanja_meaning_arg(ui: &SettingsWindow) -> Option<String> {
    let m = ui.get_hanja_meaning().to_string();
    let m = m.trim();
    (!m.is_empty()).then(|| m.to_string())
}

/// 읽기 실패(깨짐 등) 시 호출부가 쓰기를 중단하고 화면을 깨짐 상태로 돌린다.
fn hanja_load_for_write(ui: &SettingsWindow, st: &HanjaState) -> Option<HanjaUserDict> {
    if let Ok(d) = HanjaUserDict::load_default() { Some(d) } else {
        hanja_refresh(ui, st);
        None
    }
}

fn refresh_userdict(ui: &SettingsWindow, ud: &UserDictionary) {
    let items: Vec<StandardListViewItem> = ud
        .reverse_words
        .iter()
        .map(|w| StandardListViewItem::from(SharedString::from(fmt_userdict(w))))
        .collect();
    ui.set_userdict_model(ModelRc::new(VecModel::from(items)));
    let tr = ui.global::<Tr>();
    ui.set_atf_ud_corrupt_text(if ud.is_unreadable() {
        tr.invoke_atf_file_corrupt(path_text(UserDictionary::default_path()).as_str().into())
    } else {
        "".into()
    });
}

/// I6: 파괴적 삭제 직전 상태 스냅샷 1개. '되돌리기' 토스트에서 복원한다.
/// 최근 삭제 하나만 되돌릴 수 있도록 항상 최신 스냅샷으로 덮어쓴다.
enum DeleteSnapshot {
    Blacklist(Blacklist),
    Userdict(UserDictionary),
    /// 한자 사용자 사전에서 지운 항목 1개 + 원래 위치 + 삭제 직후 파일 서명. 되돌리기는 파일이
    /// 그대로면 원래 위치에, 바뀌었으면 맨 뒤에(완전히 같은 항목이 없을 때만) 끼운다.
    HanjaDict(HanjaUserEntry, usize, HanjaSig),
    /// 오타 교정 '기본값으로 복원' 직전의 `AutoTypeFix` 설정. 되돌리기 시 그대로
    /// 되돌려 사용자가 실수로 복원해도 이전 튜닝을 잃지 않게 한다(WCAG 3.3.4).
    AtfDefaults(AutoTypeFixConfig),
    /// 상용구 삭제 1건. 되돌리기는 `snippet_ui::undo_delete`.
    Snippet(snippet_ui::SnippetUndo),
}

/// fontconfig(`fc-match`)로 한국어 지원 폰트의 실제 패밀리명을 질의한다.
///
/// `%{family}` 는 콤마로 여러 값을 반환할 수 있어 첫 패밀리만 취한다. fc-match 미설치·
/// 실패·빈 결과는 `None` → 호출부가 Noto 로 폴백한다. 시작 시 1회 동기 호출.
#[cfg(target_os = "linux")]
fn linux_korean_font_family() -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family}", ":lang=ko"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first = stdout.split(',').next().unwrap_or("").trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

/// 창의 `app_id` — **설치되는 `.desktop` 파일명(확장자 제외)과 반드시 같아야 한다.**
///
/// 데스크톱 셸은 창의 `app_id` 로 `applications/<app_id>.desktop` 을 찾아 그 파일의
/// `Icon=` 으로 작업표시줄·오버뷰 아이콘을 정한다. 한 글자만 어긋나도 매칭이 실패해
/// 조용히 기본 아이콘이 뜬다(설치 파일: `unim-settings/data/…SettingsSlint.desktop`,
/// Makefile `install-settings`, `debian/unim-settings.install`).
#[cfg(target_os = "linux")]
const APP_ID: &str = "io.github.from104.unim.SettingsSlint";

/// winit 백엔드를 직접 만들어 창의 `app_id` 를 지정한다.
///
/// GTK 앱(`unim-indicator`·`unim-keymap-studio`)은 `application_id()` 한 줄로 끝나지만
/// Slint 에는 대응 API 가 없어, winit 의 `WindowAttributes` 훅으로 직접 넣어야 한다.
/// Wayland·X11 확장의 `with_name()` 은 둘 다 같은 필드(`platform_specific.name`)를
/// 쓰므로 한 번만 호출하면 두 세션 모두 커버된다.
///
/// 실패해도 진행한다 — 아이콘이 기본값으로 뜰 뿐 설정 창 자체는 멀쩡히 동작하므로,
/// 여기서 종료하면 "아이콘 때문에 설정을 못 여는" 더 나쁜 상태가 된다.
#[cfg(target_os = "linux")]
fn install_backend_with_app_id() {
    use i_slint_backend_winit::winit::platform::wayland::WindowAttributesExtWayland;

    // 렌더러 이름은 **feature 이름이 아니라 백엔드가 매칭하는 짧은 이름**이다
    // ("renderer-skia" 는 인식되지 않아 경고를 내고 폴백한다 — lib.rs 의 `Some("skia")` 갈래).
    let backend = match i_slint_backend_winit::Backend::builder()
        .with_renderer_name("skia")
        .with_window_attributes_hook(|attrs| attrs.with_name(APP_ID, ""))
        .build()
    {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[unim-settings] winit 백엔드 생성 실패 — 기본 백엔드로 진행한다: {e}");
            return;
        }
    };
    if let Err(e) = slint::platform::set_platform(Box::new(backend)) {
        eprintln!("[unim-settings] 백엔드 등록 실패 — 기본 백엔드로 진행한다: {e}");
    }
}

/// 백엔드 선택(양 플랫폼 winit-skia 고정). 창을 만들기 전에 한 번 부른다. 설정 창과
/// 상용구 등록 창(`--snippet-add`)이 같은 설정을 쓴다.
pub(crate) fn init_slint_backend() {
    // 백엔드는 양 플랫폼 공통 winit-skia 고정이다. Qt 백엔드는 Cargo.toml 에서
    // 컴파일 자체를 제외했다 — Slint 의 Qt 의존은 하드 링크라 포함하는 순간 GTK
    // 데스크톱 사용자에게 libQt6 런타임을 강제하게 돼 UNIM 컨셉과 상충한다.
    // Skia 렌더러 명시 이유: 기본 FemtoVG 는 힌팅이 없어 작은 한글(14px) 획 굵기가
    // 불균일하고, Skia 는 네이티브(FreeType/DirectWrite) 글리프 힌팅을 탄다.
    // 설정앱 내 한글 입력은 X11=XIM / Wayland=text-input-v3 경로를 탄다.
    // SLINT_BACKEND 형식은 "<backend>-<renderer>". 사용자/개발자가 이미
    // 지정했다면(예: 디버깅용 winit-software) 존중한다.
    // SAFETY: SettingsWindow::new() 이전, 단일 스레드 진입부에서만 호출한다.
    if std::env::var("SLINT_BACKEND").is_err() {
        std::env::set_var("SLINT_BACKEND", "winit-skia");

        // Linux 한정: 같은 조건에서 백엔드를 직접 만들어 창의 app_id 를 박는다.
        // 환경변수 경로와 결과(winit + skia)는 동일하고, app_id 지정만 추가된다.
        // 사용자가 SLINT_BACKEND 를 직접 지정한 경우에는 그 선택을 존중해 건드리지
        // 않는다(디버깅용 winit-software 등이 이 블록에 막히면 안 된다).
        #[cfg(target_os = "linux")]
        install_backend_with_app_id();
    }
}

/// 한글 조합 관련 콤보(확정 단위·홀로 쌍자음·한자 출력 형식)의 항목과 현재값을 채운다.
fn init_compose_options(ui: &SettingsWindow, e: &EngineConfig) {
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
}

/// 모드·전환키·접근성·음성·알림 카드에 현재 설정값을 채운다.
fn init_engine_values(ui: &SettingsWindow, e: &EngineConfig) {
    let tr = ui.global::<Tr>();
    // 시작 입력 모드: 0=영문, 1=한글 (DLL 다이얼로그와 동일 순서).
    ui.set_category_options(string_model(vec![
        tr.get_cat_english(),
        tr.get_cat_korean(),
    ]));
    ui.set_category_index(match e.default_category {
        InputCategory::English => 0,
        InputCategory::Korean => 1,
    });

    // 모드 공유: 0=전역, 1=앱별.
    ui.set_mode_sharing_options(string_model(vec![
        tr.get_share_global(),
        tr.get_share_perapp(),
    ]));
    ui.set_mode_sharing_index(match e.mode_sharing {
        ModeSharingMode::Global => 0,
        ModeSharingMode::PerApp => 1,
    });

    ui.set_toggle_keys(e.toggle_keys.join(", ").into());
    ui.set_hanja_keys(e.hanja_keys.join(", ").into());
    // 단어 모드 앱 화이트리스트 (Smart 게이트 정확일치 대상, Windows 전용).
    ui.set_word_mode_apps(e.korean.word_mode_apps.join(", ").into());
    ui.set_auto_english_enabled(e.auto_english.enabled);
    ui.set_auto_english_keys(e.auto_english.trigger_keys.join(", ").into());
    // I7: 한/영 전환 비프 통지 (접근성).
    ui.set_toggle_announce_beep(e.toggle_announce_beep);
    // 조합키 자동반복 억제 (접근성, 지체장애) — Windows·Linux 양 플랫폼 노출.
    ui.set_ignore_key_repeat(e.ignore_key_repeat);
    // 음성 입력 카드(voice-supported) — Linux·Windows. Windows 는 음성 모듈(unim-voice MSI)이 없으면 조작을 막는다.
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

/// 오타 교정 카드의 화면 값을 설정으로 옮긴다.
fn pull_atf_from_ui(ui: &SettingsWindow, a: &mut AutoTypeFixConfig) {
    a.enabled = ui.get_atf_enabled();
    a.forward = ui.get_atf_forward();
    a.reverse = ui.get_atf_reverse();
    // Slider 는 float 값을 주므로 반올림 후 정수 범위로 clamp 한다.
    a.kor_syllable_threshold = unim_num::f32_to_u8(ui.get_atf_kor_threshold().round())
        .clamp(AUTO_TYPEFIX_KOR_THRESHOLD_MIN, AUTO_TYPEFIX_KOR_THRESHOLD_MAX);
    a.eng_word_min_length = unim_num::f32_to_u8(ui.get_atf_eng_min_length().round())
        .clamp(AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN, AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX);
    a.forward_time_window_ms = unim_num::f32_to_u32(ui.get_atf_forward_window().round())
        .clamp(AUTO_TYPEFIX_TIME_WINDOW_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX);
    a.reverse_time_window_ms = unim_num::f32_to_u32(ui.get_atf_reverse_window().round())
        .clamp(AUTO_TYPEFIX_TIME_WINDOW_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX);
    a.tentative_expiry_hours = unim_num::f32_to_u16(ui.get_atf_tentative_expiry().round())
        .clamp(AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX);
    a.observation_timeout_secs = unim_num::f32_to_u8(ui.get_atf_observation_timeout().round()).clamp(
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX,
    );
    a.suppress.english_word = ui.get_atf_skip_english_word();
    a.suppress.complete_syllable = ui.get_atf_skip_complete_syllable();
    a.suppress.rollback = ui.get_atf_rollback_detection();
    a.user_dict.enabled = ui.get_atf_user_dict_enabled();
    // 토글 단축키 3종 — 빈 목록 허용(옵트인, 비우면 사용 안 함).
    a.toggle_enabled_keys = split_keys(&ui.get_atf_toggle_enabled_keys());
    a.toggle_forward_keys = split_keys(&ui.get_atf_toggle_forward_keys());
    a.toggle_reverse_keys = split_keys(&ui.get_atf_toggle_reverse_keys());
}

/// 컨트롤이 바뀌는 즉시 화면 값을 설정에 옮겨 저장한다.
fn wire_auto_save(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    kor_canon: &Rc<Vec<String>>,
    eng_canon: &Rc<Vec<String>>,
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
        let e = &mut cfg.engine;

        let ki = usize::try_from(ui.get_korean_layout_index()).unwrap_or(0).min(kor_canon.len() - 1);
        // 자판 전환은 switch_layout 경유 — 이전 자판의 active_rule_sets 를
        // layout_rule_sets 캐시에 보존하고 새 자판의 캐시를 복원한다.
        let new_kor = &kor_canon[ki];
        let kor_changed = e.korean.effective_layout_name()
            != unim::config::normalize_korean_layout_name(new_kor);
        let new_profile = if kor_changed { load_profile(new_kor) } else { None };
        if kor_changed {
            let valid: Option<Vec<String>> = new_profile
                .as_ref()
                .map(|p| p.rule_sets.keys().cloned().collect());
            e.korean.switch_layout(new_kor, valid.as_deref());
        }
        let ei = usize::try_from(ui.get_english_layout_index()).unwrap_or(0).min(eng_canon.len() - 1);
        e.english.layout.clone_from(&eng_canon[ei]);

        // 한글 확정 단위 (음절/단어/스마트) — 콤보 인덱스 = CommitUnit::all() 순서.
        let cu_all = CommitUnit::all();
        let cu_idx = usize::try_from(ui.get_commit_unit_index()).unwrap_or(0).min(cu_all.len() - 1);
        e.korean.commit_unit = cu_all[cu_idx];

        // 홀로 쌍자음 풀어쓰기 — 콤보 인덱스 = UnpackLoneDouble::all() 순서.
        let ul_all = UnpackLoneDouble::all();
        let ul_idx = usize::try_from(ui.get_unpack_lone_index()).unwrap_or(0).min(ul_all.len() - 1);
        e.korean.unpack_lone_double = ul_all[ul_idx];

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
        persist_and_report(&ui, &cfg, "auto_save", tr.get_applied());
    });
}

/// 자판 옵션(규칙 세트) 스위치를 잇는다.
fn wire_rule_sets(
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
        persist_and_report(&ui, &cfg, "rule_set_toggled", tr.get_applied());
        // 끌어오기 대상은 활성 규칙 세트에 달려 있다.
        ui.set_vowel_pull_supported(unim::input_engine::vowel_pull_active_for(&cfg));
        ui.set_unpack_lone_supported(unim::input_engine::unpack_lone_double_available_for(&cfg));
        item.active = on;
        rule_model.set_row_data(usize::try_from(idx).unwrap_or(usize::MAX), item);
    });
}

/// 앱별 강제 모드 규칙의 추가·삭제·편집을 잇는다.
fn wire_app_rules(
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
            cfg.engine.app_rules.push(AppRule {
                app_pattern: String::new(),
                default_category: InputCategory::English,
            });
            // 모델을 config 기준으로 재구성(config 가 항상 진실원). 편집 중 패턴은
            // config 에 이미 반영돼 있으므로 재구성해도 표시가 어긋나지 않는다.
            app_rule_model.set_vec(
                cfg.engine.app_rules.iter().map(app_rule_to_item).collect::<Vec<_>>(),
            );
            persist_and_report(&ui, &cfg, "app_rule_add", tr.get_applied());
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
            cfg.engine.app_rules.remove(i);
            // config 기준 재구성 — 삭제로 인덱스가 밀려도 각 행이 올바른 패턴/모드를
            // 표시한다. 스크롤 위치는 ScrollView 가 보존(content-y 미변경).
            app_rule_model.set_vec(
                cfg.engine.app_rules.iter().map(app_rule_to_item).collect::<Vec<_>>(),
            );
            persist_and_report(&ui, &cfg, "app_rule_remove", tr.get_applied());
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
            persist_and_report(&ui, &cfg, "app_rule_pattern", tr.get_applied());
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
            cfg.engine.app_rules[i].default_category = if cat_idx == 1 {
                InputCategory::Korean
            } else {
                InputCategory::English
            };
            // 해당 행만 config 기준으로 갱신(패턴도 config 값 — 편집 중 패턴 되돌림 방지).
            app_rule_model.set_row_data(i, app_rule_to_item(&cfg.engine.app_rules[i]));
            persist_and_report(&ui, &cfg, "app_rule_category", tr.get_applied());
        });
    }
}

/// 오타 교정 강도 프리셋과 기본값 복원을 잇는다.
fn wire_atf(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 오타 교정 강도 프리셋 (보수적/표준/적극적) 일괄 적용 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_atf_apply_preset(move |preset| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            apply_atf_preset(&mut cfg.engine.auto_typefix, preset);
            push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
            let name = match preset {
                0 => tr.get_strength_conservative(),
                2 => tr.get_strength_aggressive(),
                _ => tr.get_strength_standard(),
            };
            persist_and_report(&ui, &cfg, "atf_preset", tr.invoke_strength_applied(name));
        });
    }

    // ── 오타 교정 기본값으로 복원 (+ 5초 되돌리기 토스트, WCAG 3.3.4) ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_atf_restore_defaults(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            // 복원 직전 값을 스냅샷 → 되돌리기로 원상 복구 가능.
            *delete_snapshot.borrow_mut() =
                Some(DeleteSnapshot::AtfDefaults(cfg.engine.auto_typefix.clone()));
            cfg.engine.auto_typefix = AutoTypeFixConfig::default();
            push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
            // 저장되지 않았으면(반려·실패) 복원 성공 토스트를 띄우지 않는다 — 상태줄의 오류를 가리지 않게.
            if persist_and_report(&ui, &cfg, "atf_restore_defaults", tr.get_atf_restored()) {
                show_undo_toast(&ui, tr.get_atf_restored());
            }
        });
    }
}

/// 모아치기·양방향 결합·끌어오기 스위치를 잇는다.
fn wire_korean_options(ui: &SettingsWindow, config: &Rc<RefCell<Config>>) {
    // ── 모아치기 사용 스위치 → chord_window_ms Some(60)/None 전환 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_moachigi_toggled(move |on| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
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
            persist_and_report(&ui, &cfg, "moachigi_toggled", msg);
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
                let w = unim_num::f32_to_u16(v.max(0.0).round()).clamp(10, 200);
                cfg.engine.korean.chord_window_ms = Some(w);
                ui.set_moachigi_window(f32::from(w));
                persist_and_report(
                    &ui,
                    &cfg,
                    "moachigi_window",
                    tr.invoke_moachigi_window_set(i32::from(w)),
                );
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
            // OPT-IN 명시 활성화. None 복귀는 CLI 전용 의미론 유지(GTK settings_dialog.rs:399 와 동일).
            cfg.engine.korean.bidirectional_combine = Some(v);
            persist_and_report(&ui, &cfg, "korean_bidirectional_combine", tr.get_applied());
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
            cfg.engine.korean.vowel_pull.stretch_cancel = v;
            persist_and_report(
                &ui,
                &cfg,
                "korean_vowel_pull_stretch_cancel",
                tr.get_applied(),
            );
        });
    }
}

/// 접근성 프리셋 단추를 잇는다.
fn wire_accessibility_preset(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    kor_canon: &Rc<Vec<String>>,
    rule_model: &Rc<VecModel<RuleSetItem>>,
) {
    // ── 접근성 프리셋(0='한 손 사용', 1='넉넉한 타이밍') 일괄 적용 ──
    let ui_weak = ui.as_weak();
    let config = config.clone();
    let kor_canon = kor_canon.clone();
    let rule_model = rule_model.clone();
    ui.on_apply_accessibility_preset(move |preset| {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        let mut cfg = config.borrow_mut();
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
        persist_and_report(&ui, &cfg, "accessibility_preset", status);
    });
}

/// 억제 단어 목록의 삭제·확정·모두 삭제를 잇는다.
fn wire_blacklist(
    ui: &SettingsWindow,
    blacklist: &Rc<RefCell<Blacklist>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 억제 단어 삭제 (개별) — 삭제 직전 스냅샷 후 되돌리기 토스트 노출 ──
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_blacklist_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut bl = blacklist.borrow_mut();
            // 순번이 아니라 행에 보인 항목 자체를 파일에서 다시 찾아 지운다(CLI·데몬이 바꿨을 수 있음).
            let Some(shown) = (idx >= 0).then(|| bl.entries.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned()).flatten()
            else {
                return;
            };
            let mut fresh = Blacklist::load_from_default_path();
            let Some(i) = bl_find(&fresh, &shown) else {
                *bl = fresh;
                refresh_blacklist(&ui, &bl);
                ui.set_status_text(tr.get_atf_gone());
                return;
            };
            // I6: 삭제 직전 전체 목록을 스냅샷(복원 시 그대로 되돌림).
            let snap = fresh.clone();
            fresh.remove(i);
            if bl_commit(&ui, &mut bl, fresh) {
                *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::Blacklist(snap));
                ui.set_status_text(tr.get_bl_removed());
                show_undo_toast(&ui, tr.get_bl_removed());
            }
        });
    }
    // ── 억제 단어 영구 활성 (선택) — Tentative→확정 / Inactive→재활성(확정) ──
    // 리눅스 GUI 의 Tentative "확정"·Inactive "재활성화(확정)" 버튼을 단일 버튼으로 통합.
    // StandardListView 는 행내 버튼 불가라 선택 인덱스 기반. 인덱스는 entries 순서와 1:1.
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        ui.on_blacklist_confirm(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut bl = blacklist.borrow_mut();
            let Some(shown) = (idx >= 0).then(|| bl.entries.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned()).flatten()
            else {
                return;
            };
            let mut fresh = Blacklist::load_from_default_path();
            let Some(i) = bl_find(&fresh, &shown) else {
                *bl = fresh;
                refresh_blacklist(&ui, &bl);
                ui.set_status_text(tr.get_atf_gone());
                return;
            };
            match fresh.entries[i].status {
                // 억제를 영구 확정한다. 이미 Confirmed(영구 활성)면 no-op.
                EntryStatus::Tentative => fresh.promote_to_confirmed(i),
                EntryStatus::Inactive => fresh.reactivate_as_confirmed(i),
                EntryStatus::Confirmed => return,
            }
            if !bl_commit(&ui, &mut bl, fresh) {
                return;
            }
            // 확정(영구 활성)은 되돌리기(undo) 대상이 아니므로 status_text 만 갱신한다.
            // undo 토스트(set_toast_visible)를 재사용하면 confirm 이 delete_snapshot 을
            // 만들지 않아, 직전 삭제 스냅샷이 남아있을 때 "되돌리기" 클릭 시 삭제가 부활하고
            // confirm 이 소실된다(D1). undo 토스트는 삭제/모두삭제 전용.
            ui.set_status_text(tr.get_bl_confirmed());
        });
    }
    // ── 억제 단어 모두 삭제 확인창을 열기 직전 — 디스크를 다시 읽어 개수를 최신으로 맞춘다 ──
    // (삭제 자체가 디스크 기준이라 창에 보이는 개수와 지워질 개수가 어긋나지 않게)
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        ui.on_blacklist_clear_prepare(move || {
            let ui = ui_weak.unwrap();
            let mut bl = blacklist.borrow_mut();
            *bl = Blacklist::load_from_default_path();
            refresh_blacklist(&ui, &bl);
        });
    }
    // ── 억제 단어 모두 삭제 (확인 다이얼로그 통과 후 호출) ──
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_blacklist_clear(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut bl = blacklist.borrow_mut();
            let mut fresh = Blacklist::load_from_default_path();
            if fresh.entries.is_empty() {
                *bl = fresh;
                refresh_blacklist(&ui, &bl);
                return;
            }
            // I6: 삭제 직전 전체 목록을 스냅샷.
            let snap = fresh.clone();
            fresh.entries.clear();
            if bl_commit(&ui, &mut bl, fresh) {
                *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::Blacklist(snap));
                ui.set_status_text(tr.get_bl_cleared());
                show_undo_toast(&ui, tr.get_bl_cleared());
            }
        });
    }
}

/// 사용자 사전의 추가·삭제를 잇는다.
fn wire_userdict(
    ui: &SettingsWindow,
    userdict: &Rc<RefCell<UserDictionary>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 사용자 사전 추가 ──
    {
        let ui_weak = ui.as_weak();
        let userdict = userdict.clone();
        ui.on_userdict_add(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let word = ui.get_userdict_new_word().to_string();
            let word = word.trim();
            if word.is_empty() {
                return;
            }
            let note = ui.get_userdict_new_note().to_string();
            let note = note.trim();
            let note = if note.is_empty() {
                None
            } else {
                Some(note.to_string())
            };
            let mut ud = userdict.borrow_mut();
            let mut fresh = UserDictionary::load_from_default_path();
            if fresh.add(word, note) {
                if ud_commit(&ui, &mut ud, fresh) {
                    ui.set_userdict_new_word("".into());
                    ui.set_userdict_new_note("".into());
                    ui.set_status_text(tr.get_ud_added());
                }
            } else {
                *ud = fresh;
                refresh_userdict(&ui, &ud);
                if !ud.is_unreadable() {
                    ui.set_status_text(tr.get_ud_dup());
                }
            }
        });
    }

    // ── 사용자 사전 삭제 (개별) — 삭제 직전 스냅샷 후 되돌리기 토스트 노출 ──
    {
        let ui_weak = ui.as_weak();
        let userdict = userdict.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_userdict_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut ud = userdict.borrow_mut();
            let Some(shown) =
                (idx >= 0).then(|| ud.reverse_words.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned()).flatten()
            else {
                return;
            };
            let mut fresh = UserDictionary::load_from_default_path();
            let Some(i) = ud_find(&fresh, &shown) else {
                *ud = fresh;
                refresh_userdict(&ui, &ud);
                ui.set_status_text(tr.get_atf_gone());
                return;
            };
            // I6: 삭제 직전 전체 목록을 스냅샷.
            let snap = fresh.clone();
            fresh.remove_at(i);
            if ud_commit(&ui, &mut ud, fresh) {
                *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::Userdict(snap));
                ui.set_status_text(tr.get_ud_removed());
                show_undo_toast(&ui, tr.get_ud_removed());
            }
        });
    }
}

/// 한자 사용자 사전의 폼 검증·행 선택·추가를 잇는다.
fn wire_hanja_form(ui: &SettingsWindow, hanja: &HanjaState) {
    // ── 한자 사용자 사전: 폼 입력 → 실시간 검증 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_form_edited(move || {
            hanja_validate(&ui_weak.unwrap(), &hanja);
        });
    }

    // ── 한자 사용자 사전: 행 선택(-1 = 새로 입력) → 폼에 채움 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_select(move |idx| {
            let ui = ui_weak.unwrap();
            if idx < 0 {
                ui.set_hanja_selected(-1);
                hanja_clear_form(&ui, &hanja);
                return;
            }
            // 선택 시점에 디스크를 다시 읽어, 그 시점의 행 내용으로 폼을 채운다.
            hanja_refresh(&ui, &hanja);
            let entry = hanja.borrow().dict.entries.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned();
            match entry {
                Some(e) => {
                    ui.set_hanja_hangul(e.hangul.as_str().into());
                    ui.set_hanja_hanja(e.hanja.as_str().into());
                    ui.set_hanja_meaning(e.meaning.clone().unwrap_or_default().as_str().into());
                    hanja.borrow_mut().editing = Some((usize::try_from(idx).unwrap_or(usize::MAX), e));
                    ui.set_hanja_editing(true);
                    hanja_validate(&ui, &hanja);
                }
                None => hanja_clear_form(&ui, &hanja),
            }
        });
    }

    // ── 한자 사용자 사전: 추가 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_add(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some(mut d) = hanja_load_for_write(&ui, &hanja) else {
                return;
            };
            let (h, j) = (
                ui.get_hanja_hangul().to_string(),
                ui.get_hanja_hanja().to_string(),
            );
            match d.add(&h, &j, hanja_meaning_arg(&ui).as_deref()) {
                Ok(_) => match d.save_default() {
                    Ok(()) => {
                        hanja_refresh(&ui, &hanja);
                        hanja_clear_form(&ui, &hanja);
                        ui.set_hanja_selected(-1);
                        ui.set_status_text(tr.get_hd_added());
                    }
                    Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
                },
                Err(e) => {
                    ui.set_status_text(hanja_err_text(&tr, &e).as_str().into());
                    hanja_refresh(&ui, &hanja);
                }
            }
        });
    }
}

/// 읽을 수 없는 한자 사용자 사전 파일을 보관하고 새로 시작하는 단추를 잇는다.
fn wire_hanja_quarantine(ui: &SettingsWindow, hanja: &HanjaState) {
    // ── 한자 사용자 사전: 읽을 수 없는 파일 보관(이름만 바꿈) 후 새로 시작 ──
    let ui_weak = ui.as_weak();
    let hanja = hanja.clone();
    ui.on_hanja_quarantine(move || {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        let Some(path) = HanjaUserDict::default_path() else {
            return;
        };
        // 보관 직전에 다시 확인: 그 사이 고쳐져 읽을 수 있게 됐다면 건드리지 않는다.
        if HanjaUserDict::load(&path).is_ok() {
            hanja_refresh(&ui, &hanja);
            return;
        }
        match HanjaUserDict::quarantine(&path) {
            Ok(_) => {
                hanja_refresh(&ui, &hanja);
                ui.set_status_text(tr.get_hd_quarantined());
            }
            Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
        }
    });
}

/// 한자 사용자 사전의 고치기·삭제를 잇는다.
fn wire_hanja_edit(
    ui: &SettingsWindow,
    hanja: &HanjaState,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 한자 사용자 사전: 고친 내용 저장(편집 대상 쌍으로 찾아서) ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_save_edit(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some((shown_idx, snap)) = hanja.borrow().editing.clone() else {
                return;
            };
            let Some(mut d) = hanja_load_for_write(&ui, &hanja) else {
                return;
            };
            let Some(idx) = hanja_locate(&d, shown_idx, &snap) else {
                hanja_refresh(&ui, &hanja);
                ui.set_status_text(tr.get_hd_gone());
                return;
            };
            let (h, j) = (
                ui.get_hanja_hangul().to_string(),
                ui.get_hanja_hanja().to_string(),
            );
            match d.update_at(idx, &h, &j, hanja_meaning_arg(&ui).as_deref()) {
                Ok(()) => match d.save_default() {
                    Ok(()) => {
                        // 저장된 값(다듬은 값)으로 편집 대상을 갱신하고 폼도 그 값으로 맞춘다.
                        let e = d.entries[idx].clone();
                        ui.set_hanja_hangul(e.hangul.as_str().into());
                        ui.set_hanja_hanja(e.hanja.as_str().into());
                        ui.set_hanja_meaning(e.meaning.clone().unwrap_or_default().as_str().into());
                        hanja.borrow_mut().editing = Some((idx, e));
                        hanja_refresh(&ui, &hanja);
                        ui.set_hanja_selected(i32::try_from(idx).unwrap_or(i32::MAX));
                        ui.set_status_text(tr.get_hd_saved());
                    }
                    Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
                },
                Err(e) => {
                    ui.set_status_text(hanja_err_text(&tr, &e).as_str().into());
                    hanja_refresh(&ui, &hanja);
                }
            }
        });
    }

    // ── 한자 사용자 사전: 삭제 — 확인 없이, 되돌리기 토스트. 같은 자리 행으로 선택 이동 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_hanja_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            // 화면에 보이던 행(위치 + 전체 스냅샷)을 잡아 두고, 디스크를 다시 읽어
            // 그 행과 완전히 같은 항목만 지운다(같은 쌍의 다른 항목을 건드리지 않는다).
            let shown_idx = usize::try_from(idx).unwrap_or(usize::MAX);
            let shown = hanja.borrow().dict.entries.get(shown_idx).cloned();
            let Some(shown) = shown else {
                return;
            };
            let Some(mut d) = hanja_load_for_write(&ui, &hanja) else {
                return;
            };
            let Some(pos) = hanja_locate(&d, shown_idx, &shown) else {
                hanja_refresh(&ui, &hanja);
                ui.set_status_text(tr.get_hd_gone());
                return;
            };
            let Some(removed) = d.remove_at(pos) else {
                return;
            };
            match d.save_default() {
                Ok(()) => {
                    // 되돌리기 판단용: 삭제 직후 파일 서명(그 뒤 바뀌었는지 본다).
                    *delete_snapshot.borrow_mut() =
                        Some(DeleteSnapshot::HanjaDict(removed, pos, hanja_file_sig()));
                    hanja_refresh(&ui, &hanja);
                    hanja_clear_form(&ui, &hanja);
                    // 목록 위치 유지: 지운 자리의 다음 행(마지막이었으면 앞 행)을 선택해 둔다.
                    let n = i32::try_from(hanja.borrow().dict.entries.len()).unwrap_or(i32::MAX);
                    ui.set_hanja_selected(if n == 0 { -1 } else { (i32::try_from(pos).unwrap_or(i32::MAX)).min(n - 1) });
                    ui.set_status_text(tr.get_hd_removed());
                    show_undo_toast(&ui, tr.get_hd_removed());
                }
                Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
            }
        });
    }

}

/// 깨진 억제 단어·사용자 사전 파일의 보관을 잇는다.
fn wire_atf_quarantine(
    ui: &SettingsWindow,
    blacklist: &Rc<RefCell<Blacklist>>,
    userdict: &Rc<RefCell<UserDictionary>>,
) {
    // ── 억제 단어·자동 교정 사전: 깨진 파일 보관하고 새로 시작 ──
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        ui.on_blacklist_quarantine(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some(path) = Blacklist::default_path() else {
                return;
            };
            // 보관 직전에 다시 확인: 그 사이 고쳐져 읽을 수 있게 됐다면 건드리지 않는다.
            if !Blacklist::load_from_path(&path).is_unreadable() {
                *blacklist.borrow_mut() = Blacklist::load_from_default_path();
                refresh_blacklist(&ui, &blacklist.borrow());
                return;
            }
            match Blacklist::quarantine(&path) {
                Ok(_) => {
                    *blacklist.borrow_mut() = Blacklist::load_from_default_path();
                    refresh_blacklist(&ui, &blacklist.borrow());
                    ui.set_status_text(tr.get_atf_quarantined());
                }
                Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let userdict = userdict.clone();
        ui.on_userdict_quarantine(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some(path) = UserDictionary::default_path() else {
                return;
            };
            if !UserDictionary::load_from_path(&path).is_unreadable() {
                *userdict.borrow_mut() = UserDictionary::load_from_default_path();
                refresh_userdict(&ui, &userdict.borrow());
                return;
            }
            match UserDictionary::quarantine(&path) {
                Ok(_) => {
                    *userdict.borrow_mut() = UserDictionary::load_from_default_path();
                    refresh_userdict(&ui, &userdict.borrow());
                    ui.set_status_text(tr.get_atf_quarantined());
                }
                Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
            }
        });
    }
}

/// 한자 사용자 사전 파일을 2초마다 살펴 바깥 변경을 반영하는 타이머. 창이 사는 동안 쥐고 있어야 한다.
fn start_hanja_poll(ui: &SettingsWindow, hanja: &HanjaState) -> slint::Timer {
    let hanja_timer = slint::Timer::default();
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        hanja_timer.start(slint::TimerMode::Repeated, Duration::from_secs(2), move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            if hanja_file_sig() != hanja.borrow().sig {
                hanja_refresh(&ui, &hanja);
            }
        });
    }
    hanja_timer
}

/// 되돌리기 토스트: 마지막 삭제·복원 한 건을 되돌린다.
fn wire_undo(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    blacklist: &Rc<RefCell<Blacklist>>,
    userdict: &Rc<RefCell<UserDictionary>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
    hanja: &HanjaState,
    snippet_state: &snippet_ui::SnippetState,
) {
    // ── I6: 되돌리기(undo) — 마지막 삭제 스냅샷 복원 ──
    let ui_weak = ui.as_weak();
    let blacklist = blacklist.clone();
    let userdict = userdict.clone();
    let config = config.clone();
    let delete_snapshot = delete_snapshot.clone();
    let hanja = hanja.clone();
    let snippet_state = snippet_state.clone();
    ui.on_undo_restore(move || {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        match delete_snapshot.borrow_mut().take() {
            Some(DeleteSnapshot::AtfDefaults(snap)) => {
                let mut cfg = config.borrow_mut();
                cfg.engine.auto_typefix = snap;
                push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
                persist_and_report(&ui, &cfg, "undo_atf_defaults", tr.get_atf_undone());
            }
            Some(DeleteSnapshot::Blacklist(snap)) => {
                let mut bl = blacklist.borrow_mut();
                if bl_commit(&ui, &mut bl, snap) {
                    ui.set_status_text(tr.get_delete_undone());
                }
            }
            Some(DeleteSnapshot::Userdict(snap)) => {
                let mut ud = userdict.borrow_mut();
                if ud_commit(&ui, &mut ud, snap) {
                    ui.set_status_text(tr.get_delete_undone());
                }
            }
            Some(DeleteSnapshot::HanjaDict(entry, pos, sig)) => {
                // 파일이 삭제 직후 그대로면 원래 위치에, 그 사이 바뀌었으면 맨 뒤에 끼운다.
                // 완전히 같은 항목이 이미 있으면 아무것도 하지 않는다.
                let unchanged = hanja_file_sig() == sig;
                if let Some(mut d) = hanja_load_for_write(&ui, &hanja) {
                    if d.entries.contains(&entry) {
                        hanja_refresh(&ui, &hanja);
                        ui.set_status_text(tr.get_delete_undone());
                    } else {
                        let at = if unchanged {
                            pos.min(d.entries.len())
                        } else {
                            d.entries.len()
                        };
                        d.entries.insert(at, entry);
                        match d.save_default() {
                            Ok(()) => {
                                hanja_refresh(&ui, &hanja);
                                ui.set_hanja_selected(i32::try_from(at).unwrap_or(i32::MAX));
                                ui.set_status_text(tr.get_delete_undone());
                            }
                            Err(e) => ui.set_status_text(
                                tr.invoke_save_failed(e.to_string().as_str().into()),
                            ),
                        }
                    }
                }
            }
            Some(DeleteSnapshot::Snippet(undo)) => {
                snippet_ui::undo_delete(&ui, &snippet_state, undo);
            }
            None => {}
        }
        ui.set_toast_visible(false);
    });
}

/// 음성 입력 카드의 장치 조사와 엔진·모델 옵션 콜백을 잇는다.
fn wire_voice(ui: &SettingsWindow) {
    // 이 컴퓨터의 GPU 조사(Linux 음성 입력 카드) — 백그라운드로 돌려 UI 를 막지 않고, 결과가 오면
    // 연산 장치 콤보에 GPU 이름을 붙이거나(없음이 확인되면) 잠근다. 저장된 값은 건드리지 않는다.
    #[cfg(any(target_os = "linux", windows))]
    {
        let ui_weak = ui.as_weak();
        unim_gui_common::voice_devices::probe_async(move |probe| {
            if let Ok(mut g) = GPU_PROBE.lock() {
                *g = Some(probe);
            }
            let _ = ui_weak.upgrade_in_event_loop(|ui| {
                let current = voice_backend_from_index(ui.get_voice_backend_index());
                push_voice_backend_to_ui(&ui, current);
            });
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_engine_changed(move || {
            if let Some(ui) = weak.upgrade() {
                on_voice_engine_changed(&ui);
                push_voice_opts_models(&ui, &voice_model_from_ui(&ui));
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_opt_model_changed(move || {
            if let Some(ui) = weak.upgrade() {
                voice_opts_store(&ui);
                voice_opts_show(&ui);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_voice_opt_follow_model(move || {
            if let Some(ui) = weak.upgrade() {
                push_voice_opts_models(&ui, &voice_model_from_ui(&ui));
            }
        });
    }
}

/// 마이크 목록을 백그라운드로 조사해 콤보를 채운다.
#[cfg(any(target_os = "linux", windows))]
fn probe_microphones(ui: &SettingsWindow) {
    // 마이크 목록 조사(Linux pactl 2초 제한 / Windows unim-voice --list-mics) — 백그라운드로 돌려 UI 를 막지 않는다. 결과가 오면 콤보를 다시 채운다.
    #[cfg(windows)]
    {
        // Windows: `unim-voice --list-mics`(id<TAB>이름<TAB>기본) — 저장값은 장치 ID, 시스템 기본 = 빈 값.
        let ui_weak = ui.as_weak();
        unim_gui_common::voice_devices::list_mics_async(move |mics| {
            if mics.is_empty() {
                return; // 목록을 못 얻음 — 저장된 값만 둔다
            }
            let devices: Vec<voice_probe::AudioSource> = mics
                .into_iter()
                .map(|m| voice_probe::AudioSource {
                    name: m.id,
                    description: m.name,
                })
                .collect();
            if let Ok(mut g) = MIC_DEVICES.lock() {
                *g = devices;
            }
            let _ = ui_weak.upgrade_in_event_loop(|ui| {
                let current = voice_microphone_from_index(ui.get_voice_microphone_index(), "");
                push_voice_microphone_to_ui(&ui, &current);
            });
        });
    }
    #[cfg(target_os = "linux")]
    {
        let ui_weak = ui.as_weak();
        unim_gui_common::audio_devices::run_async(
            unim_gui_common::audio_devices::list_sources,
            move |devices| {
                if devices.is_empty() {
                    return; // 목록을 못 얻음 — 저장된 값만 둔다
                }
                if let Ok(mut g) = MIC_DEVICES.lock() {
                    *g = devices;
                }
                let _ = ui_weak.upgrade_in_event_loop(|ui| {
                    // 현재 콤보 선택(사용자가 조사 중에 바꿨을 수도 있다)을 이름으로 바꿔 유지한다.
                    let current =
                        voice_microphone_from_index(ui.get_voice_microphone_index(), "");
                    push_voice_microphone_to_ui(&ui, &current);
                });
            },
        );
    }
}

/// 설정 창을 만들고 글꼴·번역·검색처럼 설정값과 무관한 준비를 마친다.
fn create_window() -> Result<SettingsWindow, Box<dyn std::error::Error>> {
    // GAP-first-05: 창 생성 실패(예: 렌더러/디스플레이 초기화 불가)를 그냥 `?` 로
    // 전파하면 autostart(`--first-run-if-needed`) 경로에서 "매 로그인마다 조용히 재시도
    // 실패" 가 되어 사용자가 원인을 알 방법이 없다. 실패 시 로그 위치를 남기고(가능하면
    // 데스크톱 알림) 계속 실패를 전파한다 — 성공 처리로 seen 을 찍지는 않는다(원인이
    // 고쳐질 수도 있으므로 재시도 자체는 막지 않음).
    let ui = match SettingsWindow::new() {
        Ok(ui) => ui,
        Err(e) => {
            platform::log_wizard_render_failure(&e.to_string());
            return Err(e.into());
        }
    };

    // Linux: 기본 폰트 property(맑은 고딕 = Windows 기본값)를 시스템에 실제 설치된
    // 한글 폰트로 교체한다. skia fontmgr 의 부재 패밀리 폴백이 fontconfig 치환과 다를 수
    // 있어 명시 지정이 안전한데, 특정 패밀리 하드코딩("Noto Sans CJK KR")은 미설치
    // 배포판에서 tofu(□) 위험이 있다. fontconfig(fc-match :lang=ko)로 실 설치 패밀리를
    // 질의하고, 실패 시에만 Noto 로 폴백한다. Windows 는 이 호출이 컴파일되지 않아 불변.
    #[cfg(target_os = "linux")]
    ui.set_ui_font_family(
        linux_korean_font_family()
            .unwrap_or_else(|| "Noto Sans CJK KR".to_string())
            .into(),
    );

    // OS UI 언어 추종: 한국어면 원문(index 0), 그 외에는 영어 번들 번역 선택.
    // select_bundled_translation 은 첫 컴포넌트 생성 이후에 호출해야 한다.
    // 빈 문자열("")은 index 0(=소스 한국어)로 특수 처리된다.
    let _ = slint::select_bundled_translation(if platform::ui_language_is_korean() { "" } else { "en" });

    // UX-SHARED-V02: 조합 트리거(`key:Ctrl+B` 등)는 Windows TSF 가 다중 키 조합을
    // 인식하지 못해 미지원(단일 키만 유효)이다. 안 되는 예시를 광고하지 않도록 Windows
    // 만 false — Linux 는 기본값(true)을 그대로 둔다(회귀 0).
    ui.global::<Tr>().set_combo_trigger_supported(!cfg!(target_os = "windows"));

    // 설정 항목 검색: Slint 문자열엔 substring 매칭 내장이 없어(1.12: to-lowercase 만)
    // 매칭을 Rust 순수 콜백으로 위임한다. 각 설정 행이 제목·설명을 넘겨 호출한다.
    ui.global::<Search>().on_matches(|query, title, description| {
        let q = query.as_str().trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        title.as_str().to_lowercase().contains(&q)
            || description.as_str().to_lowercase().contains(&q)
    });

    Ok(ui)
}

/// 키맵별 규칙 세트(자판 옵션) 모델을 만들어 창에 건다. 자판이 바뀌면 다시 채운다.
fn init_rule_model(ui: &SettingsWindow, cfg: &Config) -> Rc<VecModel<RuleSetItem>> {
    let rule_model: Rc<VecModel<RuleSetItem>> = Rc::new(VecModel::default());
    ui.set_rule_set_items(ModelRc::from(rule_model.clone()));
    if let Some(profile) = load_profile(&cfg.engine.korean.effective_layout_name()) {
        rule_model.set_vec(rule_set_items_for(cfg, &profile));
    }
    rule_model
}

/// 앱별 강제 모드 규칙 모델을 만들어 창에 건다(`config.engine.app_rules` 와 양방향).
fn init_app_rule_model(ui: &SettingsWindow, cfg: &Config) -> Rc<VecModel<AppRuleItem>> {
    let app_rule_model: Rc<VecModel<AppRuleItem>> = Rc::new(VecModel::default());
    ui.set_app_rule_items(ModelRc::from(app_rule_model.clone()));
    app_rule_model.set_vec(
        cfg.engine
            .app_rules
            .iter()
            .map(app_rule_to_item)
            .collect::<Vec<_>>(),
    );
    app_rule_model
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 상용구 등록 창: 설정 창의 단일 인스턴스 잠금·마법사 경로를 타지 않는다.
    if std::env::args().skip(1).any(|a| a == "--snippet-add") {
        return snippet_ui::run_add_window();
    }
    // autostart(--first-run-if-needed): 마법사 완료 기록(seen)이 있으면 창·싱글턴 락·
    // 알림 전부 없이 즉시 종료한다. acquire_singleton_or_foreground() 이전에 검사해
    // flock·notify 비용까지 없앤다 (매 로그인 마법사 재출현 방지). 비용 = 파일 read 1회.
    if wizard::autostart_should_exit_quietly() {
        return Ok(());
    }

    // 단일 인스턴스 가드: 이미 설정 창이 떠 있으면 그 창을 전면화하고 즉시 종료한다.
    // (중복 창이 뜨면 각자 저장해 마지막 창이 이전 변경을 덮어쓰는 문제를 차단.)
    if !platform::acquire_singleton_or_foreground() {
        return Ok(());
    }

    // Linux 주의: AccessKit(AT-SPI)의 zbus 5 는 반드시 async-io 모드여야 한다.
    // 어느 워크스페이스 멤버라도 zbus 5 의 tokio feature 를 켜면(feature 통일)
    // AccessKit 이 자기 내부 스레드에서 앰비언트 tokio 런타임을 요구해 창 생성 시
    // "there is no reactor running" 패닉이 난다 — 이 프로세스에서 런타임을 만들어
    // enter 해도 남의 스레드라 소용없다. 실제 가드는 unim-gui-common 의 ksni
    // default-features = false (async-io 백엔드) 선언이다.

    init_slint_backend();

    let ui = create_window()?;

    let config = Rc::new(RefCell::new(Config::load_from_default_path()));
    // M-07(GAP-config-02): 세션 시작 시점 스냅샷을 고정 — persist_config 의
    // merge_ui_owned 가 "이 세션에서 사용자가 실제로 건드린 UI-소유 필드" 만 확정
    // 저장하고, 안 건드린 필드는 외부(CLI/DBus) 변경을 되돌리지 않게 한다.
    set_config_baseline(&config.borrow());
    let blacklist = Rc::new(RefCell::new(Blacklist::load_from_default_path()));
    let userdict = Rc::new(RefCell::new(UserDictionary::load_from_default_path()));
    // I6: 되돌리기용 스냅샷 1개(마지막 삭제만 복원 가능).
    let delete_snapshot: Rc<RefCell<Option<DeleteSnapshot>>> = Rc::new(RefCell::new(None));

    // 자판 목록 구성 (정규 이름은 저장 시 인덱스→이름 변환에 사용).
    let (kor_canon, kor_disp, kor_idx);
    let (eng_canon, eng_disp, eng_idx);
    {
        let cfg = config.borrow();
        // 한글 자판 목록 — 정적 4종 대신 ProfileRegistry 열거(내장 5종+사용자 프로필,
        // 안마태 등 모아치기 자판 포함). GTK 설정앱과 동일 소스. 현재값은 정규화된
        // effective_layout_name 으로 매칭한다(별칭 처리 포함).
        let kor_pairs = collect_korean_profile_choices();
        (kor_canon, kor_disp, kor_idx) =
            build_layout_lists_from_pairs(&cfg.engine.korean.effective_layout_name(), &kor_pairs);
        (eng_canon, eng_disp, eng_idx) = build_layout_lists(
            &cfg.engine.english.layout,
            ENGLISH_LAYOUT_BUILTINS,
            english_layout_display_name,
        );
    }
    let kor_canon = Rc::new(kor_canon);
    let eng_canon = Rc::new(eng_canon);

    let rule_model = init_rule_model(&ui, &config.borrow());
    let app_rule_model = init_app_rule_model(&ui, &config.borrow());

    // ── 초기값 주입 ──
    {
        let cfg = config.borrow();
        let e = &cfg.engine;

        ui.set_korean_layouts(string_model(kor_disp));
        ui.set_korean_layout_index(kor_idx);
        ui.set_english_layouts(string_model(eng_disp));
        ui.set_english_layout_index(eng_idx);

        init_compose_options(&ui, e);

        init_engine_values(&ui, e);

        // 접근성 추천 배지 + 모아치기 카드 초기 상태.
        ui.set_korean_noshift_selected(is_noshift_layout(&cfg));
        push_moachigi_to_ui(
            &ui,
            &cfg,
            load_profile(&cfg.engine.korean.effective_layout_name()).as_ref(),
        );
        push_preset_state(&ui, &cfg);
    }
    ui.set_toast_duration_ms(UNDO_WINDOW_MS);
    refresh_blacklist(&ui, &blacklist.borrow());
    refresh_userdict(&ui, &userdict.borrow());

    // ── 한자 사용자 사전: 상태·모델 준비 + 최초 읽기 ──
    let hanja_model: Rc<VecModel<StandardListViewItem>> = Rc::new(VecModel::default());
    ui.set_hanja_model(ModelRc::from(hanja_model.clone()));
    let hanja: HanjaState = Rc::new(RefCell::new(HanjaPage {
        dict: HanjaUserDict::default(),
        editing: None,
        sig: None,
        model: hanja_model,
    }));
    hanja_refresh(&ui, &hanja);

    // ── 상용구: 설정·목록·가져오기·내보내기 배선(+ 2초 mtime 폴링 타이머) ──
    let (snippet_state, snippet_timer) = snippet_ui::wire(&ui, &config, &delete_snapshot);

    wire_auto_save(&ui, &config, &kor_canon, &eng_canon, &rule_model);
    wire_rule_sets(&ui, &config, &rule_model);
    wire_app_rules(&ui, &config, &app_rule_model);
    wire_atf(&ui, &config, &delete_snapshot);
    wire_korean_options(&ui, &config);
    wire_accessibility_preset(&ui, &config, &kor_canon, &rule_model);

    // ── 닫기 ──
    {
        let ui_weak = ui.as_weak();
        ui.on_close_clicked(move || {
            let _ = ui_weak.unwrap().window().hide();
        });
    }

    // ── 도움말 — 동봉된 오프라인 매뉴얼을 기본 브라우저로 연다 ──
    // 경로 해석(플랫폼별 설치 위치)·언어 선택(UI 언어 추종)·실패 안내는 백엔드 몫이라
    // 여기는 위임만 한다. UI 는 플랫폼을 모른다.
    ui.on_open_help(platform::open_help);

    wire_blacklist(&ui, &blacklist, &delete_snapshot);
    wire_userdict(&ui, &userdict, &delete_snapshot);
    wire_hanja_form(&ui, &hanja);
    wire_hanja_edit(&ui, &hanja, &delete_snapshot);
    wire_hanja_quarantine(&ui, &hanja);
    wire_atf_quarantine(&ui, &blacklist, &userdict);

    // ── 한자 사용자 사전: 2초 mtime 폴링 — CLI·GTK 앱이 바꾼 내용을 반영 ──
    let hanja_timer = start_hanja_poll(&ui, &hanja);

    wire_undo(&ui, &config, &blacklist, &userdict, &delete_snapshot, &hanja, &snippet_state);

    // ── 설치 마법사(--first-run / --whats-new) 배선 ──
    // 인자가 없으면 통째로 건너뛰고 기존 일반 설정 모드로 동작(무회귀).
    wizard::wire(&ui, &config);

    wire_voice(&ui);
    // 음성 모델 파일 받기·지우기 구역(동의 후에만 받는다) — 행·배너·콜백 배선.
    #[cfg(any(target_os = "linux", windows))]
    voice_models_ui::wire(&ui);
    #[cfg(any(target_os = "linux", windows))]
    probe_microphones(&ui);
    ui.run()?;
    drop(hanja_timer);
    drop(snippet_timer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// 되돌리기 가능 시간 상수가 Slint 기본값과 안내 문구의 '5초'와 어긋나지 않는다.
    #[test]
    fn undo_window_matches_slint_and_texts() {
        let src = include_str!("../ui/settings.slint");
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

    /// S3-1/S3-3: 한글 자판 목록에 안마태(모아치기) 자판이 포함되고 친화명이 비어있지 않다.
    #[test]
    fn korean_choices_include_anmatae_with_display() {
        let choices = collect_korean_profile_choices();
        let anmatae = choices
            .iter()
            .find(|(n, _)| n.as_str() == "ko_3bul_anmatae")
            .expect("ko_3bul_anmatae 가 한글 자판 목록에 있어야 함");
        assert!(
            !anmatae.1.trim().is_empty(),
            "안마태 자판 친화명이 비어있지 않아야 함"
        );
        // 영문 프로필은 한글 목록에 섞이지 않는다.
        assert!(
            choices.iter().all(|(n, _)| !n.starts_with("en_")),
            "한글 목록에 영문 프로필이 섞이면 안 됨"
        );
    }

    /// 최우선 가드: 신규 설치(출하 기본값)는 어떤 키 경고도 내지 않아야 한다.
    #[test]
    fn collect_invalid_keys_empty_for_defaults() {
        let inv = collect_invalid_keys(&Config::default());
        assert_eq!(inv, InvalidKeys::default(), "기본 설정에 경고가 있으면 안 됨");
        assert!(inv.is_empty());
        assert_eq!(inv.group_count(), 0);
    }

    /// D3/R7 회귀 가드: 전환키는 수정자 키 자체가 유효하다. 여기에 ATF 파서를
    /// 쓰면 출하 기본값 `RightAlt` 가 무효로 오탐된다.
    #[test]
    fn collect_invalid_keys_accepts_modifier_toggle_key() {
        let mut cfg = Config::default();
        cfg.engine.toggle_keys = vec!["Korean".to_string(), "RightAlt".to_string()];
        cfg.engine.hanja_keys = vec!["Hanja".to_string(), "F9".to_string()];
        let inv = collect_invalid_keys(&cfg);
        assert!(inv.toggle.is_empty(), "RightAlt 는 유효한 전환키");
        assert!(inv.hanja.is_empty(), "F9 는 유효한 한자키");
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

    /// ATF 는 전환키와 달리 수정자 조합을 지원한다(`+`·`-` 구분자 모두).
    #[test]
    fn collect_invalid_keys_atf_accepts_combo() {
        let mut cfg = Config::default();
        let a = &mut cfg.engine.auto_typefix;
        a.toggle_enabled_keys = vec!["Shift+F8".to_string()];
        a.toggle_forward_keys = vec!["Ctrl-Left".to_string()];
        a.toggle_reverse_keys = vec!["F10".to_string()];
        assert_eq!(collect_invalid_keys(&cfg).atf, [] as [String; 0]);
    }

    /// I7: ATF 3필드는 빈 목록이 정상(옵트인) — 경고 대상이 아니다.
    #[test]
    fn collect_invalid_keys_atf_allows_empty_lists() {
        let mut cfg = Config::default();
        let a = &mut cfg.engine.auto_typefix;
        a.toggle_enabled_keys.clear();
        a.toggle_forward_keys.clear();
        a.toggle_reverse_keys.clear();
        assert!(collect_invalid_keys(&cfg).is_empty());
    }

    /// 4군이 각각 자기 파서로 판정되고, 무효값이 자기 그룹에만 담긴다.
    #[test]
    fn collect_invalid_keys_flags_each_group() {
        let mut cfg = Config::default();
        cfg.engine.toggle_keys = vec!["Korean".to_string(), "Shift+Space".to_string()];
        cfg.engine.hanja_keys = vec!["Hanja".to_string(), "Control+Enter".to_string()];
        cfg.engine.auto_english.trigger_keys =
            vec!["key:Escape".to_string(), "key:Ctrl+".to_string()];
        cfg.engine.auto_typefix.toggle_enabled_keys =
            vec!["F10".to_string(), "ScrollLock".to_string()];
        cfg.engine.auto_typefix.toggle_forward_keys.clear();
        cfg.engine.auto_typefix.toggle_reverse_keys.clear();

        let inv = collect_invalid_keys(&cfg);
        assert_eq!(inv.toggle, vec!["Shift+Space".to_string()]);
        assert_eq!(inv.hanja, vec!["Control+Enter".to_string()]);
        assert_eq!(inv.auto_english, vec!["key:Ctrl+".to_string()]);
        // ScrollLock 은 KeyCode 에 없는 이름이다(옛 placeholder 가 권장하던 값).
        assert_eq!(inv.atf, vec!["ScrollLock".to_string()]);
        assert_eq!(inv.group_count(), 4);
    }

    /// ATF 3필드는 하나의 그룹으로 합산되며 순서는 전체→정방향→역방향.
    #[test]
    fn collect_invalid_keys_atf_merges_three_fields() {
        let mut cfg = Config::default();
        let a = &mut cfg.engine.auto_typefix;
        a.toggle_enabled_keys = vec!["Bogus1".to_string()];
        a.toggle_forward_keys = vec!["Bogus2".to_string()];
        a.toggle_reverse_keys = vec!["Bogus3".to_string()];
        let inv = collect_invalid_keys(&cfg);
        assert_eq!(
            inv.atf,
            vec![
                "Bogus1".to_string(),
                "Bogus2".to_string(),
                "Bogus3".to_string()
            ]
        );
        assert_eq!(inv.group_count(), 1, "ATF 3필드는 단일 그룹으로 센다");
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

    /// 무효가 없으면 조각도 비어야 한다(호출부가 기본 문구를 쓴다).
    #[test]
    fn invalid_keys_detail_empty_when_valid() {
        let detail = invalid_keys_detail(&InvalidKeys::default(), ["a", "b", "c", "d"]);
        assert_eq!(detail, "");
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
    fn merge_ui_owned_carries_voice_toggle_keys() {
        let mut disk = Config::default();
        let mut ui = Config::default();
        ui.engine.voice.toggle_keys = vec!["Super+F10".to_string()];
        merge_ui_owned(&mut disk, &ui);
        assert_eq!(disk.engine.voice.toggle_keys, vec!["Super+F10"]);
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

    /// 알림 설정(engine.notify)은 UI-소유 — ui 값이 disk 값을 덮어쓴다(baseline 부재 시).
    #[test]
    fn merge_ui_owned_overwrites_notify() {
        let mut disk = Config::default();
        disk.engine.notify.enabled = true;
        let mut ui = Config::default();
        ui.engine.notify.enabled = false;
        ui.engine.notify.duration_ms = 3000;
        ui.engine.notify.set_event("mode_changed", true);

        merge_ui_owned(&mut disk, &ui);

        assert!(!disk.engine.notify.enabled);
        assert_eq!(disk.engine.notify.duration_ms, 3000);
        assert!(disk.engine.notify.event_enabled("mode_changed"));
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
        // persist_config 계약: 저장 성공 직후 baseline 을 방금 저장한 값으로 갱신.
        set_config_baseline(&disk);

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

    /// B1 가드: config 저장 사이트는 전부 `persist_and_report` 를 거친다.
    /// 자기 문구가 무효 키 경고를 덮어 경고가 점멸하던 회귀를 구조로 막는다.
    /// (wizard.rs 는 상태줄이 없어 예외 — 설정 모드 전환 지점에서만 경고를 싣는다.)
    ///
    /// `include_str!` 로 이 파일 자신을 읽으므로, 찾는 패턴을 리터럴 그대로 적으면
    /// 이 assert 문 자신의 문자열 리터럴이 검색 대상에 다시 걸려 카운트가 어긋난다
    /// (자기 매치). 조각을 나눠 런타임에 이어붙여 그 문제를 피한다.
    #[test]
    fn no_direct_persist_config_call_site_in_settings_main() {
        let src = include_str!("main.rs");
        let direct_call = ["persist_config(&cf", "g"].concat();
        assert_eq!(
            src.matches(direct_call.as_str()).count(),
            0,
            "persist_config 직접 호출 금지 — persist_and_report 로 수렴할 것"
        );
        let helper_call = ["persist_config(cfg", ", label)"].concat();
        assert_eq!(
            src.matches(helper_call.as_str()).count(),
            1,
            "persist_config 호출은 persist_and_report 안 1곳뿐이어야 함"
        );
    }

    /// M-12(A11Y-02/UX-SHARED-01) 회귀 가드: 접근성 프리셋의 자동반복 억제 적용이
    /// 다시 Windows 전용 cfg 게이트로 회귀하지 않도록 감시한다. 집행은
    /// `unim-dbus/src/engine_worker.rs` 데몬 게이트가 이미 플랫폼 무관으로 수행하므로,
    /// `on_apply_accessibility_preset` 클로저 본문은 어떤 `target_os` 게이트도 없이
    /// 무조건 켜야 한다.
    ///
    /// 검사 범위는 해당 클로저 본문으로 한정한다 — 파일 전체를 대상으로 하면
    /// 이 프리셋과 무관한 정당한 `cfg(target_os = "windows")` 분기(예: 대칭되는
    /// `cfg(target_os = "linux")` 분기의 반대편)를 추가하는 순간 이 테스트가
    /// 원인 불명으로 깨진다.
    ///
    /// `include_str!` 자기 매치 회피를 위해 찾는 리터럴을 조각내 이어붙인다(위 가드와 동일 기법).
    #[test]
    fn no_windows_only_cfg_gate_in_settings_main() {
        let src = include_str!("main.rs");
        let start_marker = ["on_apply_accessibility_preset(move |pre", "set| {"].concat();
        let end_marker = ["persist_and_report(&ui, &cfg, \"accessibility_pre", "set\", status);"].concat();

        let start = src
            .find(start_marker.as_str())
            .expect("on_apply_accessibility_preset 클로저를 찾을 수 없음 — 가드 대상 이동/개명 여부 확인 필요");
        let end = src[start..]
            .find(end_marker.as_str())
            .map(|rel| start + rel + end_marker.len())
            .expect("접근성 프리셋 클로저 종료 지점(persist_and_report 호출)을 찾을 수 없음");
        let body = &src[start..end];

        let needle = ["cfg(target_os = \"win", "dows\")"].concat();
        assert_eq!(
            body.matches(needle.as_str()).count(),
            0,
            "접근성 프리셋 클로저에 Windows 전용 cfg 게이트가 있으면 안 됨(M-12 회귀 — 리눅스 접근성 프리셋 무력화)"
        );
    }
}

/// 번들 번역 문맥 보정(`tr_context.rs`) 회귀 시험.
#[cfg(test)]
#[path = "../tr_context.rs"]
mod tr_context;

#[cfg(test)]
mod translation_tests {
    use super::tr_context::{collect_tr_contexts, contextualize_po, parse_po};

    const SLINT: &str = include_str!("../ui/settings.slint");
    const PO_EN: &str = include_str!("../translations/en/LC_MESSAGES/unim-settings.po");

    /// 화면의 모든 `@tr` 문자열에 영어 번역이 있어야 한다(빠지면 영어 화면에 한국어가 섞인다).
    #[test]
    fn every_tr_string_has_english_translation() {
        let contexts = collect_tr_contexts(SLINT);
        let (_, entries) = parse_po(PO_EN);
        let translated: std::collections::BTreeSet<&str> = entries
            .iter()
            // msgstr 줄들의 따옴표 안이 모두 비었으면 미번역이다.
            .filter(|e| {
                e.raw_msgstr
                    .iter()
                    .any(|l| !l.trim().trim_start_matches("msgstr").trim().trim_matches('"').is_empty())
            })
            .map(|e| e.msgid.as_str())
            .collect();
        let missing: Vec<&String> = contexts.keys().filter(|id| !translated.contains(id.as_str())).collect();
        assert!(missing.is_empty(), "영어 번역 없는 @tr {}건: {:?}", missing.len(), missing);
    }

    /// 영어 번역의 `{}` 자리표시자 개수가 원문과 같아야 한다(어긋나면 값이 빠지거나 `{}` 가 그대로 보인다).
    /// 어순을 바꾸려고 번호를 붙인 `{0}`·`{1}` 도 같은 개수로 센다.
    #[test]
    fn english_placeholders_match_msgid() {
        let count = |s: &str| {
            let b = s.as_bytes();
            let mut n = 0;
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'{' {
                    let mut j = i + 1;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b'}' {
                        n += 1;
                        i = j;
                    }
                }
                i += 1;
            }
            n
        };
        let (_, entries) = parse_po(PO_EN);
        let bad: Vec<&str> = entries
            .iter()
            .filter(|e| {
                let msgstr: String = e
                    .raw_msgstr
                    .iter()
                    .map(|l| l.trim().trim_start_matches("msgstr").trim().trim_matches('"'))
                    .collect();
                !msgstr.is_empty() && count(&msgstr) != count(&e.msgid)
            })
            .map(|e| e.msgid.as_str())
            .collect();
        assert!(bad.is_empty(), "자리표시자 개수가 다른 번역: {bad:?}");
    }

    /// `@tr` 은 settings.slint 에서만 수집된다 — 다른 .slint 에 문자열을 두면 영어 번역에서 통째로 빠진다.
    #[test]
    fn only_settings_slint_carries_tr_strings() {
        let widgets = include_str!("../ui/widgets.slint");
        assert!(!widgets.contains("@tr("), "widgets.slint 에는 @tr 를 두지 않는다(settings.slint 에서 넘겨 받을 것)");
    }

    /// 안내 문구의 '몇 초' 숫자(한국어 'N초 안에', 영어 'N seconds')가 되돌리기 시간과 모두 같다.
    #[test]
    fn undo_seconds_in_texts_match_window() {
        let secs = crate::UNDO_WINDOW_MS / 1000;
        let numbers_before = |text: &str, pat: &str| -> Vec<i32> {
            text.match_indices(pat)
                .filter_map(|(i, _)| {
                    let head = &text[..i];
                    let digits: String = head
                        .chars()
                        .rev()
                        .take_while(char::is_ascii_digit)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    digits.parse().ok()
                })
                .collect()
        };
        let ko = numbers_before(SLINT, "초 안에");
        assert_ne!(ko, [] as [i32; 0]);
        assert!(ko.iter().all(|&n| n == secs), "한국어 안내의 초가 다름: {ko:?}");
        let en = numbers_before(PO_EN, " seconds");
        assert!(en.contains(&secs), "영어 안내에 {secs} seconds 가 있어야 함");
    }

    /// 문맥 없는 .po 항목이 쓰인 컴포넌트마다 msgctxt 를 달고 복제돼야 한다.
    #[test]
    fn contextualize_adds_msgctxt_per_component() {
        let slint = "global Tr {\n    out property <string> a: @tr(\"가\");\n}\nexport component W inherits Window {\n    Text { text: @tr(\"가\"); }\n    Text { text: @tr(\"나\\n다\"); }\n}\n";
        let po = "msgid \"\"\nmsgstr \"\"\n\"Language: en\\n\"\n\nmsgid \"가\"\nmsgstr \"A\"\n\nmsgid \"나\\n다\"\nmsgstr \"B\"\n\nmsgid \"안 씀\"\nmsgstr \"X\"\n";
        let out = contextualize_po(po, &collect_tr_contexts(slint));
        assert!(out.contains("msgctxt \"Tr\"\nmsgid \"가\""));
        assert!(out.contains("msgctxt \"W\"\nmsgid \"가\""));
        assert!(out.contains("msgctxt \"W\"\nmsgid \"나\\n다\""));
        assert!(!out.contains("안 씀"));
        assert!(out.starts_with("msgid \"\"\nmsgstr \"\"\n\"Language: en\\n\""));
    }
}
