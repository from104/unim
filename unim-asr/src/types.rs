//! 음성 설정 값의 형 — 연산 장치·엔진 id·모델 id. 코어 `unim::config` 가 다시 내보낸다.

use serde::{Deserialize, Serialize};

/// 음성 입력 연산 장치 — `engine.voice.backend`
///
/// `Auto`(기본)는 별도 그래픽카드(Vulkan)를 우선 쓰고, 없거나 내장 그래픽뿐이면 CPU 로 받아쓴다
/// (내장 그래픽은 CPU 보다 느렸다). `Gpu` 는 Vulkan 강제,
/// `Cpu` 는 CPU 강제. CPU 도 정확도(CER)는 GPU 와 같고 시간만 더 든다. Linux 전용.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceBackend {
    /// GPU(Vulkan) 강제
    Gpu,
    /// CPU 강제
    Cpu,
    /// GPU(Vulkan) 우선, 없으면 CPU. 알 수 없는 값도 여기로 읽는다 — 오타 하나로
    /// config.json 전체가 손상 판정돼 초기화되는 일을 막는다. (`other` 는 마지막 변형이어야 한다)
    #[default]
    #[serde(other)]
    Auto,
}

impl VoiceBackend {
    /// 설정 파일·CLI 표기 문자열
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }

    /// 표기 문자열 → 값 (대소문자 무시). 알 수 없으면 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "gpu" => Some(Self::Gpu),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }
}

/// 음성 인식 엔진 — `engine.voice.engine`
///
/// 값은 엔진 id 문자열이다(`auto` 또는 `catalog::ENGINES` 의 id). `Auto`(기본)는 모든 엔진의 모델을
/// 후보로 삼는다. 엔진을 고르면 모델 자동 선택과 설정 앱 목록이 그 엔진의 모델로 좁혀진다. 모델을 못 박았으면
/// 그 모델의 엔진을 쓴다. 엔진을 늘릴 때 이 타입·설정 앱·CLI·D-Bus 코드는 고치지 않는다 — `ENGINES` 에 행을
/// 더하면 [`VoiceEngine::ALL`]·[`VoiceEngine::parse`] 가 따라온다. 알 수 없는 값은 `auto` 로 읽는다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VoiceEngine(&'static str);

#[allow(non_upper_case_globals)]
impl VoiceEngine {
    /// 모든 엔진. 알 수 없는 값·문자열이 아닌 값도 여기로 읽는다.
    pub const Auto: VoiceEngine = VoiceEngine("auto");
    /// transcribe.cpp (GGUF — Cohere·Qwen3-ASR·Whisper 등)
    pub const TranscribeCpp: VoiceEngine = VoiceEngine("transcribe-cpp");
    /// sherpa-onnx (ONNX). 지금 카탈로그에 모델이 없어 설정에서 고르지 않는다(`catalog::selectable_engines`).
    pub const SherpaOnnx: VoiceEngine = VoiceEngine("sherpa-onnx");

    /// 엔진 표의 id 로 만든다(검사하지 않는다 — `ENGINES` 상수용).
    #[must_use]
    pub const fn id(id: &'static str) -> Self {
        VoiceEngine(id)
    }

    /// 고를 수 있는 값(자동 포함) — 설정 앱·CLI 목록 순서. 자동 다음에 `ENGINES` 순서.
    pub const ALL: [VoiceEngine; 1 + crate::catalog::ENGINES.len()] = {
        let mut a = [VoiceEngine::Auto; 1 + crate::catalog::ENGINES.len()];
        let mut i = 0;
        while i < crate::catalog::ENGINES.len() {
            a[i + 1] = crate::catalog::ENGINES[i].id;
            i += 1;
        }
        a
    };

    /// 설정 파일·CLI 표기 문자열
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        self.0
    }

    /// 표기 문자열 → 값 (대소문자 무시). 알 수 없으면 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }

    /// 설정 값으로 받는 엔진 — [`parse`](Self::parse) 중 고를 모델이 있는 엔진만
    /// ([`crate::catalog::selectable_engines`]). 설정 파일·D-Bus·CLI 가 쓴다.
    #[must_use]
    pub fn parse_selectable(s: &str) -> Option<Self> {
        Self::parse(s).filter(|e| crate::catalog::selectable_engines().contains(e))
    }
}

impl Default for VoiceEngine {
    fn default() -> Self {
        Self::Auto
    }
}

