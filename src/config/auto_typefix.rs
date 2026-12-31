//! `AutoTypeFix` 설정

use serde::{Deserialize, Serialize};

/// `AutoTypeFix` 값 범위 상수
pub const AUTO_TYPEFIX_KOR_THRESHOLD_MIN: u8 = 1;

pub const AUTO_TYPEFIX_KOR_THRESHOLD_MAX: u8 = 6;

pub const AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN: u8 = 2;

pub const AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX: u8 = 8;

pub const AUTO_TYPEFIX_TIME_WINDOW_MIN: u32 = 500;

pub const AUTO_TYPEFIX_TIME_WINDOW_MAX: u32 = 5000;

pub const AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN: u16 = 1;

pub const AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX: u16 = 12;

pub const AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN: u8 = 5;

pub const AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX: u8 = 15;

fn default_auto_typefix_enabled() -> bool {
    true
}

fn default_auto_typefix_time_window_ms() -> u32 {
    5000
}

fn default_auto_typefix_forward_time_window_ms() -> u32 {
    default_auto_typefix_time_window_ms()
}

fn default_auto_typefix_reverse_time_window_ms() -> u32 {
    default_auto_typefix_time_window_ms()
}

fn default_auto_typefix_kor_syllable_threshold() -> u8 {
    2
}

fn default_auto_typefix_eng_word_min_length() -> u8 {
    3
}

fn default_auto_typefix_forward() -> bool {
    true
}

fn default_auto_typefix_reverse() -> bool {
    true
}

fn default_auto_typefix_skip_on_english_word() -> bool {
    true
}

fn default_auto_typefix_skip_on_complete_syllable() -> bool {
    true
}

fn default_auto_typefix_rollback_detection() -> bool {
    true
}

fn default_auto_typefix_tentative_expiry_hours() -> u16 {
    4
}

fn default_auto_typefix_observation_timeout_secs() -> u8 {
    10
}

fn default_auto_typefix_user_dict_enabled() -> bool {
    true
}

fn default_auto_typefix_toggle_enabled_keys() -> Vec<String> {
    // base 가 F8 인 이유: F9~F11 은 미디어 키·잘라내기/복사/붙여넣기 리매핑
    // (input-remapper 등)으로 OS 에 도달하지 못하는 키보드가 실재해(실사용 보고)
    // 도달성이 좋은 F8 을 쓴다. 한자/이모지 트리거(맨 F9)와도 자연히 무충돌.
    // Shift 조합인 이유: 수정자 정확-일치라 맨 F8 및 다른 조합(Ctrl+F8 등)은
    // 매칭되지 않고 종전대로 앱에 전달된다.
    vec!["Shift+F8".to_string()]
}

fn default_auto_typefix_toggle_forward_keys() -> Vec<String> {
    Vec::new()
}

fn default_auto_typefix_toggle_reverse_keys() -> Vec<String> {
    Vec::new()
}

/// 자동 오타 교정이 낱말의 언어를 가리는 방법 (`engine.auto_typefix.method`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtfMethod {
    /// 모델 교정. 작은 판정 모델([`crate::lang_judge`])을 쓴다. 음절 수·영단어 길이·`suppress` 의 영단어와 완성 음절 조건은 쓰지 않는다.
    #[default]
    Model,
    /// 규칙 교정. 영어 사전과 완성 음절 수로 정한다
    Rules,
}

impl AtfMethod {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Rules => "rules",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "model" => Some(Self::Model),
            "rules" => Some(Self::Rules),
            _ => None,
        }
    }
}

