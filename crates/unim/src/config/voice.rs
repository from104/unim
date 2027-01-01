//! 음성 입력 설정

use serde::{Deserialize, Serialize};
use unim_asr::{VoiceBackend, VoiceEngine, VoiceModel, VoiceModelOptions};

fn default_voice_toggle_keys() -> Vec<String> {
    // 모든 플랫폼 공통 기본은 Ctrl+Shift+Insert. 글자 키가 아니라 평소 입력과 겹치지 않고,
    // Win 조합은 셸이, Ctrl+Alt+글자는 Word 등이 쓰기 때문이다. 정확-일치 규칙이라
    // Shift+Insert(붙여넣기)·Ctrl+Insert(복사)는 그대로 통과한다.
    vec!["Ctrl+Shift+Insert".to_string()]
}

/// 음성 입력 중 키를 쳤을 때 — `engine.voice.key_interrupt`
///
/// `Stop`(기본)은 글자·Space·Backspace·Enter·화살표 등 본문이나 커서를 바꾸는 키(와 Ctrl/Alt/Super
/// 조합 단축키)를 치면 음성 입력을 멈추고 아직 커밋하지 않은 구간을 버린다(키는 평소대로 앱에 간다).
/// `Continue` 는 키를 쳐도 계속 듣는다. Esc·음성 토글 단축키는 이 설정과 무관하게 지금 그대로다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceKeyInterrupt {
    /// 키를 쳐도 계속 듣기
    Continue,
    /// 키를 치면 멈춤. 알 수 없는 값도 여기로 읽는다(`other` 는 마지막 변형이어야 한다).
    #[default]
    #[serde(other)]
    Stop,
}

impl VoiceKeyInterrupt {
    /// 설정 파일·CLI 표기 문자열
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Continue => "continue",
        }
    }

    /// 표기 문자열 → 값 (대소문자 무시). 알 수 없으면 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stop" => Some(Self::Stop),
            "continue" => Some(Self::Continue),
            _ => None,
        }
    }
}