impl Serialize for VoiceEngine {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for VoiceEngine {
    /// 알 수 없는 값·빈 값·문자열이 아닌 값은 `auto` — 오타 하나로 config.json 전체가 손상 판정되지 않게.
    /// 고를 모델이 없는 엔진(카탈로그에서 모델이 빠진 sherpa-onnx 등)도 `auto` 로 읽는다.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(v.as_str().and_then(Self::parse_selectable).unwrap_or_default())
    }
}

/// 음성 인식 모델 — `engine.voice.model`
///
/// 값은 문자열 id 다.
/// - `auto`(기본): 실제로 쓰는 연산 장치에 따라 카탈로그의 자동 순서로 고른다(GPU 면 Cohere Transcribe
///   2.0, CPU 면 Qwen3-ASR 0.6B 를 먼저 쓰고, 없으면 다음 후보로 내려간다).
/// - 카탈로그 id(`catalog::CATALOG`, 예 `cohere-transcribe-2.0`): 그 모델을 못 박는다.
/// - `local:<파일 이름>`: 사용자 모델 폴더에 직접 넣은 파일(카탈로그 밖). 엔진은 확장자로 정한다.
///
/// 고른 파일이 없으면 자동으로 내려간다. 알 수 없는 값(옛 whisper·Qwen id 포함)은 `auto` 로 읽는다.
/// 모델 파일은 `~/.local/share/unim/models/`(Windows `%LOCALAPPDATA%\unim\models\`)에 둔다.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VoiceModel(std::borrow::Cow<'static, str>);

#[allow(non_upper_case_globals)]
impl VoiceModel {
    /// 장치별 자동
    pub const Auto: VoiceModel = VoiceModel(std::borrow::Cow::Borrowed("auto"));
    /// Cohere Transcribe 2.0 (`Q4_K_M`)
    pub const CohereTranscribe2: VoiceModel = VoiceModel(std::borrow::Cow::Borrowed("cohere-transcribe-2.0"));
    /// Cohere Transcribe 2.0 Nano (`Q4_K_M`)
    pub const CohereTranscribe2Nano: VoiceModel =
        VoiceModel(std::borrow::Cow::Borrowed("cohere-transcribe-2.0-nano"));

    /// 사용자 폴더 파일 모델의 id 머리
    pub const LOCAL_PREFIX: &'static str = "local:";

    /// 카탈로그 id 로 만든다(검사하지 않는다 — 카탈로그 상수용).
    #[must_use]
    pub const fn catalog(id: &'static str) -> Self {
        VoiceModel(std::borrow::Cow::Borrowed(id))
    }

    /// 사용자 폴더 파일 모델. 모델 폴더 바로 아래의 평범한 파일 이름이고 어느 엔진이 올릴 수 있는
    /// 확장자(`catalog::engine_for_file`)여야 한다. 경로 구분자·드라이브 표기(`:`)·제어 문자·
    /// 앞뒤 공백·255바이트 초과·`.part` 는 받지 않는다.
    pub fn local(file_name: &str) -> Option<Self> {
        let n = file_name;
        if n.is_empty()
            || n.len() > 255
            || n.trim() != n
            || n.starts_with('.')
            || n.contains(['/', '\\', ':'])
            || n.chars().any(char::is_control)
            || crate::catalog::engine_for_file(n).is_none()
        {
            return None;
        }
        Some(VoiceModel(std::borrow::Cow::Owned(format!("{}{n}", Self::LOCAL_PREFIX))))
    }

    /// 설정 파일·CLI 표기 문자열
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_auto(&self) -> bool {
        *self == Self::Auto
    }

    /// `local:` 모델이면 파일 이름
    #[must_use]
    pub fn local_file(&self) -> Option<&str> {
        self.0.strip_prefix(Self::LOCAL_PREFIX)
    }

    /// 표기 문자열 → 값. `auto`·카탈로그 id 는 대소문자를 무시하고, `local:` 뒤의 파일 이름은 그대로
    /// 둔다. 알 수 없으면 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if let Some(rest) = t.get(..Self::LOCAL_PREFIX.len())
            && rest.eq_ignore_ascii_case(Self::LOCAL_PREFIX) {
                return Self::local(&t[Self::LOCAL_PREFIX.len()..]);
            }
        let l = t.to_ascii_lowercase();
        if l == "auto" {
            return Some(Self::Auto);
        }
        crate::catalog::entries().find(|e| e.id == l).map(|e| Self::catalog(e.id))
    }
}