/// 자동 오타 교정 (`AutoTypeFix`) 설정
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, from = "AutoTypeFixCompat")]
#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 스위치다")]
pub struct AutoTypeFixConfig {
    /// 활성화 여부
    pub enabled: bool,
    /// 낱말의 언어를 가리는 방법
    pub method: AtfMethod,
    /// 한/영 키 없이 쓰기 (기본 꺼짐). 낱말이 끝날 때마다 지금 상태와 상관없이 더 그럴듯한 언어로 맞춘다.
    /// 판정 모델을 쓰므로 `method` 가 `rules` 여도 모델로 가린다. 한/영 키는 그대로 듣는다.
    pub keyless: bool,
    /// 순방향 (영→한) 시간 윈도우 (ms) — 이 시간 내의 키스트로크만 검사 (500~5000)
    pub forward_time_window_ms: u32,
    /// 역방향 (한→영) 시간 윈도우 (ms) — 이 시간 내의 키스트로크만 검사 (500~5000)
    pub reverse_time_window_ms: u32,
    /// 순방향 (영→한) 트리거: 한글 완성 음절 수 (1~6)
    pub kor_syllable_threshold: u8,
    /// 역방향 (한→영) 트리거: 영문 단어 최소 길이 (2~8)
    pub eng_word_min_length: u8,
    /// 순방향 (영→한 교정) 활성화
    pub forward: bool,
    /// 역방향 (한→영 교정) 활성화
    pub reverse: bool,
    /// 교정을 억제하는 조건들
    pub suppress: AtfSuppress,
    /// 임시 억제 단어 만료 기간 (시간) — 이 기간 내 수동 확정 안 되면 inactive로 전환 (1~12, 기본 4)
    pub tentative_expiry_hours: u16,
    /// 재트리거 관찰 창 (초) — 첫 교정 후 이 시간 내에 동일 입력이 재트리거되면 오탐으로 판정 (5~15, 기본 10)
    pub observation_timeout_secs: u8,
    /// 역방향 사용자 사전 설정
    pub user_dict: AtfUserDict,
    /// `AutoTypeFix` 전체(`enabled`) 토글 단축키 목록 (기본 `["Shift+F8"]`).
    ///
    /// 표기 문법은 `[수정자+]* <KeyName>` — 수정자 토큰은 `Ctrl`/`Control`, `Alt`,
    /// `Super`/`Win`/`Meta`, `Shift` 이며 대소문자·순서 무관이다(예: `Shift+F8`,
    /// `F10`, `Ctrl+Shift+F7`). `<KeyName>` 은 기존 `KeyCode` 이름(대소문자 구분).
    /// 구분자는 `+` 가 정식이며, `+` 가 전혀 없는 표기는 `-` 도 허용한다
    /// (`Ctrl-Left` = `Ctrl+Left`).
    ///
    /// 매칭은 **정확 일치**다: 표기에 등장한 수정자는 눌려 있어야 하고, 등장하지
    /// 않은 수정자는 눌리면 안 된다. 따라서 수정자 없는 기존 표기(`F10`)는 종전과
    /// 100% 동일하게 동작하며, 설정에 없는 조합(`Shift+F10` 컨텍스트 메뉴 등)은
    /// 소비되지 않고 앱으로 통과한다. 비어 있으면 아무 키도 소비하지 않는다.
    ///
    /// 파싱 규칙·환경별 상세(Windows TSF/IMM32 는 test 단계 정확-일치 소비로 조합
    /// 지원, GTK3/4 idle F 키 우회)는 `InputEngine::parse_atf_hotkey` rustdoc 참조.
    pub toggle_enabled_keys: Vec<String>,
    /// 순방향(영→한) 교정 토글 단축키 목록 (옵트인 — 기본 빈 목록).
    /// 문법·매칭 규칙은 [`Self::toggle_enabled_keys`] 와 동일.
    pub toggle_forward_keys: Vec<String>,
    /// 역방향(한→영) 교정 토글 단축키 목록 (옵트인 — 기본 빈 목록).
    /// 문법·매칭 규칙은 [`Self::toggle_enabled_keys`] 와 동일.
    pub toggle_reverse_keys: Vec<String>,
}