/// 음성 입력 설정 — `engine.voice`
///
/// 음성 입력 서비스(`org.atit.unim.Voice`)는 별도 프로세스다. 데몬은 단축키를 감지해
/// 그 서비스의 `Toggle` 을 비차단으로 호출할 뿐이다. Linux 전용(Windows 는 아직 미지원).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    /// 음성 입력 시작/중지 토글 단축키 목록 (기본 `["Ctrl+Shift+Insert"]`).
    ///
    /// 표기 문법·정확-일치 매칭 규칙은 `engine.auto_typefix.toggle_enabled_keys` 와
    /// 같다(`[수정자+]* <KeyName>`, 예: `Ctrl+Shift+Insert`, `Super+F10`). 한/영 모드와
    /// 무관하게 언제나 키를 소비한다. 비어 있으면 단축키를 쓰지 않는다.
    #[serde(default = "default_voice_toggle_keys")]
    pub toggle_keys: Vec<String>,

    /// 음성 인식 연산 장치 (기본 `auto` = Vulkan GPU 우선, 없으면 CPU).
    ///
    /// 값이 바뀌면 데몬이 떠 있는 음성 서비스에 `Quit` 을 보내, 다음 토글 때 새 설정으로
    /// 다시 뜬다. 필드 부재(레거시 YAML)는 `auto`.
    #[serde(default)]
    pub backend: VoiceBackend,

    /// 음성 인식 엔진 (기본 `auto` = 모든 엔진). 고르면 모델 자동 선택이 그 엔진의 모델로 좁혀진다.
    ///
    /// 값이 바뀌면 `backend` 와 같이 데몬이 음성 서비스에 `Quit` 을 보낸다. 필드 부재(레거시 YAML)·
    /// 알 수 없는 값은 `auto`.
    #[serde(default)]
    pub engine: VoiceEngine,

    /// 음성 인식 모델 (기본 `auto` = GPU 면 Cohere Transcribe 2.0, CPU 면 Qwen3-ASR 0.6B).
    /// 카탈로그 id 나 `local:<파일 이름>`(사용자 폴더에 직접 넣은 파일)을 쓸 수 있다.
    ///
    /// 값이 바뀌면 `backend` 와 같이 데몬이 음성 서비스에 `Quit` 을 보낸다. 고른 모델 파일이
    /// 없으면 auto 로 내려간다. 필드 부재(레거시 YAML)·알 수 없는 값은 `auto`.
    #[serde(default)]
    pub model: VoiceModel,

    /// 화면에 늘 떠 있는 작은 음성 막대를 띄울지 (기본 true). false 면 작은 막대는 안 뜨고,
    /// 듣는 동안의 큰 막대만 뜬다. 필드 부재(레거시 YAML)는 true.
    #[serde(default = "default_voice_bar_visible")]
    pub bar_visible: bool,

    /// 음성 입력을 켜고 끌 때의 신호음 (기본 true). 필드 부재(레거시 YAML)는 true.
    #[serde(default = "default_voice_beep")]
    pub beep: bool,

    /// 받아쓰기에 쓸 마이크 장치 이름(PipeWire/PulseAudio 소스 이름). 비어 있으면 시스템 기본.
    /// unim-voice 가 듣기 시작할 때마다 읽는다. 장치가 없어졌으면 기본으로 내려간다.
    #[serde(default)]
    pub microphone: String,

    /// 음성 입력 중 키를 쳤을 때 (기본 `stop`). 필드 부재(레거시 YAML)·알 수 없는 값은 `stop`.
    #[serde(default)]
    pub key_interrupt: VoiceKeyInterrupt,

    /// 모델별 옵션(숫자 변환·문장부호·언어). 키는 카탈로그 id 또는 `local:<파일 이름>`
    /// (`voice_models::options_key`). 없는 키는 기본값(문장부호 그대로·한국어)이다. unim-voice 가 듣기
    /// 시작할 때마다 읽는다 — 바꿔도 서비스를 다시 띄우지 않는다.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_options: std::collections::BTreeMap<String, VoiceModelOptions>,

    /// 음성 키워드 — 이름·전문 용어처럼 미리 알려 줄 낱말, 중요한 것부터. 키워드를 받는 모델에만 넘기고,
    /// 모델마다 `model_options.<모델>.keywords` 로 끈다. 듣기 시작할 때마다 읽는다.
    /// 목록이 아니거나 문자열이 아닌 값은 버린다(설정 전체를 손상으로 보지 않게).
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_strings")]
    pub keywords: Vec<String>,
}

fn lenient_strings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect())
}

impl VoiceConfig {
    /// 모델 키의 옵션(없으면 기본값).
    #[must_use]
    pub fn options_for(&self, key: &str) -> VoiceModelOptions {
        self.model_options.get(key).cloned().unwrap_or_default()
    }

    /// 모델 키의 옵션을 바꾼다. 기본값이 되면 항목을 지워 설정 파일을 짧게 둔다.
    pub fn set_options_for(&mut self, key: &str, o: VoiceModelOptions) {
        if o.is_default() {
            self.model_options.remove(key);
        } else {
            self.model_options.insert(key.to_string(), o);
        }
    }
}

fn default_voice_bar_visible() -> bool {
    true
}

fn default_voice_beep() -> bool {
    true
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            toggle_keys: default_voice_toggle_keys(),
            backend: VoiceBackend::default(),
            engine: VoiceEngine::default(),
            model: VoiceModel::default(),
            bar_visible: default_voice_bar_visible(),
            beep: default_voice_beep(),
            microphone: String::new(),
            key_interrupt: VoiceKeyInterrupt::default(),
            model_options: std::collections::BTreeMap::new(),
            keywords: Vec::new(),
        }
    }
}