impl Default for VoiceModel {
    fn default() -> Self {
        Self::Auto
    }
}

impl std::fmt::Display for VoiceModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for VoiceModel {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for VoiceModel {
    /// 알 수 없는 값·문자열이 아닌 값은 `auto` — 오타 하나로 config.json 전체가 손상 판정되지 않게.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(v.as_str().and_then(Self::parse).unwrap_or_default())
    }
}

/// 받아쓴 글의 문장부호 처리 — `engine.voice.model_options.<모델>.punctuation`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Punctuation {
    /// 구간 끝의 마침표·물음표·느낌표만 지운다(말을 쉴 때마다 마침표가 찍히는 모델).
    StripEnd,
    /// 마침표·쉼표·물음표·느낌표를 다 지운다(숫자 안의 `3.5`·`3,000` 은 남긴다).
    StripAll,
    /// 모델이 낸 그대로(기본). 알 수 없는 값도 여기로 읽는다. (`other` 는 마지막 변형이어야 한다)
    #[default]
    #[serde(other)]
    Keep,
}

impl Punctuation {
    pub const ALL: [Punctuation; 3] = [Punctuation::Keep, Punctuation::StripEnd, Punctuation::StripAll];

    /// 설정 파일·CLI 표기 문자열
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::StripEnd => "strip_end",
            Self::StripAll => "strip_all",
        }
    }

    /// 표기 문자열 → 값 (대소문자 무시, `-` 도 받음). 알 수 없으면 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace('-', "_");
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// 받아쓰기 언어 — `engine.voice.model_options.<모델>.language`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceLanguage {
    /// 모델이 판별한다(판별을 못 하는 모델은 한국어).
    Auto,
    /// 영어
    En,
    /// 한국어(기본). 알 수 없는 값도 여기로 읽는다. (`other` 는 마지막 변형이어야 한다)
    #[default]
    #[serde(other)]
    Ko,
}

impl VoiceLanguage {
    pub const ALL: [VoiceLanguage; 3] = [VoiceLanguage::Ko, VoiceLanguage::En, VoiceLanguage::Auto];

    /// 설정 파일·CLI 표기 문자열
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ko => "ko",
            Self::En => "en",
        }
    }

    /// 표기 문자열 → 값 (대소문자 무시). 알 수 없으면 `None`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }

    /// 엔진에 넘길 언어 코드. `Auto` 는 `None`(모델이 판별).
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Ko => Some("ko"),
            Self::En => Some("en"),
        }
    }
}

/// 모델 하나의 옵션 — `engine.voice.model_options.<모델 키>`. 모델 키는 카탈로그 id 또는
/// `local:<파일 이름>`([`crate::catalog::options_key`]). 없는 키·없는 필드는 기본값이다.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceModelOptions {
    /// 숫자 변환(ITN). `None`(기본)은 모델 기본값. 스위치가 있는 모델에서만 쓴다.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient_opt_bool")]
    pub itn: Option<bool>,
    pub punctuation: Punctuation,
    pub language: VoiceLanguage,
    /// 음성 키워드([`crate::keywords`])를 이 모델에 알려 줄까. `None`(기본)은 켬. 키워드를 받는 모델에서만 쓴다.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient_opt_bool")]
    pub keywords: Option<bool>,
}

impl VoiceModelOptions {
    /// 기본값과 같은가(설정 파일에서 이 묶음을 뺄 때 쓴다).
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// 키워드를 이 모델에 알려 주는가.
    #[must_use]
    pub fn keywords_on(&self) -> bool {
        self.keywords.unwrap_or(true)
    }
}

/// `true`/`false` 와 CLI 표기 `on`/`off`(대소문자 무시)를 받는다. 그 밖의 값(오타 등)은 `None` — 오타 하나로
/// config.json 전체가 손상 판정되지 않게.
fn lenient_opt_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_bool().or_else(|| v.as_str().and_then(parse_on_off)))
}

/// `on`·`true` → 참, `off`·`false` → 거짓(대소문자 무시). CLI 와 설정 파일이 같은 규칙을 쓴다.
pub fn parse_on_off(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "on" | "true" => Some(true),
        "off" | "false" => Some(false),
        _ => None,
    }
}