/// [`AutoTypeFixConfig`] 를 읽을 때 거치는 형. 옛 버전이 쓴 키를 여기서 받아 새 필드로 옮긴다.
///
/// 읽는 단계에서 옮겨야 한다: `config.yaml` → `config.json` 옮김([`crate::legacy_yaml`])은 읽은 값을 곧바로
/// 다시 쓰므로, 읽은 뒤의 후처리에 맡기면 옛 키 값이 저장에서 빠져 기본값으로 바뀐다.
#[derive(Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 스위치다")]
struct AutoTypeFixCompat {
    pub(super) enabled: bool,
    pub(super) method: AtfMethod,
    pub(super) keyless: bool,
    pub(super) forward_time_window_ms: u32,
    pub(super) reverse_time_window_ms: u32,
    pub(super) kor_syllable_threshold: u8,
    pub(super) eng_word_min_length: u8,
    pub(super) forward: bool,
    pub(super) reverse: bool,
    pub(super) suppress: AtfSuppress,
    pub(super) tentative_expiry_hours: u16,
    pub(super) observation_timeout_secs: u8,
    pub(super) user_dict: AtfUserDict,
    pub(super) toggle_enabled_keys: Vec<String>,
    pub(super) toggle_forward_keys: Vec<String>,
    pub(super) toggle_reverse_keys: Vec<String>,
    /// 옛 통합 시간 창 → `forward_time_window_ms`·`reverse_time_window_ms`
    pub(super) time_window_ms: Option<u32>,
    /// 옛 평면 키 → `suppress.english_word`
    pub(super) skip_on_english_word: Option<bool>,
    /// 옛 평면 키 → `suppress.complete_syllable`
    pub(super) skip_on_complete_syllable: Option<bool>,
    /// 옛 평면 키 → `suppress.rollback`
    pub(super) rollback_detection: Option<bool>,
    /// 옛 평면 키 → `user_dict.enabled`
    pub(super) user_dict_enabled: Option<bool>,
}

impl Default for AutoTypeFixCompat {
    fn default() -> Self {
        let d = AutoTypeFixConfig::default();
        Self {
            enabled: d.enabled,
            method: d.method,
            keyless: d.keyless,
            forward_time_window_ms: d.forward_time_window_ms,
            reverse_time_window_ms: d.reverse_time_window_ms,
            kor_syllable_threshold: d.kor_syllable_threshold,
            eng_word_min_length: d.eng_word_min_length,
            forward: d.forward,
            reverse: d.reverse,
            suppress: d.suppress,
            tentative_expiry_hours: d.tentative_expiry_hours,
            observation_timeout_secs: d.observation_timeout_secs,
            user_dict: d.user_dict,
            toggle_enabled_keys: d.toggle_enabled_keys,
            toggle_forward_keys: d.toggle_forward_keys,
            toggle_reverse_keys: d.toggle_reverse_keys,
            time_window_ms: None,
            skip_on_english_word: None,
            skip_on_complete_syllable: None,
            rollback_detection: None,
            user_dict_enabled: None,
        }
    }
}

impl From<AutoTypeFixCompat> for AutoTypeFixConfig {
    /// 옛 평면 bool 키는 있으면 그 값이 이긴다(옛 버전이 쓴 파일에만 있다). 옛 통합 시간 창은
    /// 새 두 필드 가운데 기본값인 쪽에만 넣는다.
    fn from(c: AutoTypeFixCompat) -> Self {
        let window = |new: u32, default: u32| match c.time_window_ms {
            Some(old) if new == default => old,
            _ => new,
        };
        Self {
            enabled: c.enabled,
            method: c.method,
            keyless: c.keyless,
            forward_time_window_ms: window(
                c.forward_time_window_ms,
                default_auto_typefix_forward_time_window_ms(),
            ),
            reverse_time_window_ms: window(
                c.reverse_time_window_ms,
                default_auto_typefix_reverse_time_window_ms(),
            ),
            kor_syllable_threshold: c.kor_syllable_threshold,
            eng_word_min_length: c.eng_word_min_length,
            forward: c.forward,
            reverse: c.reverse,
            suppress: AtfSuppress {
                english_word: c.skip_on_english_word.unwrap_or(c.suppress.english_word),
                complete_syllable: c.skip_on_complete_syllable.unwrap_or(c.suppress.complete_syllable),
                rollback: c.rollback_detection.unwrap_or(c.suppress.rollback),
            },
            tentative_expiry_hours: c.tentative_expiry_hours,
            observation_timeout_secs: c.observation_timeout_secs,
            user_dict: AtfUserDict { enabled: c.user_dict_enabled.unwrap_or(c.user_dict.enabled) },
            toggle_enabled_keys: c.toggle_enabled_keys,
            toggle_forward_keys: c.toggle_forward_keys,
            toggle_reverse_keys: c.toggle_reverse_keys,
        }
    }
}

