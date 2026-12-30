//! 단축키 칸의 값 점검

use super::{SettingsWindow, Tr};
use slint::{ComponentHandle, SharedString};
use unim::config::Config;
use unim::input_engine::InputEngine;

/// `"a, b, c"` → `["a","b","c"]` (공백 trim, 빈 항목 제거).
pub(super) fn split_keys(s: &str) -> Vec<String> {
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
pub(super) struct InvalidKeys {
    pub(super) toggle: Vec<String>,
    pub(super) hanja: Vec<String>,
    pub(super) auto_english: Vec<String>,
    /// ATF 토글 3필드(전체·정방향·역방향)와 음성 입력·화면 키보드·숫자패드 토글 합산 — 종전 단일 경고 문구를 유지한다.
    pub(super) atf: Vec<String>,
}

impl InvalidKeys {
    pub(super) fn is_empty(&self) -> bool {
        self.toggle.is_empty()
            && self.hanja.is_empty()
            && self.auto_english.is_empty()
            && self.atf.is_empty()
    }

    /// 비어 있지 않은 그룹 수 — 상태줄 단일/복수 문구 분기에 쓴다.
    pub(super) fn group_count(&self) -> usize {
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
            .chain(&e.screen_keyboard_keys)
            .chain(&e.keypad_keys)
            .filter(|k| InputEngine::parse_atf_hotkey(k).is_none())
            .cloned()
            .collect(),
    }
}

/// 2그룹 이상 동시 무효일 때 상태줄에 넣을 `필드명: 키들 / 필드명: 키들` 조각.
///
/// `labels` 순서는 `InvalidKeys` 필드 순서(토글·한자·자동 영문·오타 교정)와 같다.
/// Slint 를 타지 않는 순수 함수 — 단위 테스트 대상.
pub(super) fn invalid_keys_detail(inv: &InvalidKeys, labels: [&str; 4]) -> String {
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
