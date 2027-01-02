//! 전환 알림 설정

use serde::{Deserialize, Serialize};

/// 상황 알림(토스트) 값 범위 상수
pub const NOTIFY_DURATION_MIN: u32 = 500;

pub const NOTIFY_DURATION_MAX: u32 = 5000;

/// `notify.events` 에 쓸 수 있는 이벤트 설정명 9종 (`NOTIFY_SPEC` §2.1 "설정명" 열).
///
/// 미지 원소는 게이트가 무시한다. `password_leave`·`mode_changed` 는 기본 목록에서 제외.
pub const NOTIFY_EVENT_NAMES: [&str; 9] = [
    "atf_corrected",
    "atf_suppressed",
    "blacklist_learned",
    "password_enter",
    "password_leave",
    "mode_toggle_suppressed",
    "mode_changed",
    "feature_toggled",
    "feature_result",
];

fn default_notify_enabled() -> bool {
    true
}

fn default_notify_duration_ms() -> u32 {
    2000
}

fn default_notify_show_text() -> bool {
    false
}

pub(super) fn default_notify_events() -> Vec<String> {
    // 기본 ON 7종. 리스트를 한 번 저장한 사용자에게 새 이벤트가 자동으로 켜지지 않는 것은
    // 의도된 보수적 동작이다(NOTIFY_SPEC §5).
    [
        "atf_corrected",
        "atf_suppressed",
        "blacklist_learned",
        "password_enter",
        "mode_toggle_suppressed",
        "feature_toggled",
        "feature_result",
    ]
    .iter()
    .map(std::string::ToString::to_string)
    .collect()
}

/// 알림 문구 언어 선택
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyLanguage {
    /// 로케일 환경변수로 판정 (호출자가 결정해 코어에 넘긴다)
    #[default]
    Auto,
    /// 한국어 고정
    Ko,
    /// 영어 고정
    En,
}

impl NotifyLanguage {
    /// 설정 문자열(`auto|ko|en`)에서 변환합니다. 대소문자 무시, 미지 값은 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "ko" => Some(Self::Ko),
            "en" => Some(Self::En),
            _ => None,
        }
    }

    /// 설정 문자열 표기를 반환합니다.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ko => "ko",
            Self::En => "en",
        }
    }
}

/// 토스트 표시 모서리 (Windows 전용 — 그 외 플랫폼은 무시)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyCorner {
    /// 플랫폼 기본 (Windows: 우하단)
    #[default]
    Auto,
    TopRight,
    BottomRight,
    TopLeft,
    BottomLeft,
}

impl NotifyCorner {
    /// 설정 문자열(`auto|top_right|bottom_right|top_left|bottom_left`)에서 변환합니다.
    /// 대소문자 무시, `-` 도 `_` 로 받는다. 미지 값은 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "auto" => Some(Self::Auto),
            "top_right" => Some(Self::TopRight),
            "bottom_right" => Some(Self::BottomRight),
            "top_left" => Some(Self::TopLeft),
            "bottom_left" => Some(Self::BottomLeft),
            _ => None,
        }
    }

    /// 설정 문자열 표기를 반환합니다.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::TopRight => "top_right",
            Self::BottomRight => "bottom_right",
            Self::TopLeft => "top_left",
            Self::BottomLeft => "bottom_left",
        }
    }
}

/// 상황 알림(토스트) 설정 — `engine.notify` (`NOTIFY_SPEC` §5)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    /// 전역 스위치. false 면 이벤트를 만들지 않는다(게이트 전체 정지).
    #[serde(default = "default_notify_enabled")]
    pub enabled: bool,
    /// 표시 시간 (ms, 500~5000). GNOME 알림 배너는 셸 고정 시간이라 무시한다.
    #[serde(default = "default_notify_duration_ms")]
    pub duration_ms: u32,
    /// 문구 언어 (`auto|ko|en`)
    #[serde(default)]
    pub language: NotifyLanguage,
    /// 교정 전후 텍스트·단어를 표시할지 (기본 false = 가림).
    ///
    /// 목적(비밀번호 칸 등)을 감지 못 하는 환경에서 입력 일부가 화면·알림 서버로 샐 수
    /// 있으므로 기본 false 로 둔다.
    #[serde(default = "default_notify_show_text")]
    pub show_text: bool,
    /// 표시 모서리 (Windows 전용)
    #[serde(default)]
    pub corner: NotifyCorner,
    /// 켤 이벤트 설정명 목록 ([`NOTIFY_EVENT_NAMES`] 의 부분집합, 미지 원소는 무시)
    #[serde(default = "default_notify_events")]
    pub events: Vec<String>,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            enabled: default_notify_enabled(),
            duration_ms: default_notify_duration_ms(),
            language: NotifyLanguage::default(),
            show_text: default_notify_show_text(),
            corner: NotifyCorner::default(),
            events: default_notify_events(),
        }
    }
}

impl NotifyConfig {
    /// 값 범위를 허용 범위로 강제 보정합니다 (`duration_ms` 500~5000).
    pub fn clamp_ranges(&mut self) {
        self.duration_ms = self
            .duration_ms
            .clamp(NOTIFY_DURATION_MIN, NOTIFY_DURATION_MAX);
    }

    /// 설정명(`atf_corrected` 등)이 켜져 있는지 확인합니다.
    #[must_use]
    pub fn event_enabled(&self, setting_name: &str) -> bool {
        self.events.iter().any(|e| e == setting_name)
    }

    /// 이벤트 설정명을 켜거나 끕니다(GUI 이벤트 스위치용). 이미 같은 상태면 무변경이고,
    /// 켤 때는 목록 끝에 추가한다. 미지 원소 등 다른 항목은 건드리지 않는다.
    pub fn set_event(&mut self, setting_name: &str, on: bool) {
        if on {
            if !self.event_enabled(setting_name) {
                self.events.push(setting_name.to_string());
            }
        } else {
            self.events.retain(|e| e != setting_name);
        }
    }
}