/// `AutoTypeFix` 가 교정을 억제하는 조건들 (`engine.auto_typefix.suppress`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtfSuppress {
    /// 순방향 트리거 시 영단어 매칭(사전 hit)이면 억제 (기본 true).
    /// 옛 키: `skip_on_english_word`.
    pub english_word: bool,
    /// 역방향 트리거 시 버퍼의 한글이 모두 완성 음절이면 억제 (기본 true).
    /// 옛 키: `skip_on_complete_syllable`.
    pub complete_syllable: bool,
    /// 재트리거 기반 학습형 억제. 동일 입력이 관찰 창 내에 재차 트리거되면
    /// 오탐 후보로 간주해 해당 순간에도 교정을 억제하고 blacklist에 기록한다 (기본 true).
    /// 옛 키: `rollback_detection`.
    pub rollback: bool,
}

impl Default for AtfSuppress {
    fn default() -> Self {
        Self {
            english_word: default_auto_typefix_skip_on_english_word(),
            complete_syllable: default_auto_typefix_skip_on_complete_syllable(),
            rollback: default_auto_typefix_rollback_detection(),
        }
    }
}

/// 역방향 사용자 사전 설정 (`engine.auto_typefix.user_dict`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtfUserDict {
    /// 역방향 사용자 사전(`~/.config/unim/typefix-userdict.json`) 사용 여부 (기본 true).
    /// 활성 시 사전 등록 단어는 `eng_word_min_length` 및 내장 영어 사전 검사를 우회하여 즉시 교정.
    /// 옛 키: `user_dict_enabled`.
    pub enabled: bool,
}

impl Default for AtfUserDict {
    fn default() -> Self {
        Self { enabled: default_auto_typefix_user_dict_enabled() }
    }
}

impl Default for AutoTypeFixConfig {
    fn default() -> Self {
        Self {
            enabled: default_auto_typefix_enabled(),
            method: AtfMethod::default(),
            keyless: false,
            forward_time_window_ms: default_auto_typefix_forward_time_window_ms(),
            reverse_time_window_ms: default_auto_typefix_reverse_time_window_ms(),
            kor_syllable_threshold: default_auto_typefix_kor_syllable_threshold(),
            eng_word_min_length: default_auto_typefix_eng_word_min_length(),
            forward: default_auto_typefix_forward(),
            reverse: default_auto_typefix_reverse(),
            suppress: AtfSuppress::default(),
            tentative_expiry_hours: default_auto_typefix_tentative_expiry_hours(),
            observation_timeout_secs: default_auto_typefix_observation_timeout_secs(),
            user_dict: AtfUserDict::default(),
            toggle_enabled_keys: default_auto_typefix_toggle_enabled_keys(),
            toggle_forward_keys: default_auto_typefix_toggle_forward_keys(),
            toggle_reverse_keys: default_auto_typefix_toggle_reverse_keys(),
        }
    }
}

impl AutoTypeFixConfig {
    /// 판정 모델로 가리는가.
    #[must_use]
    pub fn uses_model(&self) -> bool {
        self.keyless || self.method == AtfMethod::Model
    }

    /// 영문 상태에서 친 글쇠도 보아야 하는가. 역방향으로 고친 낱말에 붙인 조사는 영문 상태에서 들어온다.
    #[must_use]
    pub fn watches_english(&self) -> bool {
        self.enabled && (self.forward || self.keyless || (self.reverse && self.uses_model()))
    }

    /// 값 범위를 허용 범위로 강제 보정합니다.
    ///
    /// CLI/GUI 양쪽에서 중복 범위 검증을 피하기 위해 config 레벨에서 한 번에 clamp.
    pub fn clamp_ranges(&mut self) {
        self.kor_syllable_threshold = self.kor_syllable_threshold.clamp(
            AUTO_TYPEFIX_KOR_THRESHOLD_MIN,
            AUTO_TYPEFIX_KOR_THRESHOLD_MAX,
        );
        self.eng_word_min_length = self.eng_word_min_length.clamp(
            AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN,
            AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX,
        );
        self.forward_time_window_ms = self
            .forward_time_window_ms
            .clamp(AUTO_TYPEFIX_TIME_WINDOW_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX);
        self.reverse_time_window_ms = self
            .reverse_time_window_ms
            .clamp(AUTO_TYPEFIX_TIME_WINDOW_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX);
        self.tentative_expiry_hours = self.tentative_expiry_hours.clamp(
            AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN,
            AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX,
        );
        self.observation_timeout_secs = self.observation_timeout_secs.clamp(
            AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
            AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX,
        );
    }
}
